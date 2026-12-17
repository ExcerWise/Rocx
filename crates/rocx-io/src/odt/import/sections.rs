use super::*;

// ============================================================================
// Master Pages, Sections, Headers & Footers
// ============================================================================

impl OdtImportContext<'_> {
    pub(super) fn before_body_block_master(
        &mut self,
        out: &mut String,
        master_name: Option<&str>,
        page_num_start: Option<u32>,
    ) -> Result<(), IoError> {
        if master_name.is_none() && page_num_start.is_none() {
            return Ok(());
        }
        if !self.sections.section_has_content {
            if let Some(mp) = master_name {
                self.sections.current_master = Some(mp.to_owned());
            }
            if let Some(pn) = page_num_start {
                self.sections.pending_page_num_start = Some(pn);
            }
            return Ok(());
        }
        out.push_str("<w:p><w:pPr>");
        self.emit_section_pr(out, false)?;
        out.push_str("</w:pPr></w:p>");
        if let Some(mp) = master_name {
            self.sections.current_master = Some(mp.to_owned());
        }
        self.sections.pending_page_num_start = page_num_start;
        Ok(())
    }

    pub(super) fn emit_final_sect_pr(&mut self, out: &mut String) -> Result<(), IoError> {
        self.emit_section_pr(out, true)
    }

    pub(super) fn emit_section_pr(
        &mut self,
        out: &mut String,
        _is_final: bool,
    ) -> Result<(), IoError> {
        let mp_name = self.sections.current_master.clone();
        let slots = match mp_name.as_deref() {
            Some(name) => Some(self.ensure_master_rendered(name)?),
            None => None,
        };
        let layout = mp_name
            .as_deref()
            .and_then(|name| self.catalog.master_page(name))
            .and_then(|mp| self.catalog.page_layout(&mp.page_layout_name))
            .cloned()
            .unwrap_or_default();

        let title_pg = slots
            .as_ref()
            .is_some_and(|s| s.hdr_first.is_some() || s.ftr_first.is_some());
        let prev = self.sections.prev_slots.clone();
        let next_slots = self.resolve_section_hf_slots(slots.as_ref(), &prev)?;

        out.push_str("<w:sectPr>");
        self.write_hf_references(out, &next_slots)?;
        self.sections.prev_slots = next_slots;

        write_sect_layout_children(
            out,
            &layout,
            self.sections.pending_page_num_start.take(),
            title_pg,
            self.catalog.line_numbering(),
        )?;
        out.push_str("</w:sectPr>");
        Ok(())
    }

    pub(super) fn resolve_section_hf_slots(
        &mut self,
        current: Option<&MasterPageSlotParts>,
        prev: &MasterPageSlotParts,
    ) -> Result<MasterPageSlotParts, IoError> {
        let mut resolved = current.cloned().unwrap_or_default();
        if resolved.hdr_default.is_none() && prev.hdr_default.is_some() {
            resolved.hdr_default = Some(self.ensure_blank_hdr());
        }
        if resolved.hdr_first.is_none() && prev.hdr_first.is_some() {
            resolved.hdr_first = Some(self.ensure_blank_hdr());
        }
        if resolved.hdr_even.is_none() && prev.hdr_even.is_some() {
            resolved.hdr_even = Some(self.ensure_blank_hdr());
        }
        if resolved.ftr_default.is_none() && prev.ftr_default.is_some() {
            resolved.ftr_default = Some(self.ensure_blank_ftr());
        }
        if resolved.ftr_first.is_none() && prev.ftr_first.is_some() {
            resolved.ftr_first = Some(self.ensure_blank_ftr());
        }
        if resolved.ftr_even.is_none() && prev.ftr_even.is_some() {
            resolved.ftr_even = Some(self.ensure_blank_ftr());
        }
        Ok(resolved)
    }

    pub(super) fn ensure_blank_hdr(&mut self) -> String {
        if let Some(p) = &self.sections.blank_hdr_part {
            return p.clone();
        }
        let xml = format!(
            r#"{XML_HEADER}<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:p/></w:hdr>"#
        );
        let xml_pair = format!(
            r#"{XML_HEADER}<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:p></w:p></w:hdr>"#
        );
        if let Some((ep, _)) = self.sections.header_parts.iter().find(|(ep, ex)| {
            (ex == &xml || ex == &xml_pair)
                && !self.sections.part_rels.contains_key(&hf_rels_path_for(ep))
        }) {
            let p = ep.clone();
            self.sections.blank_hdr_part = Some(p.clone());
            return p;
        }
        let num = self.sections.header_parts.len() + 1;
        let path = format!("word/header{num}.xml");
        self.sections.header_parts.push((path.clone(), xml));
        self.sections.blank_hdr_part = Some(path.clone());
        path
    }

    pub(super) fn ensure_blank_ftr(&mut self) -> String {
        if let Some(p) = &self.sections.blank_ftr_part {
            return p.clone();
        }
        let xml = format!(
            r#"{XML_HEADER}<w:ftr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:p/></w:ftr>"#
        );
        let xml_pair = format!(
            r#"{XML_HEADER}<w:ftr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:p></w:p></w:ftr>"#
        );
        if let Some((ep, _)) = self.sections.footer_parts.iter().find(|(ep, ex)| {
            (ex == &xml || ex == &xml_pair)
                && !self.sections.part_rels.contains_key(&hf_rels_path_for(ep))
        }) {
            let p = ep.clone();
            self.sections.blank_ftr_part = Some(p.clone());
            return p;
        }
        let num = self.sections.footer_parts.len() + 1;
        let path = format!("word/footer{num}.xml");
        self.sections.footer_parts.push((path.clone(), xml));
        self.sections.blank_ftr_part = Some(path.clone());
        path
    }

    pub(super) fn write_hf_references(
        &mut self,
        out: &mut String,
        slots: &MasterPageSlotParts,
    ) -> Result<(), IoError> {
        for (kind_tag, rel_type, slot_kind, part_opt) in [
            (
                "w:headerReference",
                REL_TYPE_HEADER,
                "default",
                slots.hdr_default.as_deref(),
            ),
            (
                "w:headerReference",
                REL_TYPE_HEADER,
                "first",
                slots.hdr_first.as_deref(),
            ),
            (
                "w:headerReference",
                REL_TYPE_HEADER,
                "even",
                slots.hdr_even.as_deref(),
            ),
            (
                "w:footerReference",
                REL_TYPE_FOOTER,
                "default",
                slots.ftr_default.as_deref(),
            ),
            (
                "w:footerReference",
                REL_TYPE_FOOTER,
                "first",
                slots.ftr_first.as_deref(),
            ),
            (
                "w:footerReference",
                REL_TYPE_FOOTER,
                "even",
                slots.ftr_even.as_deref(),
            ),
        ] {
            if let Some(part) = part_opt {
                let target = part.strip_prefix("word/").unwrap_or(part).to_owned();
                let rid = self.doc_rels.alloc_rel(rel_type, target, false);
                let _ = write!(out, r#"<{kind_tag} w:type="{slot_kind}" r:id="{rid}"/>"#);
            }
        }
        Ok(())
    }

    pub(super) fn ensure_master_rendered(
        &mut self,
        name: &str,
    ) -> Result<MasterPageSlotParts, IoError> {
        if let Some(cached) = self.sections.rendered_masters.get(name) {
            return Ok(cached.clone());
        }
        self.cancel.check()?;
        let Some(mp) = self.catalog.master_page(name).cloned() else {
            return Ok(MasterPageSlotParts::default());
        };
        let mut slots = MasterPageSlotParts::default();
        if let Some(el) = &mp.header {
            slots.hdr_default = Some(self.render_hf_part(el, true)?);
        }
        if let Some(el) = &mp.header_first {
            slots.hdr_first = Some(self.render_hf_part(el, true)?);
        }
        if let Some(el) = &mp.header_left {
            slots.hdr_even = Some(self.render_hf_part(el, true)?);
            self.sections.needs_even_and_odd_headers = true;
        }
        if let Some(el) = &mp.footer {
            slots.ftr_default = Some(self.render_hf_part(el, false)?);
        }
        if let Some(el) = &mp.footer_first {
            slots.ftr_first = Some(self.render_hf_part(el, false)?);
        }
        if let Some(el) = &mp.footer_left {
            slots.ftr_even = Some(self.render_hf_part(el, false)?);
            self.sections.needs_even_and_odd_headers = true;
        }
        self.sections
            .rendered_masters
            .insert(name.to_owned(), slots.clone());
        Ok(slots)
    }

    pub(super) fn render_hf_part(
        &mut self,
        elem: &RawXmlElement,
        is_header: bool,
    ) -> Result<String, IoError> {
        let (part_path, rels_path, root_tag) = if is_header {
            let n = self.sections.header_parts.len() + 1;
            (
                format!("word/header{n}.xml"),
                format!("word/_rels/header{n}.xml.rels"),
                "w:hdr",
            )
        } else {
            let n = self.sections.footer_parts.len() + 1;
            (
                format!("word/footer{n}.xml"),
                format!("word/_rels/footer{n}.xml.rels"),
                "w:ftr",
            )
        };

        self.active_hf_rels = Some((rels_path.clone(), PartRelAlloc::default()));
        let mut inner = String::new();
        let mut state = StoryStreamState::default();
        emit_block_children(
            self,
            &mut inner,
            &mut state,
            elem,
            StoryKind::HeaderFooter,
            0,
        )?;
        flush_unclosed_story_markers(self, &mut inner, &mut state);
        if inner.is_empty() {
            inner.push_str("<w:p/>");
        }

        let xml = format!(
            r#"{XML_HEADER}<{root_tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">{inner}</{root_tag}>"#
        );
        let took_alloc = self.active_hf_rels.take();
        let has_rels = took_alloc.as_ref().is_some_and(|(_, a)| !a.is_empty());
        if !has_rels {
            let existing = if is_header {
                &self.sections.header_parts
            } else {
                &self.sections.footer_parts
            };
            if let Some((ep, _)) = existing.iter().find(|(ep, ex)| {
                let er = hf_rels_path_for(ep);
                ex == &xml && !self.sections.part_rels.contains_key(&er)
            }) {
                return Ok(ep.clone());
            }
        }
        if let Some((path, alloc)) = took_alloc
            && !alloc.is_empty()
        {
            self.sections.part_rels.insert(path, alloc);
        }
        if is_header {
            self.sections.header_parts.push((part_path.clone(), xml));
        } else {
            self.sections.footer_parts.push((part_path.clone(), xml));
        }
        Ok(part_path)
    }
}
