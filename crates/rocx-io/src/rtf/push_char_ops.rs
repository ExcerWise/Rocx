use super::{
    CodePage, DestKind, FieldState, FootnoteSave, ImportWarningKind, IoError, MAX_IMAGE_BYTES,
    MAX_RTF_DESTINATIONS, MAX_RTF_TABLE_COLS, MAX_RTF_TABLE_ROWS, RtfBlock, RtfInline, RtfPara,
    RtfParser, RtfRunProps, RtfTableCell, RtfTableRow, compute_pict_emu, compute_row_col_widths,
    decode_single_byte, dest_accepts_hex_chars, is_allowed_xml_scalar, mem,
    parse_hyperlink_field_url, push_rtf_warning, sanitize_hyperlink_url, validate_pict_payload,
};

impl<'a> RtfParser<'a> {
    pub(super) fn flush_pending_surrogate(&mut self) -> Result<(), IoError> {
        if self.pending_high_surrogate.take().is_some() {
            self.warn_unpaired_surrogate();
            self.push_char('\u{FFFD}')?;
        }
        Ok(())
    }

    pub(super) fn warn_unpaired_surrogate(&mut self) {
        push_rtf_warning(
            self.warnings,
            ImportWarningKind::Repair,
            Some("word/document.xml"),
            "replaced unpaired RTF \\u surrogate with U+FFFD",
        );
    }

    pub(super) fn handle_hex_byte(&mut self, byte: u8) -> Result<(), IoError> {
        let dest = self.consume_group_start_token();
        if !dest_accepts_hex_chars(dest) {
            return Ok(());
        }
        if self.skip_chars > 0 {
            self.skip_chars -= 1;
            return Ok(());
        }
        self.queue_encoded_byte(byte)
    }

    pub(super) fn queue_encoded_byte(&mut self, byte: u8) -> Result<(), IoError> {
        self.flush_pending_surrogate()?;
        if self.pending_encoded_bytes.len() >= self.limits.max_text_chars.saturating_mul(4) {
            return Err(IoError::LimitExceeded(format!(
                "RTF encoded text buffer exceeds max_text_chars {}",
                self.limits.max_text_chars
            )));
        }
        self.pending_encoded_bytes.push(byte);
        Ok(())
    }

    pub(super) fn handle_text_byte(&mut self, byte: u8) -> Result<(), IoError> {
        let dest = self.consume_group_start_token();
        if dest == DestKind::Skip {
            return Ok(());
        }
        if dest == DestKind::Pict {
            self.push_pict_hex_byte(byte);
            return Ok(());
        }
        if self.skip_chars > 0 {
            self.skip_chars -= 1;
            return Ok(());
        }
        // Literal and hex-escaped bytes can form a single encoded character.
        // CP949 trail bytes may even be ASCII letters.
        if (byte >= 0x80 || !self.pending_encoded_bytes.is_empty())
            && dest_accepts_hex_chars(dest)
            && self.effective_codepage() != CodePage::Cp1252
        {
            return self.queue_encoded_byte(byte);
        }
        self.flush_encoded_and_surrogate()?;
        let ch = if byte < 0x80 {
            byte as char
        } else {
            decode_single_byte(byte, self.codepage)
        };
        self.push_char(ch)
    }

    pub(super) fn handle_binary_data(&mut self, data: &[u8]) -> Result<(), IoError> {
        let dest = self.consume_group_start_token();
        if dest == DestKind::Pict
            && let Some(pict) = self.pict_state.as_mut()
        {
            if pict.bin_bytes.len().saturating_add(data.len()) > MAX_IMAGE_BYTES {
                pict.oversized = true;
            } else {
                pict.bin_bytes.extend_from_slice(data);
            }
        }
        Ok(())
    }

    pub(super) fn push_pict_hex_byte(&mut self, byte: u8) {
        let Some(pict) = self.pict_state.as_mut() else {
            return;
        };
        if byte.is_ascii_whitespace() {
            return;
        }
        if pict.hex_digits.len() >= MAX_IMAGE_BYTES.saturating_mul(2) {
            pict.oversized = true;
            return;
        }
        if !byte.is_ascii_hexdigit() {
            pict.invalid_hex = true;
            return;
        }
        pict.hex_digits.push(byte);
    }

    pub(super) fn flush_encoded_and_surrogate(&mut self) -> Result<(), IoError> {
        self.flush_encoded_bytes()?;
        self.flush_pending_surrogate()
    }

    pub(super) fn effective_codepage(&self) -> CodePage {
        if self.codepage != CodePage::Cp1252 {
            return self.codepage;
        }
        let font_id = match self.current_dest() {
            DestKind::FontEntry(Some(id)) => Some(id),
            _ => self
                .stack
                .last()
                .and_then(|f| f.run_props.font_idx)
                .or(self.default_font_idx),
        };
        font_id
            .and_then(|id| self.font_codepages.get(&id).copied())
            .unwrap_or(self.codepage)
    }

