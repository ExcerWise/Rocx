use super::{
    BTreeMap, CancellationToken, CodePage, DestKind, FieldState, FootnoteSave, GroupFrame,
    InfoFieldKind, IoError, MAX_FIELD_STACK_DEPTH, MAX_RTF_DESTINATIONS, MAX_RTF_LIST_LEVEL,
    MAX_RTF_NESTING_DEPTH, MAX_RTF_TABLE_COLS, PictBlip, PictState, ResourceLimits, RtfAlign,
    RtfBlock, RtfDocAst, RtfInline, RtfLexer, RtfListKind, RtfPara, RtfParaProps, RtfParser,
    RtfRunProps, RtfToken, RtfVMerge, RtfVertAlign, TableRowBuilder, WarningCollector,
    classify_destination, heading_level_from_style_name, inherit_child_dest, is_skipped_dest_name,
    mem,
};

impl<'a> RtfParser<'a> {
    pub(super) fn new(
        limits: &'a ResourceLimits,
        cancel: &'a CancellationToken,
        warnings: &'a mut WarningCollector,
    ) -> Self {
        Self {
            limits,
            cancel,
            warnings,
            ast: RtfDocAst::default(),
            codepage: CodePage::Cp1252,
            default_font_idx: None,
            font_codepages: BTreeMap::new(),
            stack: Vec::new(),
            destinations_seen: 0,
            ast_nodes_seen: 0,
            total_chars: 0,
            skip_chars: 0,
            pending_high_surrogate: None,
            pending_encoded_bytes: Vec::new(),
            para_props: RtfParaProps::default(),
            current_para: RtfPara::default(),
            current_cell_paras: Vec::new(),
            row_builder: TableRowBuilder::default(),
            pending_table_rows: Vec::new(),
            field_stack: Vec::new(),
            pict_state: None,
            pict_depth: None,
            footnote_save: None,
            next_footnote_id: 1,
            pending_text_buf: String::new(),
            color_r: None,
            color_g: None,
            color_b: None,
            color_has_component: false,
            font_entry_buf: String::new(),
            style_entry_buf: String::new(),
            list_text_buf: String::new(),
            active_list_id: None,
            active_list_kind: None,
            active_override_list_id: None,
            active_override_ls: None,
            info_buf: String::new(),
            info_kind: None,
        }
    }

    pub(super) fn parse(&mut self, bytes: &[u8]) -> Result<(), IoError> {
        let mut lexer = RtfLexer::new(bytes);
        while let Some(tok) = lexer.next_token()? {
            self.cancel.check()?;
            self.handle_token(tok)?;
        }
        self.flush_encoded_and_surrogate()?;
        self.flush_text_buf()?;
        if let Some(save) = self.footnote_save.take() {
            self.finish_footnote(save)?;
        }
        if !self.current_para.inlines.is_empty() {
            self.emit_body_or_cell_paragraph()?;
        }
        self.flush_pending_table();
        if self.ast.blocks.is_empty() {
            self.ast
                .blocks
                .push(RtfBlock::Paragraph(RtfPara::default()));
        }
        Ok(())
    }

    pub(super) fn handle_token(&mut self, tok: RtfToken<'_>) -> Result<(), IoError> {
        match tok {
            RtfToken::GroupStart => self.push_group(),
            RtfToken::GroupEnd => self.pop_group(),
            RtfToken::IgnorableStar => self.mark_ignorable_star(),
            RtfToken::ControlWord { name, param } => self.handle_control_word(name, param),
            RtfToken::ControlSymbol(sym) => self.handle_control_symbol(sym),
            RtfToken::HexByte(byte) => self.handle_hex_byte(byte),
            RtfToken::TextByte(byte) => self.handle_text_byte(byte),
            RtfToken::BinaryData(data) => self.handle_binary_data(data),
        }
    }

    pub(super) fn push_group(&mut self) -> Result<(), IoError> {
        self.flush_encoded_and_surrogate()?;
        self.flush_text_buf()?;
        if self.stack.len() > MAX_RTF_NESTING_DEPTH {
            return Err(IoError::LimitExceeded(format!(
                "RTF group nesting exceeds MAX_RTF_NESTING_DEPTH ({MAX_RTF_NESTING_DEPTH})"
            )));
        }
        let next_frame = match self.stack.last() {
            Some(parent) => GroupFrame {
                uc: parent.uc,
                run_props: parent.run_props.clone(),
                dest: inherit_child_dest(parent.dest),
                at_start: true,
                ignorable: false,
                owns_dest: false,
            },
            None => GroupFrame {
                uc: 1,
                run_props: RtfRunProps::default(),
                dest: DestKind::Body,
                at_start: true,
                ignorable: false,
                owns_dest: false,
            },
        };
        self.stack.push(next_frame);
        Ok(())
    }

