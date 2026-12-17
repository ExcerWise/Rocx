use super::*;

impl<'a> MdBuildState<'a> {
    pub(super) fn new(opts: &'a ImportOptions) -> Self {
        // rId1=styles, rId2=settings, rId3=numbering, optional rId4=footnotes
        Self {
            limits: &opts.limits,
            warnings: WarningCollector::new(opts.limits.max_warnings),
            body_xml: String::new(),
            body_rels: StoryRels::new(5),
            footnote_rels: StoryRels::new(1),
            media: Vec::new(),
            media_extensions: BTreeMap::new(),
            total_media_bytes: 0,
            next_doc_pr_id: 1,
            elements: 0,
            list_items: 0,
            table_cells: 0,
            emitted_chars: 0,
            blockquote_depth: 0,
            list_stack: Vec::new(),
            num_defs: Vec::new(),
            next_num_id: 3,
            inline: InlineFlags::default(),
            in_code_block: false,
            code_block_buf: String::new(),
            in_html_block: false,
            html_block_buf: String::new(),
            active_para: None,
            active_image: None,
            table_stack: Vec::new(),
            footnote_ids: BTreeMap::new(),
            next_footnote_id: 1,
            footnotes: BTreeMap::new(),
            active_footnote: None,
            ignored_footnote_depth: 0,
        }
    }

    pub(super) fn count_element(&mut self) -> Result<(), IoError> {
        self.elements = self.elements.saturating_add(1);
        if self.elements > self.limits.max_markdown_elements {
            return Err(IoError::LimitExceeded(format!(
                "markdown elements {} exceeded max_markdown_elements {}",
                self.elements, self.limits.max_markdown_elements
            )));
        }
        Ok(())
    }

    pub(super) fn count_chars(&mut self, s: &str) -> Result<(), IoError> {
        self.emitted_chars = self.emitted_chars.saturating_add(s.chars().count());
        if self.emitted_chars > self.limits.max_text_chars {
            return Err(IoError::LimitExceeded(format!(
                "emitted markdown chars {} exceeded max_text_chars {}",
                self.emitted_chars, self.limits.max_text_chars
            )));
        }
        Ok(())
    }