    pub(super) fn flush_encoded_bytes(&mut self) -> Result<(), IoError> {
        if self.pending_encoded_bytes.is_empty() {
            return Ok(());
        }
        let codepage = self.effective_codepage();
        let raw = mem::take(&mut self.pending_encoded_bytes);
        let decoded = match codepage {
            CodePage::Utf8 => String::from_utf8_lossy(&raw).into_owned(),
            CodePage::Cp949 => encoding_rs::EUC_KR.decode(&raw).0.into_owned(),
            CodePage::Cp1252 => raw
                .into_iter()
                .map(|b| decode_single_byte(b, CodePage::Cp1252))
                .collect(),
        };
        for ch in decoded.chars() {
            self.push_char(ch)?;
        }
        Ok(())
    }

    pub(super) fn push_char(&mut self, ch: char) -> Result<(), IoError> {
        if !is_allowed_xml_scalar(ch) {
            return Ok(());
        }
        match self.current_dest() {
            DestKind::Skip | DestKind::Pict | DestKind::Field => return Ok(()),
            DestKind::FontEntry(_) => {
                if self.font_entry_buf.len() < 256 {
                    self.font_entry_buf.push(ch);
                }
                return Ok(());
            }
            DestKind::StyleEntry(_) => {
                if self.style_entry_buf.len() < 256 {
                    self.style_entry_buf.push(ch);
                }
                return Ok(());
            }
            DestKind::ColorTbl => {
                if ch == ';' {
                    self.push_colortbl_entry();
                }
                return Ok(());
            }
            DestKind::FieldInst => {
                if let Some(top) = self.field_stack.last_mut()
                    && top.inst.len() < 4_096
                {
                    top.inst.push(ch);
                }
                return Ok(());
            }
            DestKind::ListText => {
                if self.list_text_buf.len() < 64 {
                    self.list_text_buf.push(ch);
                }
                return Ok(());
            }
            DestKind::InfoField(_) => {
                if self.info_buf.len() < 4_096 {
                    self.info_buf.push(ch);
                }
                return Ok(());
            }
            DestKind::FontTbl
            | DestKind::StyleSheet
            | DestKind::ListTable
            | DestKind::ListEntry
            | DestKind::ListLevel
            | DestKind::ListOverrideTable
            | DestKind::ListOverrideEntry
            | DestKind::Info => return Ok(()),
            DestKind::Body | DestKind::FieldResult | DestKind::Footnote => {}
        }

        if ch == '\t' {
            self.flush_text_buf()?;
            return self.push_tab();
        }

        self.total_chars = self.total_chars.saturating_add(1);
        if self.total_chars > self.limits.max_text_chars {
            return Err(IoError::LimitExceeded(format!(
                "RTF text length exceeds max_text_chars {}",
                self.limits.max_text_chars
            )));
        }
        self.pending_text_buf.push(ch);
        Ok(())
    }

    pub(super) fn push_colortbl_entry(&mut self) {
        if self.ast.colors.len() >= MAX_RTF_DESTINATIONS {
            return;
        }
        let color = if self.color_has_component {
            let r = self.color_r.unwrap_or(0);
            let g = self.color_g.unwrap_or(0);
            let b = self.color_b.unwrap_or(0);
            Some(format!("{r:02X}{g:02X}{b:02X}"))
        } else {
            None
        };
        self.ast.colors.push(color);
        self.color_r = None;
        self.color_g = None;
        self.color_b = None;
        self.color_has_component = false;
    }

    pub(super) fn flush_text_buf(&mut self) -> Result<(), IoError> {
        if self.pending_text_buf.is_empty() {
            return Ok(());
        }
        let text = mem::take(&mut self.pending_text_buf);
        let props = self
            .stack
            .last()
            .map_or_else(RtfRunProps::default, |f| f.run_props.clone());
        self.push_inline(RtfInline::Text { text, props })
    }

    pub(super) fn push_tab(&mut self) -> Result<(), IoError> {
        let props = self
            .stack
            .last()
            .map_or_else(RtfRunProps::default, |f| f.run_props.clone());
        self.push_inline(RtfInline::Tab { props })
    }

    pub(super) fn push_inline(&mut self, inline: RtfInline) -> Result<(), IoError> {
        self.record_ast_nodes(2)?;
        self.push_inline_unchecked(inline);
        Ok(())
    }

    pub(super) fn push_inline_unchecked(&mut self, inline: RtfInline) {
        if self.current_dest() == DestKind::FieldResult
            && let Some(field) = self.field_stack.last_mut()
        {
            field.result.push(inline);
            return;
        }
        self.current_para.inlines.push(inline);
    }