    pub(super) fn pop_group(&mut self) -> Result<(), IoError> {
        self.flush_encoded_and_surrogate()?;
        self.flush_text_buf()?;
        self.skip_chars = 0;

        let depth = self.stack.len();
        let Some(frame) = self.stack.pop() else {
            return Ok(());
        };

        if self.pict_depth == Some(depth) {
            self.finish_pict()?;
        }
        if !frame.owns_dest {
            return Ok(());
        }
        self.finalize_popped_dest(frame.dest)
    }

    pub(super) fn finalize_popped_dest(&mut self, dest: DestKind) -> Result<(), IoError> {
        match dest {
            DestKind::FontEntry(Some(id)) => {
                let name = self.font_entry_buf.trim().trim_end_matches(';').trim();
                if !name.is_empty() {
                    self.ast.fonts.insert(id, name.to_owned());
                }
                self.font_entry_buf.clear();
            }
            DestKind::StyleEntry(Some(id)) => {
                let name = self.style_entry_buf.trim().trim_end_matches(';').trim();
                if !name.is_empty() {
                    self.ast.styles.insert(id, name.to_owned());
                }
                self.style_entry_buf.clear();
            }
            DestKind::ListEntry => {
                if let Some(id) = self.active_list_id.take() {
                    let kind = self.active_list_kind.take().unwrap_or(RtfListKind::Bullet);
                    self.ast.lists.entry(id).or_insert(kind);
                }
            }
            DestKind::ListOverrideEntry => {
                if let (Some(ls), Some(lid)) = (
                    self.active_override_ls.take(),
                    self.active_override_list_id.take(),
                ) {
                    self.ast.list_overrides.insert(ls, lid);
                }
            }
            DestKind::Field => {
                if let Some(field) = self.field_stack.pop() {
                    self.finish_field(field)?;
                }
            }
            DestKind::ListText => {
                let marker = self.list_text_buf.trim();
                if !marker.is_empty() && self.para_props.fallback_list_kind.is_none() {
                    let kind = if marker.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                        RtfListKind::Ordered
                    } else {
                        RtfListKind::Bullet
                    };
                    self.para_props.fallback_list_kind = Some(kind);
                }
                self.list_text_buf.clear();
            }
            DestKind::InfoField(kind) => {
                let val = self.info_buf.trim().to_owned();
                if !val.is_empty() {
                    match kind {
                        InfoFieldKind::Title => self.ast.title = Some(val),
                        InfoFieldKind::Author => self.ast.author = Some(val),
                    }
                }
                self.info_buf.clear();
                self.info_kind = None;
            }
            DestKind::Footnote => {
                if let Some(save) = self.footnote_save.take() {
                    self.finish_footnote(save)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn mark_ignorable_star(&mut self) -> Result<(), IoError> {
        self.record_destination()?;
        if let Some(top) = self.stack.last_mut()
            && top.at_start
        {
            top.ignorable = true;
        }
        Ok(())
    }

    pub(super) fn record_destination(&mut self) -> Result<(), IoError> {
        self.destinations_seen = self.destinations_seen.saturating_add(1);
        if self.destinations_seen > MAX_RTF_DESTINATIONS {
            return Err(IoError::LimitExceeded(format!(
                "RTF destination count exceeds MAX_RTF_DESTINATIONS ({MAX_RTF_DESTINATIONS})"
            )));
        }
        Ok(())
    }

    pub(super) fn record_ast_nodes(&mut self, count: usize) -> Result<(), IoError> {
        self.ast_nodes_seen = self.ast_nodes_seen.saturating_add(count);
        if self.ast_nodes_seen > self.limits.max_xml_nodes {
            return Err(IoError::LimitExceeded(format!(
                "RTF node count {} exceeds max_xml_nodes {}",
                self.ast_nodes_seen, self.limits.max_xml_nodes
            )));
        }
        Ok(())
    }

    pub(super) fn current_dest(&self) -> DestKind {
        self.stack.last().map_or(DestKind::Body, |f| f.dest)
    }

    pub(super) fn consume_group_start_token(&mut self) -> DestKind {
        if let Some(top) = self.stack.last_mut() {
            if top.at_start && top.ignorable {
                top.dest = DestKind::Skip;
            }
            top.at_start = false;
        }
        self.current_dest()
    }

    pub(super) fn handle_control_word(
        &mut self,
        name: &str,
        param: Option<i32>,
    ) -> Result<(), IoError> {
        let was_at_start = self.stack.last().is_some_and(|f| f.at_start);
        if was_at_start && self.try_switch_destination(name, param)? {
            return Ok(());
        }
        let dest = self.consume_group_start_token();
        match dest {
            DestKind::Skip => Ok(()),
            DestKind::Pict => {
                self.handle_pict_control_word(name, param);
                Ok(())
            }
            DestKind::FontTbl | DestKind::FontEntry(_) => {
                if name == "u" {
                    return self.handle_unicode_escape(param);
                }
                self.handle_fonttbl_word(name, param);
                Ok(())
            }
            DestKind::ColorTbl => {
                self.handle_colortbl_word(name, param);
                Ok(())
            }
            DestKind::StyleSheet | DestKind::StyleEntry(_) => {
                if name == "u" {
                    return self.handle_unicode_escape(param);
                }
                self.handle_stylesheet_word(name, param);
                Ok(())
            }
            DestKind::ListTable | DestKind::ListEntry | DestKind::ListLevel => {
                self.handle_listtable_word(name, param);
                Ok(())
            }
            DestKind::ListOverrideTable | DestKind::ListOverrideEntry => {
                self.handle_listoverride_word(name, param);
                Ok(())
            }
            DestKind::Body | DestKind::FieldResult | DestKind::Footnote => {
                self.handle_body_control_word(name, param)
            }
            DestKind::FieldInst | DestKind::ListText | DestKind::Info | DestKind::InfoField(_) => {
                if name == "u" {
                    self.handle_unicode_escape(param)?;
                } else if name == "uc"
                    && let Some(top) = self.stack.last_mut()
                {
                    top.uc = usize::try_from(param.unwrap_or(1).clamp(0, 255)).unwrap_or(1);
                }
                Ok(())
            }
            DestKind::Field => Ok(()),
        }
    }

    pub(super) fn try_switch_destination(
        &mut self,
        name: &str,
        param: Option<i32>,
    ) -> Result<bool, IoError> {
        let parent_dest = self
            .stack
            .len()
            .checked_sub(2)
            .and_then(|i| self.stack.get(i))
            .map_or(DestKind::Body, |f| f.dest);
        let depth = self.stack.len();
        let Some(top) = self.stack.last_mut() else {
            return Ok(false);
        };
        let ignorable = top.ignorable;
        top.at_start = false;

        if parent_dest == DestKind::Skip {
            top.dest = DestKind::Skip;
            return Ok(false);
        }
        if parent_dest == DestKind::Pict {
            if ignorable || is_skipped_dest_name(name) {
                top.dest = DestKind::Skip;
            }
            return Ok(false);
        }

        if let Some(new_dest) = classify_destination(name, parent_dest, ignorable, param) {
            self.record_destination()?;
            return self.activate_destination(new_dest, depth, name, param);
        }
        if ignorable {
            top.dest = DestKind::Skip;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn activate_destination(
        &mut self,
        new_dest: DestKind,
        depth: usize,
        _name: &str,
        _param: Option<i32>,
    ) -> Result<bool, IoError> {
        if let Some(top) = self.stack.last_mut() {
            top.dest = new_dest;
            top.owns_dest = true;
        }
        match new_dest {
            DestKind::Field => {
                if self.field_stack.len() < MAX_FIELD_STACK_DEPTH {
                    self.field_stack.push(FieldState::default());
                } else if let Some(top) = self.stack.last_mut() {
                    top.dest = DestKind::Skip;
                }
                Ok(true)
            }
            DestKind::Pict => {
                self.pict_state = Some(PictState::default());
                self.pict_depth = Some(depth);
                Ok(true)
            }
            DestKind::Footnote => {
                if self.footnote_save.is_some() {
                    if let Some(top) = self.stack.last_mut() {
                        top.dest = DestKind::Skip;
                    }
                    return Ok(true);
                }
                let id = self.next_footnote_id;
                self.next_footnote_id = self.next_footnote_id.saturating_add(1);
                let prev_para = mem::take(&mut self.current_para);
                let prev_props = mem::take(&mut self.para_props);
                self.footnote_save = Some(FootnoteSave {
                    prev_para,
                    prev_props,
                    note_id: id,
                    paragraphs: Vec::new(),
                });
                Ok(true)
            }
            DestKind::FontEntry(_) => {
                self.font_entry_buf.clear();
                Ok(false)
            }
            DestKind::StyleEntry(_) => {
                self.style_entry_buf.clear();
                Ok(false)
            }
            DestKind::InfoField(k) => {
                self.info_buf.clear();
                self.info_kind = Some(k);
                Ok(true)
            }
            DestKind::ListText => {
                self.list_text_buf.clear();
                Ok(true)
            }
            DestKind::ListEntry => {
                self.active_list_id = None;
                self.active_list_kind = None;
                Ok(true)
            }
            DestKind::ListOverrideEntry => {
                self.active_override_list_id = None;
                self.active_override_ls = None;
                Ok(true)
            }
            DestKind::FontTbl
            | DestKind::ColorTbl
            | DestKind::StyleSheet
            | DestKind::ListTable
            | DestKind::ListLevel
            | DestKind::ListOverrideTable
            | DestKind::FieldInst
            | DestKind::FieldResult
            | DestKind::Info
            | DestKind::Skip
            | DestKind::Body => Ok(true),
        }
    }

    pub(super) fn handle_fonttbl_word(&mut self, name: &str, param: Option<i32>) {
        if name == "f"
            && let Some(id) = param
            && let Some(top) = self.stack.last_mut()
            && matches!(top.dest, DestKind::FontEntry(None) | DestKind::FontTbl)
        {
            top.dest = DestKind::FontEntry(Some(id));
        } else if name == "fcharset"
            && param == Some(129)
            && let DestKind::FontEntry(Some(id)) = self.current_dest()
        {
            self.font_codepages.insert(id, CodePage::Cp949);
        }
    }

    pub(super) fn handle_colortbl_word(&mut self, name: &str, param: Option<i32>) {
        let v = u8::try_from(param.unwrap_or(0).clamp(0, 255)).unwrap_or(0);
        match name {
            "red" => {
                self.color_r = Some(v);
                self.color_has_component = true;
            }
            "green" => {
                self.color_g = Some(v);
                self.color_has_component = true;
            }
            "blue" => {
                self.color_b = Some(v);
                self.color_has_component = true;
            }
            _ => {}
        }
    }

    pub(super) fn handle_stylesheet_word(&mut self, name: &str, param: Option<i32>) {
        if name == "s"
            && let Some(id) = param
            && let Some(top) = self.stack.last_mut()
            && matches!(top.dest, DestKind::StyleEntry(None) | DestKind::StyleSheet)
        {
            top.dest = DestKind::StyleEntry(Some(id));
        }
    }

    pub(super) fn handle_listtable_word(&mut self, name: &str, param: Option<i32>) {
        match name {
            "listid" => self.active_list_id = param,
            "levelnfc" | "levelnfcn" if self.active_list_kind.is_none() => {
                self.active_list_kind = Some(if param == Some(23) {
                    RtfListKind::Bullet
                } else {
                    RtfListKind::Ordered
                });
            }
            _ => {}
        }
    }

    pub(super) fn handle_listoverride_word(&mut self, name: &str, param: Option<i32>) {
        match name {
            "listid" => self.active_override_list_id = param,
            "ls" => self.active_override_ls = param,
            _ => {}
        }
    }

    pub(super) fn handle_pict_control_word(&mut self, name: &str, param: Option<i32>) {
        let Some(pict) = self.pict_state.as_mut() else {
            return;
        };
        match name {
            "pngblip" => pict.blip = Some(PictBlip::Png),
            "jpegblip" => pict.blip = Some(PictBlip::Jpeg),
            "emfblip" | "wmetafile" | "macpict" | "pmmetafile" | "dibitmap" => {
                pict.blip = Some(PictBlip::Unsupported);
            }
            "picwgoal" => pict.picw_goal = param,
            "pichgoal" => pict.pich_goal = param,
            _ => {}
        }
    }

    pub(super) fn handle_body_control_word(
        &mut self,
        name: &str,
        param: Option<i32>,
    ) -> Result<(), IoError> {
        if name == "u" {
            return self.handle_unicode_escape(param);
        }
        self.flush_encoded_and_surrogate()?;
        self.flush_text_buf()?;
        if self.apply_encoding_or_char_word(name, param)? {
            return Ok(());
        }
        if self.apply_para_or_run_word(name, param) {
            return Ok(());
        }
        self.apply_table_or_break_word(name, param)
    }

    pub(super) fn apply_encoding_or_char_word(
        &mut self,
        name: &str,
        param: Option<i32>,
    ) -> Result<bool, IoError> {
        match name {
            "ansi" => self.codepage = CodePage::Cp1252,
            "ansicpg" => {
                self.codepage = match param {
                    Some(65001) => CodePage::Utf8,
                    Some(949) => CodePage::Cp949,
                    _ => CodePage::Cp1252,
                };
            }
            "deff" => self.default_font_idx = param,
            "uc" => {
                if let Some(top) = self.stack.last_mut() {
                    top.uc = usize::try_from(param.unwrap_or(1).clamp(0, 255)).unwrap_or(1);
                }
            }
            "tab" => self.push_tab()?,
            "line" => self.push_inline(RtfInline::Break { page: false })?,
            "page" => self.push_inline(RtfInline::Break { page: true })?,
            "emdash" => self.push_char('\u{2014}')?,
            "endash" => self.push_char('\u{2013}')?,
            "lquote" => self.push_char('\u{2018}')?,
            "rquote" => self.push_char('\u{2019}')?,
            "ldblquote" => self.push_char('\u{201C}')?,
            "rdblquote" => self.push_char('\u{201D}')?,
            "bullet" => self.push_char('\u{2022}')?,
            "chftn" => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn apply_para_or_run_word(&mut self, name: &str, param: Option<i32>) -> bool {
        if self.apply_run_word(name, param) {
            return true;
        }
        match name {
            "pard" => {
                self.para_props = RtfParaProps::default();
            }
            "ql" => self.para_props.align = RtfAlign::Left,
            "qc" => self.para_props.align = RtfAlign::Center,
            "qr" => self.para_props.align = RtfAlign::Right,
            "qj" => self.para_props.align = RtfAlign::Both,
            "li" => self.para_props.ind_left = param,
            "ri" => self.para_props.ind_right = param,
            "fi" => self.para_props.ind_first = param,
            "sb" => self.para_props.space_before = param.and_then(|v| u32::try_from(v).ok()),
            "sa" => self.para_props.space_after = param.and_then(|v| u32::try_from(v).ok()),
            "outlinelevel" => {
                self.para_props.outline_lvl =
                    param.and_then(|v| u8::try_from(v).ok()).filter(|&l| l < 9);
            }
            "s" => {
                if let Some(id) = param
                    && let Some(sname) = self.ast.styles.get(&id)
                    && let Some(lvl) = heading_level_from_style_name(sname)
                {
                    self.para_props.outline_lvl = Some(lvl - 1);
                }
            }
            "pagebb" => self.para_props.page_break_before = true,
            "ls" => self.para_props.ls_id = param.filter(|&v| v > 0),
            "ilvl" => {
                self.para_props.ilvl = param
                    .and_then(|v| u8::try_from(v).ok())
                    .unwrap_or(0)
                    .min(MAX_RTF_LIST_LEVEL);
            }
            "intbl" => self.para_props.in_table = true,
            "paperw" => self.ast.paper_w = param,
            "paperh" => self.ast.paper_h = param,
            "margl" => self.ast.marg_l = param,
            "margr" => self.ast.marg_r = param,
            "margt" => self.ast.marg_t = param,
            "margb" => self.ast.marg_b = param,
            _ => return false,
        }
        true
    }

    pub(super) fn apply_run_word(&mut self, name: &str, param: Option<i32>) -> bool {
        let Some(top) = self.stack.last_mut() else {
            return false;
        };
        let on = param != Some(0);
        match name {
            "plain" => top.run_props = RtfRunProps::default(),
            "b" => top.run_props.bold = on,
            "i" => top.run_props.italic = on,
            "ul" | "uldb" | "ulth" | "ulw" => top.run_props.underline = on,
            "ulnone" => top.run_props.underline = false,
            "strike" | "striked" => top.run_props.strike = on,
            "super" => top.run_props.vert_align = Some(RtfVertAlign::Superscript),
            "sub" => top.run_props.vert_align = Some(RtfVertAlign::Subscript),
            "nosupersub" => top.run_props.vert_align = None,
            "f" => top.run_props.font_idx = param,
            "fs" => {
                top.run_props.fs_half_pt =
                    param.and_then(|v| u32::try_from(v).ok()).filter(|&v| v > 0);
            }
            "cf" => top.run_props.cf_idx = param.and_then(|v| usize::try_from(v).ok()),
            "highlight" | "chcbpat" => {
                top.run_props.highlight_idx = param.and_then(|v| usize::try_from(v).ok());
            }
            _ => return false,
        }
        true
    }

    pub(super) fn apply_table_or_break_word(
        &mut self,
        name: &str,
        param: Option<i32>,
    ) -> Result<(), IoError> {
        match name {
            "par" => self.emit_body_or_cell_paragraph()?,
            "trowd" => {
                self.row_builder.reset_row_props();
            }
            "trhdr" => self.row_builder.is_header = true,
            "cellx" => {
                let vmerge = self.row_builder.pending_vmerge.take();
                let col_merged = mem::take(&mut self.row_builder.pending_col_merged);
                if self.row_builder.cellx.len() < MAX_RTF_TABLE_COLS
                    && let Some(x) = param
                {
                    self.row_builder.cellx.push(x);
                    self.row_builder.merges.push(vmerge);
                    self.row_builder.col_merged.push(col_merged);
                }
            }
            "clmrg" => {
                self.row_builder.pending_col_merged = true;
            }
            "clvmgf" => {
                self.row_builder.pending_vmerge = Some(RtfVMerge::Restart);
            }
            "clvmrg" => {
                self.row_builder.pending_vmerge = Some(RtfVMerge::Continue);
            }
            "cell" => self.finish_table_cell()?,
            "row" => self.finish_table_row()?,
            _ => {}
        }
        Ok(())
    }

    pub(super) fn handle_control_symbol(&mut self, sym: u8) -> Result<(), IoError> {
        let dest = self.consume_group_start_token();
        if !matches!(
            dest,
            DestKind::Body
                | DestKind::FieldResult
                | DestKind::Footnote
                | DestKind::FieldInst
                | DestKind::InfoField(_)
        ) {
            return Ok(());
        }
        self.flush_encoded_and_surrogate()?;
        let ch = match sym {
            b'\\' => '\\',
            b'{' => '{',
            b'}' => '}',
            b'~' => '\u{00A0}',
            b'_' => '\u{2011}',
            b'-' => '\u{00AD}',
            _ => return Ok(()),
        };
        self.push_char(ch)
    }

    pub(super) fn handle_unicode_escape(&mut self, param: Option<i32>) -> Result<(), IoError> {
        self.flush_encoded_bytes()?;
        let Some(raw) = param else {
            return Ok(());
        };
        let uc = self.stack.last().map_or(1, |f| f.uc);
        if (-32_768..=65_535).contains(&raw) {
            let unit = (raw & 0xFFFF) as u16;
            self.push_utf16_unit(unit)?;
        } else {
            self.flush_pending_surrogate()?;
            let ch = u32::try_from(raw)
                .ok()
                .and_then(char::from_u32)
                .unwrap_or('\u{FFFD}');
            self.push_char(ch)?;
        }
        self.skip_chars = uc;
        Ok(())
    }

    pub(super) fn push_utf16_unit(&mut self, unit: u16) -> Result<(), IoError> {
        if (0xD800..=0xDBFF).contains(&unit) {
            self.flush_pending_surrogate()?;
            self.pending_high_surrogate = Some(unit);
            return Ok(());
        }
        if (0xDC00..=0xDFFF).contains(&unit) {
            if let Some(hi) = self.pending_high_surrogate.take() {
                let code =
                    0x10000 + (((u32::from(hi) - 0xD800) << 10) | (u32::from(unit) - 0xDC00));
                let ch = char::from_u32(code).unwrap_or('\u{FFFD}');
                return self.push_char(ch);
            }
            self.warn_unpaired_surrogate();
            return self.push_char('\u{FFFD}');
        }
        self.flush_pending_surrogate()?;
        let ch = char::from_u32(u32::from(unit)).unwrap_or('\u{FFFD}');
        self.push_char(ch)
    }
}