    pub(super) fn active_part_name(&self) -> &'static str {
        if self.active_footnote.is_some() {
            "word/footnotes.xml"
        } else {
            "word/document.xml"
        }
    }

    pub(super) fn push_loss_warning(&mut self, message: impl Into<String>) {
        let part = self.active_part_name().to_owned();
        self.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some(part),
            message: message.into(),
        });
    }

    pub(super) fn push_repair_warning(&mut self, message: impl Into<String>) {
        let part = self.active_part_name().to_owned();
        self.warnings.push(ImportWarning {
            kind: ImportWarningKind::Repair,
            part: Some(part),
            message: message.into(),
        });
    }

    pub(super) fn sanitize_text<'s>(&mut self, raw: &'s str) -> Cow<'s, str> {
        let (clean, repaired) = sanitize_xml_10_text(raw);
        if repaired {
            self.push_repair_warning("replaced invalid XML 1.0 control characters in text");
        }
        clean
    }

    pub(super) fn handle_event(&mut self, event: Event<'_>) -> Result<(), IoError> {
        match event {
            Event::Start(tag) => {
                self.count_element()?;
                self.handle_start(tag)
            }
            Event::End(tag_end) => self.handle_end(tag_end),
            Event::Text(text) => self.handle_text(&text),
            Event::Code(code) => {
                self.count_element()?;
                self.handle_inline_code(&code)
            }
            Event::SoftBreak => self.handle_soft_break(),
            Event::HardBreak => {
                self.count_element()?;
                self.handle_hard_break()
            }
            Event::Rule => {
                self.count_element()?;
                self.handle_rule()
            }
            Event::TaskListMarker(checked) => {
                self.count_element()?;
                self.handle_task_marker(checked)
            }
            Event::FootnoteReference(label) => {
                self.count_element()?;
                self.handle_footnote_reference(&label)
            }
            Event::Html(html) => {
                self.count_element()?;
                if self.in_html_block {
                    self.html_block_buf.push_str(&html);
                    Ok(())
                } else {
                    self.handle_raw_html(&html)
                }
            }
            Event::InlineHtml(html) => {
                self.count_element()?;
                self.handle_raw_html(&html)
            }
            Event::InlineMath(math) | Event::DisplayMath(math) => {
                self.count_element()?;
                self.handle_math(&math)
            }
        }
    }

    pub(super) fn handle_start(&mut self, tag: Tag<'_>) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            if matches!(tag, Tag::Image { .. }) {
                img.nested_depth = img.nested_depth.saturating_add(1);
            }
            return Ok(());
        }
        match tag {
            Tag::Paragraph => self.open_paragraph(None)?,
            Tag::Heading { level, .. } => {
                self.open_paragraph(Some(heading_level_num(level)))?;
            }
            Tag::BlockQuote(_) => {
                self.flush_open_paragraph()?;
                self.blockquote_depth = self.blockquote_depth.saturating_add(1);
            }
            Tag::CodeBlock(_) => {
                self.flush_open_paragraph()?;
                self.in_code_block = true;
                self.code_block_buf.clear();
            }
            Tag::List(start) => self.start_list(start)?,
            Tag::Item => self.start_list_item()?,
            Tag::FootnoteDefinition(label) => self.start_footnote_definition(&label)?,
            Tag::Table(alignments) => self.start_table(alignments)?,
            Tag::TableHead => self.start_table_row(true),
            Tag::TableRow => self.start_table_row(false),
            Tag::TableCell => self.start_table_cell()?,
            Tag::Strong => self.inline.bold = self.inline.bold.saturating_add(1),
            Tag::Emphasis => self.inline.italic = self.inline.italic.saturating_add(1),
            Tag::Strikethrough => self.inline.strike = self.inline.strike.saturating_add(1),
            Tag::Link {
                dest_url, title, ..
            } => self.start_link(&dest_url, &title)?,
            Tag::Image {
                dest_url, title, ..
            } => self.start_image(&dest_url, &title),
            Tag::HtmlBlock => {
                self.flush_open_paragraph()?;
                self.in_html_block = true;
                self.html_block_buf.clear();
            }
            Tag::MetadataBlock(_)
            | Tag::Superscript
            | Tag::Subscript
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition => {}
        }
        Ok(())
    }

    pub(super) fn handle_end(&mut self, tag_end: TagEnd) -> Result<(), IoError> {
        if let Some(mut img) = self.active_image.take() {
            if matches!(tag_end, TagEnd::Image) {
                if img.nested_depth == 0 {
                    return self.finish_image(img);
                }
                img.nested_depth = img.nested_depth.saturating_sub(1);
            }
            self.active_image = Some(img);
            return Ok(());
        }
        match tag_end {
            TagEnd::Paragraph | TagEnd::Heading(_) => self.flush_open_paragraph()?,
            TagEnd::BlockQuote(_) => {
                self.flush_open_paragraph()?;
                self.blockquote_depth = self.blockquote_depth.saturating_sub(1);
            }
            TagEnd::CodeBlock => self.finish_code_block()?,
            TagEnd::List(_) => {
                self.flush_open_paragraph()?;
                self.list_stack.pop();
            }
            TagEnd::Item => self.finish_list_item()?,
            TagEnd::FootnoteDefinition => self.finish_footnote_definition()?,
            TagEnd::Table => self.finish_table()?,
            TagEnd::TableHead | TagEnd::TableRow => self.finish_table_row(),
            TagEnd::TableCell => self.finish_table_cell()?,
            TagEnd::Strong => self.inline.bold = self.inline.bold.saturating_sub(1),
            TagEnd::Emphasis => self.inline.italic = self.inline.italic.saturating_sub(1),
            TagEnd::Strikethrough => self.inline.strike = self.inline.strike.saturating_sub(1),
            TagEnd::Link => self.finish_link()?,
            TagEnd::HtmlBlock => self.finish_html_block()?,
            TagEnd::Image
            | TagEnd::MetadataBlock(_)
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition => {}
        }
        Ok(())
    }

    pub(super) fn start_list(&mut self, start: Option<u64>) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        let level = u8::try_from(self.list_stack.len())
            .unwrap_or(MAX_WORD_LIST_LEVEL)
            .min(MAX_WORD_LIST_LEVEL);
        let num_id = self.next_num_id;
        self.next_num_id = self.next_num_id.saturating_add(1);

        let (abstract_num_id, start_override) = match start {
            None => (1, None),
            Some(val) => (2, Some((level, val.clamp(1, MAX_LIST_START_VALUE)))),
        };
        self.num_defs.push(NumListDef {
            num_id,
            abstract_num_id,
            start: start_override,
        });
        self.list_stack.push(ListLevel {
            num_id,
            level,
            item_needs_marker: false,
        });
        Ok(())
    }

    pub(super) fn start_list_item(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        self.list_items = self.list_items.saturating_add(1);
        if self.list_items > self.limits.max_markdown_list_items {
            return Err(IoError::LimitExceeded(format!(
                "markdown list items {} exceeded max_markdown_list_items {}",
                self.list_items, self.limits.max_markdown_list_items
            )));
        }
        if let Some(top) = self.list_stack.last_mut() {
            top.item_needs_marker = true;
        }
        Ok(())
    }

    pub(super) fn finish_list_item(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if self
            .list_stack
            .last()
            .is_some_and(|top| top.item_needs_marker)
        {
            self.open_paragraph(None)?;
            self.flush_open_paragraph()?;
        }
        Ok(())
    }

    pub(super) fn start_footnote_definition(&mut self, label: &str) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if self.active_footnote.is_some() {
            self.ignored_footnote_depth = self.ignored_footnote_depth.saturating_add(1);
            self.push_loss_warning("nested footnote definition is unsupported in OOXML");
            return Ok(());
        }
        let note_id = self.get_or_alloc_footnote_id(label);
        self.active_footnote = Some(ActiveFootnote {
            note_id,
            xml: String::new(),
            needs_ref_mark: true,
        });
        Ok(())
    }

    pub(super) fn finish_footnote_definition(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if self.ignored_footnote_depth > 0 {
            self.ignored_footnote_depth -= 1;
            return Ok(());
        }
        let Some(mut fn_state) = self.active_footnote.take() else {
            return Ok(());
        };
        if fn_state.needs_ref_mark {
            let ref_para = footnote_ref_only_paragraph();
            if fn_state.xml.is_empty() {
                fn_state.xml = ref_para;
            } else {
                fn_state.xml = format!("{ref_para}{}", fn_state.xml);
            }
        }
        if fn_state.xml.ends_with("</w:tbl>") {
            fn_state.xml.push_str("<w:p/>");
        }
        self.footnotes.insert(fn_state.note_id, fn_state.xml);
        Ok(())
    }

    pub(super) fn start_table(&mut self, alignments: Vec<Alignment>) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if alignments.len() > MAX_TABLE_COLS {
            self.push_loss_warning("table columns clamped to Word maximum of 63");
        }
        let clamped: Vec<Alignment> = alignments.into_iter().take(MAX_TABLE_COLS).collect();
        self.table_stack.push(MdTableState {
            alignments: clamped,
            rows: Vec::new(),
            current_row: None,
            in_cell: false,
            current_cell_col: 0,
            current_cell_xml: String::new(),
        });
        Ok(())
    }

    pub(super) fn start_table_row(&mut self, is_header: bool) {
        if let Some(tbl) = self.table_stack.last_mut() {
            tbl.current_row = Some(MdTableRow {
                is_header,
                cells: Vec::new(),
            });
        }
    }

    pub(super) fn finish_table_row(&mut self) {
        if let Some(tbl) = self.table_stack.last_mut()
            && let Some(row) = tbl.current_row.take()
        {
            tbl.rows.push(row);
        }
    }

    pub(super) fn start_table_cell(&mut self) -> Result<(), IoError> {
        self.table_cells = self.table_cells.saturating_add(1);
        if self.table_cells > self.limits.max_markdown_table_cells {
            return Err(IoError::LimitExceeded(format!(
                "markdown table cells {} exceeded max_markdown_table_cells {}",
                self.table_cells, self.limits.max_markdown_table_cells
            )));
        }
        if let Some(tbl) = self.table_stack.last_mut() {
            let col_idx = tbl.current_row.as_ref().map_or(0, |r| r.cells.len());
            tbl.in_cell = true;
            tbl.current_cell_col = col_idx;
            tbl.current_cell_xml.clear();
        }
        Ok(())
    }

    pub(super) fn finish_table_cell(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if let Some(tbl) = self.table_stack.last_mut() {
            tbl.in_cell = false;
            let mut cell_xml = std::mem::take(&mut tbl.current_cell_xml);
            if cell_xml.is_empty() {
                let align = tbl.alignments.get(tbl.current_cell_col).copied();
                cell_xml = empty_aligned_paragraph(align);
            }
            if let Some(row) = tbl.current_row.as_mut()
                && row.cells.len() < MAX_TABLE_COLS
            {
                row.cells.push(cell_xml);
            }
        }
        Ok(())
    }

    pub(super) fn finish_table(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        let Some(tbl) = self.table_stack.pop() else {
            return Ok(());
        };
        if tbl.rows.is_empty() {
            return Ok(());
        }
        let max_row_cells = tbl.rows.iter().map(|r| r.cells.len()).max().unwrap_or(1);
        let num_cols = tbl
            .alignments
            .len()
            .max(max_row_cells)
            .clamp(1, MAX_TABLE_COLS);
        let col_w = (TABLE_TOTAL_WIDTH_TWIPS / i32::try_from(num_cols).unwrap_or(1))
            .max(MIN_TABLE_COL_TWIPS);
        let total_w = col_w.saturating_mul(i32::try_from(num_cols).unwrap_or(1));

        let mut xml = String::new();
        let _ = write!(
            xml,
            r#"<w:tbl><w:tblPr><w:tblW w:w="{total_w}" w:type="dxa"/><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/><w:left w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/><w:right w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/></w:tblBorders><w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/></w:tblPr><w:tblGrid>"#
        );
        for _ in 0..num_cols {
            let _ = write!(xml, r#"<w:gridCol w:w="{col_w}"/>"#);
        }
        xml.push_str("</w:tblGrid>");

        for row in tbl.rows {
            xml.push_str("<w:tr>");
            if row.is_header {
                xml.push_str("<w:trPr><w:tblHeader/></w:trPr>");
            }
            for col_idx in 0..num_cols {
                let cell_body = row
                    .cells
                    .get(col_idx)
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| {
                        empty_aligned_paragraph(tbl.alignments.get(col_idx).copied())
                    });
                let shd = if row.is_header {
                    r#"<w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/>"#
                } else {
                    ""
                };
                let _ = write!(
                    xml,
                    r#"<w:tc><w:tcPr><w:tcW w:w="{col_w}" w:type="dxa"/>{shd}</w:tcPr>{cell_body}</w:tc>"#
                );
            }
            xml.push_str("</w:tr>");
        }
        xml.push_str("</w:tbl>");
        self.append_block_xml(&xml);
        Ok(())
    }

    pub(super) fn start_link(&mut self, dest_url: &str, title: &str) -> Result<(), IoError> {
        self.ensure_paragraph_open()?;
        let sanitized = sanitize_hyperlink_url(dest_url);
        let active_link = match sanitized {
            Some(url) => {
                let escaped_url = self.sanitize_text(&url).into_owned();
                let rels = self.current_story_rels_mut();
                let rel_id = rels.alloc_rel(REL_TYPE_HYPERLINK, escaped_url, true);
                let clean_title = if title.is_empty() {
                    None
                } else {
                    Some(self.sanitize_text(title).into_owned())
                };
                Some(ActiveLink {
                    rel_id,
                    tooltip: clean_title,
                    runs: RunBuffer::default(),
                })
            }
            None => {
                self.push_loss_warning("dropped unsafe or unsupported Markdown hyperlink URL");
                None
            }
        };
        if let Some(para) = self.active_para.as_mut() {
            para.link_stack.push(active_link);
        }
        Ok(())
    }

    pub(super) fn finish_link(&mut self) -> Result<(), IoError> {
        let Some(para) = self.active_para.as_mut() else {
            return Ok(());
        };
        let Some(Some(link)) = para.link_stack.pop() else {
            return Ok(());
        };
        if link.runs.is_empty() {
            return Ok(());
        }
        let link_runs_xml = link.runs.into_runs_xml()?;
        let mut hyperlink_xml = String::new();
        let escaped_id = escape_xml_attr(&link.rel_id).unwrap_or_default();
        if let Some(tip) = link.tooltip.as_deref()
            && let Ok(escaped_tip) = escape_xml_attr(tip)
        {
            let _ = write!(
                hyperlink_xml,
                r#"<w:hyperlink r:id="{escaped_id}" w:tooltip="{escaped_tip}">{link_runs_xml}</w:hyperlink>"#,
            );
        } else {
            let _ = write!(
                hyperlink_xml,
                r#"<w:hyperlink r:id="{escaped_id}">{link_runs_xml}</w:hyperlink>"#,
            );
        }
        append_to_paragraph_target(para, &hyperlink_xml)
    }

    pub(super) fn start_image(&mut self, dest_url: &str, title: &str) {
        self.active_image = Some(ActiveImage {
            dest_url: dest_url.to_owned(),
            title: title.to_owned(),
            alt_text: String::new(),
            nested_depth: 0,
        });
    }

    pub(super) fn finish_image(&mut self, img: ActiveImage) -> Result<(), IoError> {
        self.ensure_paragraph_open()?;
        match self.try_embed_data_image(&img.dest_url, &img.alt_text)? {
            Some(drawing_run) => self.append_inline_xml(&drawing_run)?,
            None => {
                let fallback = if !img.alt_text.is_empty() {
                    img.alt_text
                } else if !img.title.is_empty() {
                    img.title
                } else {
                    "[image]".to_owned()
                };
                self.push_loss_warning(
                    "external, unsupported, or invalid Markdown image replaced with alt text fallback",
                );
                self.emit_text_run(&fallback, false)?;
            }
        }
        Ok(())
    }

    pub(super) fn try_embed_data_image(
        &mut self,
        dest_url: &str,
        alt_text: &str,
    ) -> Result<Option<String>, IoError> {
        let Some((mime, ext, b64_payload)) = parse_data_image_uri(dest_url) else {
            return Ok(None);
        };
        let max_raw = MAX_IMAGE_BYTES
            .min(self.limits.max_part_bytes)
            .min(self.limits.max_memory_bytes);
        let max_b64 = max_raw.div_ceil(3).saturating_mul(4).saturating_add(16);
        if b64_payload.len() > max_b64 {
            return Ok(None);
        }

        let Ok(decoded) = BASE64_STANDARD.decode(b64_payload.as_bytes()) else {
            return Ok(None);
        };
        if decoded.is_empty()
            || decoded.len() > max_raw
            || !matches_declared_image_magic(ext, &decoded)
            || self.total_media_bytes.saturating_add(decoded.len()) > self.limits.max_memory_bytes
            || self.total_media_bytes.saturating_add(decoded.len()) > self.limits.max_package_bytes
        {
            return Ok(None);
        }

        let Ok(raster) = decode_raster_image(&decoded) else {
            return Ok(None);
        };
        let (cx, cy) = compute_drawing_emu(raster.width_px, raster.height_px);

        let img_idx = self.media.len().saturating_add(1);
        let file_name = format!("md_img_{img_idx:03}.{ext}");
        let part_name = format!("word/media/{file_name}");
        let rel_target = format!("media/{file_name}");

        self.total_media_bytes = self.total_media_bytes.saturating_add(decoded.len());
        self.media.push(EmbeddedMedia {
            part_name,
            bytes: decoded,
        });
        self.media_extensions.insert(ext.to_owned(), mime);

        let doc_pr_id = self.next_doc_pr_id;
        self.next_doc_pr_id = self.next_doc_pr_id.saturating_add(1);
        let rel_id = self
            .current_story_rels_mut()
            .alloc_rel(REL_TYPE_IMAGE, rel_target, false);

        let clean_alt = if alt_text.is_empty() {
            None
        } else {
            Some(self.sanitize_text(alt_text).into_owned())
        };
        let drawing_xml =
            build_inline_drawing_run(doc_pr_id, &file_name, clean_alt.as_deref(), cx, cy, &rel_id)?;
        Ok(Some(drawing_xml))
    }

    pub(super) fn handle_text(&mut self, text: &str) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            img.alt_text.push_str(text);
            return Ok(());
        }
        if self.in_code_block {
            self.count_chars(text)?;
            self.code_block_buf.push_str(text);
            return Ok(());
        }
        self.ensure_paragraph_open()?;
        self.emit_text_run(text, false)
    }

    pub(super) fn handle_inline_code(&mut self, code: &str) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            img.alt_text.push_str(code);
            return Ok(());
        }
        self.ensure_paragraph_open()?;
        self.emit_text_run(code, true)
    }

    pub(super) fn handle_soft_break(&mut self) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            img.alt_text.push(' ');
            return Ok(());
        }
        if self.in_code_block {
            self.code_block_buf.push('\n');
            return Ok(());
        }
        if self.active_para.is_some() {
            return self.emit_text_run(" ", false);
        }
        Ok(())
    }

    pub(super) fn handle_hard_break(&mut self) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            img.alt_text.push(' ');
            return Ok(());
        }
        self.ensure_paragraph_open()?;
        let rpr = build_run_properties_xml(RunStyleKey::from_state(
            self.inline,
            false,
            self.in_active_link(),
        ));
        let run = format!("<w:r>{rpr}<w:br/></w:r>");
        self.append_inline_xml(&run)
    }

    pub(super) fn handle_rule(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        let ind = if self.blockquote_depth > 0 {
            let left = self.blockquote_depth.saturating_mul(360);
            format!(r#"<w:ind w:left="{left}"/>"#)
        } else {
            String::new()
        };
        let rule_p = format!(
            r#"<w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="CCCCCC"/></w:pBdr><w:spacing w:before="120" w:after="120"/>{ind}</w:pPr></w:p>"#
        );
        self.append_block_xml(&rule_p);
        Ok(())
    }

    pub(super) fn handle_task_marker(&mut self, checked: bool) -> Result<(), IoError> {
        self.ensure_paragraph_open()?;
        let marker = if checked { "\u{2611} " } else { "\u{2610} " };
        self.emit_text_run(marker, false)
    }

    pub(super) fn handle_footnote_reference(&mut self, label: &str) -> Result<(), IoError> {
        if self.active_footnote.is_some() {
            self.push_loss_warning("footnote reference inside footnote definition flattened");
            self.ensure_paragraph_open()?;
            return self.emit_text_run(&format!("[^{label}]"), false);
        }
        self.ensure_paragraph_open()?;
        let note_id = self.get_or_alloc_footnote_id(label);
        let run = format!(
            r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="{note_id}"/></w:r>"#
        );
        self.append_inline_xml(&run)
    }

    pub(super) fn handle_raw_html(&mut self, html: &str) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            img.alt_text.push_str(html);
            return Ok(());
        }
        let trimmed = html.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return Ok(());
        }
        self.push_loss_warning("raw HTML in Markdown preserved as plain text");
        self.ensure_paragraph_open()?;
        self.emit_multiline_text_runs(trimmed)
    }

    pub(super) fn finish_html_block(&mut self) -> Result<(), IoError> {
        self.in_html_block = false;
        let raw = std::mem::take(&mut self.html_block_buf);
        let trimmed = raw.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return Ok(());
        }
        self.push_loss_warning("raw HTML in Markdown preserved as plain text");
        self.ensure_paragraph_open()?;
        self.emit_multiline_text_runs(trimmed)?;
        self.flush_open_paragraph()
    }

    pub(super) fn emit_multiline_text_runs(&mut self, text: &str) -> Result<(), IoError> {
        for (idx, line) in text.split('\n').enumerate() {
            if idx > 0 {
                self.handle_hard_break()?;
            }
            let clean_line = line.strip_suffix('\r').unwrap_or(line);
            self.emit_text_run(clean_line, false)?;
        }
        Ok(())
    }
}