    pub(super) fn finish_field(&mut self, field: FieldState) -> Result<(), IoError> {
        let trimmed = field.inst.trim();
        if let Some(url) = parse_hyperlink_field_url(trimmed) {
            if let Some(safe) = sanitize_hyperlink_url(&url) {
                self.record_ast_nodes(1)?;
                self.push_inline_unchecked(RtfInline::Hyperlink {
                    url: safe,
                    inlines: field.result,
                });
                return Ok(());
            }
            push_rtf_warning(
                self.warnings,
                ImportWarningKind::Repair,
                Some("word/document.xml"),
                "stripped unsafe hyperlink target from RTF HYPERLINK field",
            );
        }
        for inline in field.result {
            self.push_inline_unchecked(inline);
        }
        Ok(())
    }

    pub(super) fn finish_pict(&mut self) -> Result<(), IoError> {
        self.pict_depth = None;
        let Some(pict) = self.pict_state.take() else {
            return Ok(());
        };
        let picw_goal = pict.picw_goal;
        let pich_goal = pict.pich_goal;
        let Some((ext, mime, bytes)) = validate_pict_payload(pict, self.warnings) else {
            return Ok(());
        };
        let (cx_emu, cy_emu) = compute_pict_emu(&bytes, picw_goal, pich_goal);
        self.push_inline(RtfInline::Image {
            ext,
            mime,
            bytes,
            cx_emu,
            cy_emu,
        })
    }

    pub(super) fn finish_footnote(&mut self, mut save: FootnoteSave) -> Result<(), IoError> {
        if !self.current_para.inlines.is_empty() {
            self.record_ast_nodes(4)?;
            let mut para = mem::take(&mut self.current_para);
            para.props = self.para_props.clone();
            save.paragraphs.push(para);
        }
        if save.paragraphs.is_empty() {
            self.record_ast_nodes(4)?;
            save.paragraphs.push(RtfPara::default());
        }
        let note_id = save.note_id;
        self.ast.footnotes.insert(note_id, save.paragraphs);
        self.current_para = save.prev_para;
        self.para_props = save.prev_props;
        self.push_inline(RtfInline::FootnoteRef { id: note_id })
    }

    pub(super) fn emit_body_or_cell_paragraph(&mut self) -> Result<(), IoError> {
        self.record_ast_nodes(4)?;
        let mut para = mem::take(&mut self.current_para);
        para.props = self.para_props.clone();

        if let Some(save) = self.footnote_save.as_mut() {
            save.paragraphs.push(para);
            return Ok(());
        }
        if self.para_props.in_table {
            self.current_cell_paras.push(para);
            return Ok(());
        }
        if !self.current_cell_paras.is_empty() {
            let paragraphs = mem::take(&mut self.current_cell_paras);
            self.push_table_cell_paragraphs(paragraphs);
        }
        if !self.row_builder.cells.is_empty() {
            self.finish_table_row()?;
        }
        self.flush_pending_table();
        self.ast.blocks.push(RtfBlock::Paragraph(para));
        Ok(())
    }

    pub(super) fn finish_table_cell(&mut self) -> Result<(), IoError> {
        self.record_ast_nodes(4)?;
        let mut para = mem::take(&mut self.current_para);
        para.props = self.para_props.clone();
        if !para.inlines.is_empty() || self.current_cell_paras.is_empty() {
            self.current_cell_paras.push(para);
        }
        let paragraphs = mem::take(&mut self.current_cell_paras);
        self.push_table_cell_paragraphs(paragraphs);
        Ok(())
    }

    pub(super) fn push_table_cell_paragraphs(&mut self, paragraphs: Vec<RtfPara>) {
        let idx = self.row_builder.cells.len();
        if idx < MAX_RTF_TABLE_COLS {
            let vmerge = self.row_builder.merges.get(idx).copied().flatten();
            self.row_builder.cells.push(RtfTableCell {
                paragraphs,
                grid_span: 1,
                vmerge,
            });
        }
    }

    pub(super) fn finish_table_row(&mut self) -> Result<(), IoError> {
        if self.pending_table_rows.len() >= MAX_RTF_TABLE_ROWS {
            return Err(IoError::LimitExceeded(format!(
                "RTF table rows exceed MAX_RTF_TABLE_ROWS ({MAX_RTF_TABLE_ROWS})"
            )));
        }
        let mut builder = mem::take(&mut self.row_builder);
        self.current_cell_paras.clear();
        self.current_para = RtfPara::default();
        self.para_props.in_table = false;

        if builder.cells.is_empty() {
            return Ok(());
        }
        for (idx, cell) in builder.cells.iter_mut().enumerate() {
            if cell.vmerge.is_none() {
                cell.vmerge = builder.merges.get(idx).copied().flatten();
            }
        }
        self.record_ast_nodes(2)?;
        let col_widths_twips = compute_row_col_widths(&builder.cellx, builder.cells.len());
        self.pending_table_rows.push(RtfTableRow {
            col_widths_twips,
            is_header: builder.is_header,
            cells: builder.cells,
        });
        Ok(())
    }

    pub(super) fn flush_pending_table(&mut self) {
        if !self.pending_table_rows.is_empty() {
            let rows = mem::take(&mut self.pending_table_rows);
            self.ast.blocks.push(RtfBlock::Table(rows));
        }
    }
}
