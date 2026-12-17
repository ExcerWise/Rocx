use super::*;

impl<'a> MdBuildState<'a> {
    pub(super) fn handle_math(&mut self, math: &str) -> Result<(), IoError> {
        self.push_loss_warning("Markdown math expression imported as code-styled plain text");
        self.ensure_paragraph_open()?;
        self.emit_text_run(math, true)
    }

    pub(super) fn finish_code_block(&mut self) -> Result<(), IoError> {
        self.in_code_block = false;
        let raw = std::mem::take(&mut self.code_block_buf);
        let clean = self.sanitize_text(&raw).into_owned();
        let trimmed = clean
            .strip_suffix("\r\n")
            .or_else(|| clean.strip_suffix('\n'))
            .unwrap_or(&clean);

        let mut runs_xml = String::new();
        for (idx, line) in trimmed.split('\n').enumerate() {
            if idx > 0 {
                runs_xml.push_str("<w:r><w:br/></w:r>");
            }
            let clean_line = line.strip_suffix('\r').unwrap_or(line);
            if !clean_line.is_empty() {
                let escaped = escape_xml(clean_line)?;
                let space_attr = if needs_xml_space_preserve(clean_line) {
                    r#" xml:space="preserve""#
                } else {
                    ""
                };
                let _ = write!(runs_xml, "<w:r><w:t{space_attr}>{escaped}</w:t></w:r>");
            }
        }

        let mut ppr = String::from(r#"<w:pStyle w:val="CodeBlock"/>"#);
        if let Some(level) = self.consume_list_indent_for_non_list_style() {
            let left = u32::from(level).saturating_add(1).saturating_mul(720);
            let _ = write!(ppr, r#"<w:ind w:left="{left}"/>"#);
        } else if self.blockquote_depth > 0 {
            let left = self.blockquote_depth.saturating_mul(360);
            let _ = write!(ppr, r#"<w:ind w:left="{left}"/>"#);
        }

        let xml = format!("<w:p><w:pPr>{ppr}</w:pPr>{runs_xml}</w:p>");
        self.append_block_xml(&xml);
        Ok(())
    }

    pub(super) fn consume_list_indent_for_non_list_style(&mut self) -> Option<u8> {
        self.list_stack.last().map(|top| top.level)
    }

    pub(super) fn get_or_alloc_footnote_id(&mut self, label: &str) -> i32 {
        if let Some(&existing) = self.footnote_ids.get(label) {
            return existing;
        }
        let id = self.next_footnote_id;
        self.next_footnote_id = self.next_footnote_id.saturating_add(1);
        self.footnote_ids.insert(label.to_owned(), id);
        id
    }

    pub(super) fn current_story_rels_mut(&mut self) -> &mut StoryRels {
        if self.active_footnote.is_some() {
            &mut self.footnote_rels
        } else {
            &mut self.body_rels
        }
    }

    pub(super) fn in_active_link(&self) -> bool {
        self.active_para
            .as_ref()
            .is_some_and(|p| p.link_stack.iter().any(Option::is_some))
    }

    pub(super) fn ensure_paragraph_open(&mut self) -> Result<(), IoError> {
        if self.active_para.is_none() {
            self.open_paragraph(None)?;
        }
        Ok(())
    }

    pub(super) fn open_paragraph(&mut self, heading_level: Option<u8>) -> Result<(), IoError> {
        self.flush_open_paragraph()?;

        let in_table_cell = self.table_stack.last().is_some_and(|t| t.in_cell);
        let table_align = if in_table_cell {
            self.table_stack
                .last()
                .and_then(|t| t.alignments.get(t.current_cell_col).copied())
        } else {
            None
        };

        let (num_pr, list_indent_level) =
            if !in_table_cell && let Some(top) = self.list_stack.last_mut() {
                if top.item_needs_marker {
                    top.item_needs_marker = false;
                    (Some((top.num_id, top.level)), None)
                } else {
                    (None, Some(top.level))
                }
            } else {
                (None, None)
            };

        let blockquote_depth = if in_table_cell {
            0
        } else {
            self.blockquote_depth
        };

        let prepend_footnote_ref = self
            .active_footnote
            .as_mut()
            .is_some_and(|fn_state| std::mem::replace(&mut fn_state.needs_ref_mark, false));

        self.active_para = Some(ActiveParagraph {
            heading_level,
            blockquote_depth,
            num_pr,
            list_indent_level,
            table_align,
            prepend_footnote_ref,
            runs: RunBuffer::default(),
            link_stack: Vec::new(),
        });
        Ok(())
    }

    pub(super) fn flush_open_paragraph(&mut self) -> Result<(), IoError> {
        let Some(mut para) = self.active_para.take() else {
            return Ok(());
        };
        while let Some(link_opt) = para.link_stack.pop() {
            if let Some(link) = link_opt
                && !link.runs.is_empty()
            {
                let link_runs = link.runs.into_runs_xml()?;
                let escaped_id = escape_xml_attr(&link.rel_id)?;
                let wrapped =
                    format!(r#"<w:hyperlink r:id="{escaped_id}">{link_runs}</w:hyperlink>"#,);
                append_to_paragraph_target(&mut para, &wrapped)?;
            }
        }
        para.runs.flush_pending()?;
        let xml = build_paragraph_xml(&para);
        self.append_block_xml(&xml);
        Ok(())
    }

    pub(super) fn emit_text_run(&mut self, raw: &str, is_code: bool) -> Result<(), IoError> {
        if raw.is_empty() {
            return Ok(());
        }
        self.count_chars(raw)?;
        let clean = self.sanitize_text(raw).into_owned();
        let style = RunStyleKey::from_state(self.inline, is_code, self.in_active_link());
        if let Some(para) = self.active_para.as_mut() {
            append_text_to_paragraph_target(para, style, &clean)?;
        }
        Ok(())
    }

    pub(super) fn append_inline_xml(&mut self, xml: &str) -> Result<(), IoError> {
        if let Some(para) = self.active_para.as_mut() {
            append_to_paragraph_target(para, xml)?;
        }
        Ok(())
    }

    pub(super) fn append_block_xml(&mut self, xml: &str) {
        if let Some(tbl) = self.table_stack.last_mut()
            && tbl.in_cell
        {
            tbl.current_cell_xml.push_str(xml);
            return;
        }
        if let Some(fn_state) = self.active_footnote.as_mut() {
            fn_state.xml.push_str(xml);
            return;
        }
        self.body_xml.push_str(xml);
    }

    pub(super) fn finalize(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if self.in_code_block {
            self.finish_code_block()?;
        }
        if self.in_html_block {
            self.finish_html_block()?;
        }
        while !self.table_stack.is_empty() {
            self.finish_table_row();
            self.finish_table()?;
        }
        if self.active_footnote.is_some() {
            self.finish_footnote_definition()?;
        }

        let missing_ids: Vec<i32> = self
            .footnote_ids
            .values()
            .copied()
            .filter(|id| !self.footnotes.contains_key(id))
            .collect();
        for missing_id in missing_ids {
            self.push_loss_warning(
                "undefined Markdown footnote reference emitted as empty footnote",
            );
            self.footnotes
                .insert(missing_id, footnote_ref_only_paragraph());
        }

        if self.body_xml.is_empty() || self.body_xml.ends_with("</w:tbl>") {
            self.body_xml.push_str("<w:p/>");
        }
        Ok(())
    }

    pub(super) fn build_zip_bytes(&self) -> Result<Vec<u8>, IoError> {
        let has_footnotes = !self.footnotes.is_empty();
        let has_footnote_rels = has_footnotes && !self.footnote_rels.rels.is_empty();

        let content_types_xml = build_content_types_xml(&self.media_extensions, has_footnotes);
        let root_rels_xml = build_root_rels_xml();
        let doc_rels_xml = build_doc_rels_xml(&self.body_rels, has_footnotes)?;
        let document_xml = build_document_xml(&self.body_xml);
        let styles_xml = build_styles_xml();
        let settings_xml = build_settings_xml();
        let numbering_xml = build_numbering_xml(&self.num_defs);

        let mut owned_parts: Vec<(String, Vec<u8>)> = vec![
            (
                "[Content_Types].xml".to_owned(),
                content_types_xml.into_bytes(),
            ),
            ("_rels/.rels".to_owned(), root_rels_xml.into_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels_xml.into_bytes(),
            ),
            ("word/document.xml".to_owned(), document_xml.into_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
            ("word/numbering.xml".to_owned(), numbering_xml.into_bytes()),
        ];

        if has_footnotes {
            let footnotes_xml = build_footnotes_xml(&self.footnotes);
            owned_parts.push(("word/footnotes.xml".to_owned(), footnotes_xml.into_bytes()));
            if has_footnote_rels {
                let fn_rels_xml = build_rels_xml(&self.footnote_rels.rels)?;
                owned_parts.push((
                    "word/_rels/footnotes.xml.rels".to_owned(),
                    fn_rels_xml.into_bytes(),
                ));
            }
        }

        for item in &self.media {
            owned_parts.push((item.part_name.clone(), item.bytes.clone()));
        }

        let entries: Vec<(String, &[u8])> = owned_parts
            .iter()
            .map(|(name, data)| (name.clone(), data.as_slice()))
            .collect();
        Ok(write_zip_deterministic(&entries)?)
    }
}
