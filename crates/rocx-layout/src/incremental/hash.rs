use super::{
    ActiveColumnPage, BTreeMap, BibliographyStore, BlockBox, BuiltParagraphLines,
    CollectedCaptionEntry, CollectedTocEntry, Digest, DocGridType, FieldSettlementState,
    FontFallbackSpec, HeaderFooterCatalog, HyphenationSettings, InlineSpacerKind, LayoutOptions,
    OoxmlElement, OoxmlNode, PackageMetadata, PageBordersSpec, ParaCommentSpan, PartId,
    PendingSectionItem, RawNotePr, ResolvedBorderEdge, ResolvedNoteMarks, Script, SectionSpec,
    Sha256, ShapingOptions, StoryParagraph, StoryTable, StyleCascade, StyleCatalogMeta,
    TextDirection, TextMeasurer, effective_viewport_width_pt, find_wml_child, hash_enclosing_sdts,
    wml_attr,
};

pub(super) fn count_item_note_sites(item: &PendingSectionItem) -> (usize, usize) {
    let mut fn_count = 0usize;
    let mut en_count = 0usize;
    if let PendingSectionItem::Paragraph { para, .. } = item {
        for line in &para.lines {
            for sp in line.spacers.iter() {
                if let InlineSpacerKind::NoteReference { is_footnote, .. } = sp.kind {
                    if is_footnote {
                        fn_count += 1;
                    } else {
                        en_count += 1;
                    }
                }
            }
        }
    }
    (fn_count, en_count)
}

pub(super) fn page_ends_with_explicit_break(ap: &ActiveColumnPage) -> bool {
    for col in &ap.col_blocks {
        if let Some(BlockBox::Paragraph(last_p)) = col.last()
            && last_p.lines.last().is_some_and(|l| l.ended_by_page_break)
        {
            return true;
        }
    }
    false
}

pub(super) fn page_hf_dep_flags(
    catalog: &HeaderFooterCatalog,
    section_index: usize,
    spec: &SectionSpec,
    section_page_index: usize,
    display_page_number: u32,
    by_part: &BTreeMap<PartId, (bool, bool, bool)>,
) -> (bool, bool, bool) {
    let (hdr_role, ftr_role) = crate::header_footer::select_hf_roles(
        spec,
        catalog.even_and_odd_headers,
        section_page_index,
        display_page_number,
    );
    let mut flags = (false, false, false);
    if let Some(slots) = catalog.section_slots.get(section_index) {
        for pid_opt in [
            slots[hdr_role as usize].as_ref(),
            slots[ftr_role as usize].as_ref(),
        ] {
            if let Some(pid) = pid_opt
                && let Some(&(t, s, d)) = by_part.get(pid)
            {
                flags.0 |= t;
                flags.1 |= s;
                flags.2 |= d;
            }
        }
    }
    flags
}

pub(super) fn compute_item_neighbor_sig(item: &PendingSectionItem) -> u64 {
    match item {
        PendingSectionItem::Paragraph { para, .. } => compute_para_neighbor_sig(para),
        PendingSectionItem::Table { table, .. } => {
            let mut h = 0xcbf2_9ce4_8422_2325_u64;
            h ^= table.node_id().0;
            h = h.wrapping_mul(0x0100_0000_01b3);
            h ^= table.total_height_pt().to_bits();
            h.wrapping_mul(0x0100_0000_01b3)
        }
        PendingSectionItem::SubDocument { subdoc, .. } => {
            let mut h = 0xcbf2_9ce4_8422_2325_u64;
            h ^= subdoc.node_id.0;
            h = h.wrapping_mul(0x0100_0000_01b3);
            for &b in subdoc.target_path.as_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            h ^= u64::from(subdoc.locked);
            h.wrapping_mul(0x0100_0000_01b3)
        }
    }
}

pub(super) fn compute_opt_para_sig(p: Option<&BuiltParagraphLines>) -> u64 {
    p.map_or(0, compute_para_neighbor_sig)
}

pub(super) fn compute_para_neighbor_sig(p: &BuiltParagraphLines) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let mix = |acc: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *acc ^= u64::from(b);
            *acc = acc.wrapping_mul(0x0100_0000_01b3);
        }
    };
    if let Some(sid) = p.style_id.as_deref() {
        mix(&mut h, sid.as_bytes());
    }
    mix(
        &mut h,
        &p.para_style.space_before_pt.to_bits().to_le_bytes(),
    );
    mix(&mut h, &p.para_style.space_after_pt.to_bits().to_le_bytes());
    if let Some(dc) = p.para_style.drop_cap.as_deref() {
        mix(&mut h, &[1, dc.mode as u8, dc.lines]);
        mix(&mut h, &dc.distance_pt.to_bits().to_le_bytes());
    } else {
        mix(&mut h, &[0]);
    }
    if let Some(fp) = p.para_style.frame_pr() {
        mix(
            &mut h,
            &[
                1,
                fp.h_rule as u8,
                fp.wrap as u8,
                fp.h_anchor as u8,
                fp.v_anchor as u8,
                u8::from(fp.lock_anchor),
                fp.x_align.map_or(255, |a| a as u8),
                fp.y_align.map_or(255, |a| a as u8),
            ],
        );
        for v in [
            fp.width_pt.unwrap_or(-1.0),
            fp.height_pt.unwrap_or(-1.0),
            fp.h_space_pt,
            fp.v_space_pt,
            fp.x_pt.unwrap_or(f64::NAN),
            fp.y_pt.unwrap_or(f64::NAN),
        ] {
            mix(&mut h, &v.to_bits().to_le_bytes());
        }
    } else {
        mix(&mut h, &[0]);
    }
    mix(
        &mut h,
        &[
            u8::from(p.para_style.keep_next()),
            u8::from(p.para_style.keep_lines()),
            u8::from(p.para_style.widow_control()),
            u8::from(p.para_style.page_break_before()),
            u8::from(p.para_style.contextual_spacing()),
            u8::from(p.para_style.mirror_indents()),
            u8::from(p.para_style.borders.is_some()),
            u8::from(p.only_page_break),
            p.para_style.text_direction() as u8,
            u8::from(p.para_style.has_explicit_text_direction()),
            p.vertical_mode as u8,
        ],
    );
    mix(&mut h, &p.para_style.indent_left_pt.to_bits().to_le_bytes());
    mix(
        &mut h,
        &p.para_style.indent_right_pt.to_bits().to_le_bytes(),
    );
    mix(&mut h, &p.empty_line_height_pt.to_bits().to_le_bytes());
    mix(&mut h, &(p.lines.len() as u64).to_le_bytes());
    for line in &p.lines {
        let has_col_brk = line
            .spacers
            .iter()
            .any(|s| s.kind == InlineSpacerKind::ColumnBreak);
        mix(&mut h, &line.rect.height().to_bits().to_le_bytes());
        mix(&mut h, &line.rect.width().to_bits().to_le_bytes());
        mix(
            &mut h,
            &[u8::from(line.ended_by_page_break), u8::from(has_col_brk)],
        );
    }
    h
}

pub(super) fn hash_active_wrap_and_drop_cap(ap: &ActiveColumnPage) -> u64 {
    let mut h = hash_wrap_obstacles(&ap.wrap_obstacles);
    h ^= u64::from(ap.drop_cap_pair_active);
    h = h.wrapping_mul(0x0100_0000_01b3);
    if let Some(y) = ap.drop_cap_min_clear_y {
        h ^= 0x5a;
        h = h.wrapping_mul(0x0100_0000_01b3);
        h ^= y.to_bits();
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub(super) fn hash_wrap_obstacles(obs: &[crate::drawing::WrapObstacle]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let mix = |acc: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *acc ^= u64::from(b);
            *acc = acc.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(&mut h, &(obs.len() as u64).to_le_bytes());
    for o in obs {
        mix(&mut h, &o.outer_rect.x0.to_bits().to_le_bytes());
        mix(&mut h, &o.outer_rect.y0.to_bits().to_le_bytes());
        mix(&mut h, &o.outer_rect.x1.to_bits().to_le_bytes());
        mix(&mut h, &o.outer_rect.y1.to_bits().to_le_bytes());
        mix(&mut h, &[o.wrap_kind as u8, o.wrap_text as u8]);
        mix(&mut h, &o.dist.left.to_bits().to_le_bytes());
        mix(&mut h, &o.dist.right.to_bits().to_le_bytes());
        mix(&mut h, &o.dist.top.to_bits().to_le_bytes());
        mix(&mut h, &o.dist.bottom.to_bits().to_le_bytes());
    }
    h
}

pub(super) fn hash_str(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_le_bytes());
    h.update(s.as_bytes());
}

pub(super) fn hash_bytes(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}

pub(super) fn hash_opt_str(h: &mut Sha256, opt: Option<&str>) {
    match opt {
        Some(s) => {
            h.update([1]);
            hash_str(h, s);
        }
        None => h.update([0]),
    }
}

pub(super) fn hash_opt_f64(h: &mut Sha256, opt: Option<f64>) {
    match opt {
        Some(v) => {
            h.update([1]);
            h.update(v.to_bits().to_le_bytes());
        }
        None => h.update([0]),
    }
}

pub(super) fn hash_style_meta(h: &mut Sha256, meta: &StyleCatalogMeta) {
    h.update((meta.aliases.len() as u64).to_le_bytes());
    for (k, v) in &meta.aliases {
        hash_str(h, k);
        hash_str(h, v);
    }
    h.update((meta.outline_levels.len() as u64).to_le_bytes());
    for (k, v) in &meta.outline_levels {
        hash_str(h, k);
        h.update([*v]);
    }
}

pub(super) fn hash_metadata(h: &mut Sha256, m: &PackageMetadata) {
    hash_opt_str(h, m.title.as_deref());
    hash_opt_str(h, m.author.as_deref());
    hash_opt_str(h, m.subject.as_deref());
    hash_opt_str(h, m.keywords.as_deref());
    hash_opt_str(h, m.last_saved_by.as_deref());
    hash_opt_str(h, m.comments.as_deref());
    hash_opt_str(h, m.created.as_deref());
    hash_opt_str(h, m.modified.as_deref());
    hash_opt_str(h, m.last_printed.as_deref());
    hash_opt_str(h, m.revision.as_deref());
    hash_opt_str(h, m.attached_template.as_deref());
    h.update((m.doc_variables.len() as u64).to_le_bytes());
    for (k, v) in &m.doc_variables {
        hash_str(h, k);
        hash_str(h, v);
    }
    h.update((m.custom_properties.len() as u64).to_le_bytes());
    for (k, v) in &m.custom_properties {
        hash_str(h, k);
        hash_str(h, v);
    }
}

pub(super) fn hash_layout_options(h: &mut Sha256, opts: &LayoutOptions<'_>) {
    hash_opt_str(h, opts.document_filename);
    match opts.reference_datetime {
        Some(dt) => {
            h.update([1]);
            h.update(dt.year.to_le_bytes());
            h.update([dt.month, dt.day, dt.hour, dt.minute, dt.second]);
        }
        None => h.update([0]),
    }
    h.update((opts.field_overrides.len() as u64).to_le_bytes());
    for (k, v) in &opts.field_overrides {
        hash_str(h, k);
        hash_str(h, v);
    }
    match opts.default_section_size {
        Some(sz) => {
            h.update([1]);
            h.update(sz.width.0.to_le_bytes());
            h.update(sz.height.0.to_le_bytes());
        }
        None => h.update([0]),
    }
    match opts.default_section_margins {
        Some(mar) => {
            h.update([1]);
            h.update(mar.top.0.to_le_bytes());
            h.update(mar.right.0.to_le_bytes());
            h.update(mar.bottom.0.to_le_bytes());
            h.update(mar.left.0.to_le_bytes());
        }
        None => h.update([0]),
    }
    h.update([opts.markup_mode as u8]);
    h.update(opts.markup_filter.fingerprint().to_le_bytes());
    h.update([opts.view_mode as u8]);
    match effective_viewport_width_pt(opts) {
        Some(width_pt) => {
            h.update([1]);
            h.update(width_pt.to_le_bytes());
        }
        None => h.update([0]),
    }
    match opts.paragraph_composer {
        Some(mode) => h.update([1, mode as u8]),
        None => h.update([0]),
    }
    h.update((opts.locked_subdoc_rel_ids.len() as u64).to_le_bytes());
    for rel_id in &opts.locked_subdoc_rel_ids {
        hash_str(h, rel_id);
    }
    match opts.user_identity {
        Some(uid) => {
            h.update([1]);
            hash_str(h, &uid.name);
            hash_str(h, &uid.initials);
        }
        None => h.update([0]),
    }
    hash_opt_str(h, opts.user_address);
    if let Some(mm) = opts.mail_merge_preview {
        h.update([1]);
        h.update(mm.record_number.to_le_bytes());
        h.update(mm.merge_seq.to_le_bytes());
        h.update((mm.records.len() as u64).to_le_bytes());
        for rec in &mm.records {
            h.update((rec.len() as u64).to_le_bytes());
            for (k, v) in rec {
                hash_str(h, k);
                hash_str(h, v);
            }
        }
        h.update((mm.field_map.len() as u64).to_le_bytes());
        for fm in &mm.field_map {
            hash_str(h, fm.canonical_name.as_deref().unwrap_or(""));
            hash_str(h, fm.mapped_name.as_deref().unwrap_or(""));
        }
    }
}

pub(super) fn item_has_bookmark_markers(item: &PendingSectionItem) -> bool {
    match item {
        PendingSectionItem::Paragraph { para, .. } => {
            !para.bookmark_starts.is_empty()
                || !para.bookmark_ends.is_empty()
                || !para.bookmarks.is_empty()
        }
        PendingSectionItem::Table { table, .. } => table.has_bookmark_markers(),
        PendingSectionItem::SubDocument { .. } => false,
    }
}

pub(super) fn hash_para_enclosing_context(
    sp: &StoryParagraph,
    comment_spans: &[ParaCommentSpan],
) -> [u8; 32] {
    let base = hash_enclosing_sdts(&sp.enclosing_sdts);
    if sp.enclosing_block_rev.is_none()
        && !sp.block_allow_del_text
        && comment_spans.is_empty()
        && sp.leading_block_bookmarks.is_empty()
        && sp.trailing_block_bookmark_ends.is_empty()
    {
        return base;
    }
    let mut h = Sha256::new();
    h.update(base);
    h.update([u8::from(sp.block_allow_del_text)]);
    match &sp.enclosing_block_rev {
        Some((kind, author)) => {
            h.update([1, *kind as u8]);
            hash_opt_str(&mut h, author.as_deref());
        }
        None => h.update([0]),
    }
    h.update((sp.leading_block_bookmarks.len() as u64).to_le_bytes());
    for (id, name) in &sp.leading_block_bookmarks {
        hash_str(&mut h, id);
        hash_str(&mut h, name);
    }
    h.update((sp.trailing_block_bookmark_ends.len() as u64).to_le_bytes());
    for id in &sp.trailing_block_bookmark_ends {
        hash_str(&mut h, id);
    }
    h.update((comment_spans.len() as u64).to_le_bytes());
    for cs in comment_spans {
        hash_str(&mut h, &cs.comment_id);
        h.update(cs.utf16_start.to_le_bytes());
        h.update(cs.utf16_end.to_le_bytes());
        h.update([cs.author_color.0, u8::from(cs.is_start_paragraph)]);
    }
    h.finalize().into()
}

pub(super) fn hash_table_enclosing_context(tbl: &StoryTable) -> [u8; 32] {
    if tbl.enclosing_block_rev.is_none() && !tbl.block_allow_del_text {
        return [0; 32];
    }
    let mut h = Sha256::new();
    h.update([u8::from(tbl.block_allow_del_text)]);
    match &tbl.enclosing_block_rev {
        Some((kind, author)) => {
            h.update([1, *kind as u8]);
            hash_opt_str(&mut h, author.as_deref());
        }
        None => h.update([0]),
    }
    h.finalize().into()
}

pub(super) fn prewalk_table_sig_digest(ed: [u8; 32], tbl: &StoryTable) -> [u8; 32] {
    if tbl.enclosing_block_rev.is_none() && !tbl.block_allow_del_text {
        return ed;
    }
    let mut h = Sha256::new();
    h.update(ed);
    h.update(hash_table_enclosing_context(tbl));
    h.finalize().into()
}

pub(super) fn prewalk_sig_digest(
    ed: [u8; 32],
    sp: &StoryParagraph,
    comment_spans: &[ParaCommentSpan],
) -> [u8; 32] {
    if sp.enclosing_block_rev.is_none()
        && !sp.block_allow_del_text
        && comment_spans.is_empty()
        && sp.leading_block_bookmarks.is_empty()
        && sp.trailing_block_bookmark_ends.is_empty()
    {
        return ed;
    }
    let mut h = Sha256::new();
    h.update(ed);
    h.update(hash_para_enclosing_context(sp, comment_spans));
    h.finalize().into()
}

pub(super) fn hash_measurer_probe(h: &mut Sha256, measurer: &dyn TextMeasurer) {
    for fam in ["Calibri", "Times New Roman", "Arial"] {
        let (a, d, g) = measurer.font_line_metrics(fam, 11.0, false);
        let sw = measurer.space_width_pt(fam, 11.0);
        h.update(a.to_bits().to_le_bytes());
        h.update(d.to_bits().to_le_bytes());
        h.update(g.to_bits().to_le_bytes());
        h.update(sw.to_bits().to_le_bytes());
    }
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        east_asia: None,
        cs: Some("Arial"),
        hint: None,
    };
    if let Ok(run) = measurer.shape_text(
        "Ag",
        &spec,
        false,
        Script::Latin,
        &ShapingOptions::default(),
    ) {
        h.update(run.width_pt.to_bits().to_le_bytes());
    }
}

pub(super) fn hash_relationship(h: &mut Sha256, rel: &rocx_store::Relationship) {
    hash_opt_str(h, rel.owner.as_ref().map(PartId::as_str));
    hash_str(h, &rel.id);
    hash_str(h, &rel.rel_type);
    hash_str(h, &rel.raw_target);
    hash_opt_str(h, rel.resolved_target.as_ref().map(PartId::as_str));
    h.update((rel.order as u64).to_le_bytes());
}

pub(super) fn table_uses_vertical_flow(tbl_el: &OoxmlElement, cascade: &StyleCascade) -> bool {
    if let Some(tbl_pr) = find_wml_child(tbl_el, "tblPr")
        && let Some(style_id) = find_wml_child(tbl_pr, "tblStyle").and_then(|s| wml_attr(s, "val"))
    {
        for (def, _) in cascade.table_style_chain_entries(Some(style_id)) {
            let direct_vert = def.tc_pr.iter().any(|p| {
                p.local_name == "textDirection"
                    && p.attributes
                        .get("val")
                        .and_then(|s| TextDirection::parse_wml(s))
                        .is_some_and(TextDirection::is_vertical_flow)
            });
            let cond_vert = def.tbl_style_pr.iter().any(|c| {
                c.tc_pr.iter().any(|p| {
                    p.local_name == "textDirection"
                        && p.attributes
                            .get("val")
                            .and_then(|s| TextDirection::parse_wml(s))
                            .is_some_and(TextDirection::is_vertical_flow)
                })
            });
            if direct_vert || cond_vert {
                return true;
            }
        }
    }
    let mut stack = vec![(tbl_el, 0usize)];
    let mut visited = 0usize;
    while let Some((el, depth)) = stack.pop() {
        visited += 1;
        if visited > 4096 || depth > 16 {
            break;
        }
        if el.is_wml("textDirection")
            && wml_attr(el, "val")
                .and_then(TextDirection::parse_wml)
                .is_some_and(TextDirection::is_vertical_flow)
        {
            return true;
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(cel) = child {
                stack.push((cel, depth + 1));
            }
        }
    }
    false
}

pub(super) fn hash_section_spec(spec: &SectionSpec) -> [u8; 32] {
    let mut h = Sha256::new();
    for f in [
        spec.width_pt,
        spec.height_pt,
        spec.margin_top_signed_pt,
        spec.margin_bottom_signed_pt,
        spec.margin_top_pt,
        spec.margin_bottom_pt,
        spec.margin_left_pt,
        spec.margin_right_pt,
        spec.gutter_pt,
        spec.header_distance_pt,
        spec.footer_distance_pt,
    ] {
        h.update(f.to_bits().to_le_bytes());
    }
    h.update([
        u8::from(spec.rtl_gutter),
        u8::from(spec.gutter_at_top),
        u8::from(spec.mirror_margins),
        u8::from(spec.title_pg),
        u8::from(spec.no_endnote),
        u8::from(spec.has_column_sep),
        u8::from(spec.bidi),
        spec.break_type as u8,
        spec.pg_num_fmt as u8,
        spec.pg_num_chap_style.unwrap_or(0),
        spec.pg_num_chap_sep as u8,
        spec.form_prot.map_or(0, |b| if b { 2 } else { 1 }),
        spec.v_align as u8,
    ]);
    if spec.text_direction != TextDirection::LrTb {
        h.update([spec.text_direction as u8]);
    }
    match spec.paper_src {
        Some(ps) => {
            h.update([
                1,
                u8::from(ps.first_page_tray.is_some()),
                u8::from(ps.other_pages_tray.is_some()),
            ]);
            h.update(ps.first_page_tray.unwrap_or(0).to_le_bytes());
            h.update(ps.other_pages_tray.unwrap_or(0).to_le_bytes());
        }
        None => h.update([0]),
    }
    match spec.line_numbering {
        Some(ln) => {
            h.update([1, ln.restart as u8, u8::from(ln.distance_twips.is_some())]);
            h.update(ln.count_by.to_le_bytes());
            h.update(ln.start.to_le_bytes());
            h.update(ln.distance_twips.unwrap_or(0).to_le_bytes());
        }
        None => h.update([0]),
    }
    h.update(spec.pg_num_start.unwrap_or(0).to_le_bytes());
    h.update([u8::from(spec.pg_num_start.is_some())]);
    hash_opt_f64(&mut h, spec.grid_pitch_pt);
    if spec.doc_grid_type != DocGridType::Default {
        h.update([spec.doc_grid_type as u8]);
    }
    if let Some(cs) = spec.char_space_raw {
        h.update([1]);
        h.update(cs.to_le_bytes());
    }
    h.update((spec.columns.len() as u64).to_le_bytes());
    for col in &spec.columns {
        h.update(col.x_offset_pt.to_bits().to_le_bytes());
        h.update(col.width_pt.to_bits().to_le_bytes());
    }
    hash_page_borders(&mut h, spec.page_borders.as_ref());
    for r in &spec.hf_rels {
        hash_opt_str(&mut h, r.as_deref());
    }
    hash_raw_note_pr(&mut h, &spec.footnote_pr);
    hash_raw_note_pr(&mut h, &spec.endnote_pr);
    h.finalize().into()
}

pub(super) fn hash_hyphenation_settings(h: &mut Sha256, hs: HyphenationSettings) {
    h.update([u8::from(hs.auto_hyphenation), u8::from(hs.hyphenate_caps)]);
    h.update(hs.hyphenation_zone_twips.to_le_bytes());
    h.update(hs.consecutive_hyphen_limit.to_le_bytes());
    h.update([
        hs.min_word_length,
        hs.min_leading_chars,
        hs.min_trailing_chars,
        hs.across_page_rule as u8,
        u8::from(hs.word_spacing.enabled),
    ]);
    h.update(hs.word_spacing.min_pct.to_le_bytes());
    h.update(hs.word_spacing.desired_pct.to_le_bytes());
    h.update(hs.word_spacing.max_pct.to_le_bytes());
}

pub(super) fn hash_section_spec_with_hyphenation(
    spec: &SectionSpec,
    hs: HyphenationSettings,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(hash_section_spec(spec));
    hash_hyphenation_settings(&mut h, hs);
    h.finalize().into()
}

pub(super) fn hash_page_borders(h: &mut Sha256, pb: Option<&PageBordersSpec>) {
    match pb {
        Some(b) => {
            h.update([1, b.offset_from as u8, b.display as u8, b.z_order as u8]);
            hash_opt_border(h, b.top.as_ref());
            hash_opt_border(h, b.left.as_ref());
            hash_opt_border(h, b.bottom.as_ref());
            hash_opt_border(h, b.right.as_ref());
        }
        None => h.update([0]),
    }
}

pub(super) fn hash_opt_border(h: &mut Sha256, edge: Option<&ResolvedBorderEdge>) {
    match edge {
        Some(e) => {
            h.update([1]);
            match e.color {
                Some(c) => h.update([1, c.r, c.g, c.b]),
                None => h.update([0]),
            }
            hash_str(h, &e.val);
            h.update(e.width_pt.to_bits().to_le_bytes());
            h.update(e.space_pt.to_bits().to_le_bytes());
        }
        None => h.update([0]),
    }
}

pub(super) fn hash_raw_note_pr(h: &mut Sha256, nr: &RawNotePr) {
    hash_opt_str(h, nr.pos.as_deref());
    h.update([nr.num_fmt.map_or(255, |f| f as u8)]);
    h.update(nr.num_start.unwrap_or(0).to_le_bytes());
    h.update([u8::from(nr.num_start.is_some())]);
    hash_opt_str(h, nr.num_restart.as_deref());
}

pub(super) fn hash_seq_counters(seq: &BTreeMap<String, u32>) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let mix = |acc: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *acc ^= u64::from(b);
            *acc = acc.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(&mut h, &(seq.len() as u64).to_le_bytes());
    for (k, v) in seq {
        mix(&mut h, &(k.len() as u64).to_le_bytes());
        mix(&mut h, k.as_bytes());
        mix(&mut h, &v.to_le_bytes());
    }
    h
}

pub(super) fn hash_toc_entry(h: &mut Sha256, e: &CollectedTocEntry) {
    h.update([e.level]);
    hash_opt_str(h, e.number_prefix.as_deref());
    hash_str(h, &e.title);
    hash_opt_str(h, e.bookmark.as_deref());
    h.update((e.page_index as u64).to_le_bytes());
    hash_str(h, &e.page_number);
    h.update(e.target_paragraph_id.0.to_le_bytes());
    hash_opt_str(h, e.tc_identifier.as_deref());
}

pub(super) fn hash_caption_entry(h: &mut Sha256, c: &CollectedCaptionEntry) {
    hash_str(h, &c.label);
    h.update(c.seq_value.to_le_bytes());
    hash_str(h, &c.text);
    hash_opt_str(h, c.bookmark.as_deref());
    h.update((c.page_index as u64).to_le_bytes());
    hash_str(h, &c.page_number);
    h.update(c.paragraph_id.0.to_le_bytes());
}

pub(super) fn hash_style_occ_map(h: &mut Sha256, map: &BTreeMap<String, Vec<(usize, String)>>) {
    h.update((map.len() as u64).to_le_bytes());
    for (sid, occs) in map {
        hash_str(h, sid);
        h.update((occs.len() as u64).to_le_bytes());
        for (pi, txt) in occs {
            h.update((*pi as u64).to_le_bytes());
            hash_str(h, txt);
        }
    }
}

pub(super) fn hash_ta_entry(h: &mut Sha256, ta: &crate::fields::CollectedTaEntry) {
    hash_str(h, &ta.long_citation);
    hash_opt_str(h, ta.short_citation.as_deref());
    h.update([
        ta.category,
        u8::from(ta.bold_page),
        u8::from(ta.italic_page),
    ]);
    hash_opt_str(h, ta.range_bookmark.as_deref());
    h.update((ta.page_index as u64).to_le_bytes());
    hash_str(h, &ta.page_number);
    h.update(ta.paragraph_id.0.to_le_bytes());
}

pub(super) fn hash_settlement_for_block(h: &mut Sha256, st: &FieldSettlementState) {
    h.update((st.total_pages as u64).to_le_bytes());
    h.update((st.set_variables.len() as u64).to_le_bytes());
    for (k, v) in &st.set_variables {
        hash_str(h, k);
        hash_str(h, v);
    }
    h.update((st.ta_entries.len() as u64).to_le_bytes());
    for ta in &st.ta_entries {
        hash_ta_entry(h, ta);
    }
    h.update((st.toc_entries.len() as u64).to_le_bytes());
    for e in &st.toc_entries {
        hash_toc_entry(h, e);
    }
    h.update((st.caption_entries.len() as u64).to_le_bytes());
    for c in &st.caption_entries {
        hash_caption_entry(h, c);
    }
    h.update((st.index_entries.len() as u64).to_le_bytes());
    for ie in &st.index_entries {
        hash_str(h, &ie.text);
        hash_str(h, &ie.main_entry);
        hash_opt_str(h, ie.sub_entry.as_deref());
        hash_opt_str(h, ie.sub_sub_entry.as_deref());
        hash_opt_str(h, ie.cross_ref_text.as_deref());
        hash_opt_str(h, ie.range_bookmark.as_deref());
        h.update([u8::from(ie.bold_page), u8::from(ie.italic_page)]);
        hash_opt_str(h, ie.entry_type.as_deref());
        h.update((ie.page_index as u64).to_le_bytes());
        hash_str(h, &ie.page_number);
        h.update(ie.paragraph_id.0.to_le_bytes());
    }
    h.update((st.cited_tags.len() as u64).to_le_bytes());
    for tag in &st.cited_tags {
        hash_str(h, tag);
    }
    h.update((st.bookmarks.len() as u64).to_le_bytes());
    for (k, bm) in &st.bookmarks {
        hash_str(h, k);
        hash_str(h, bm.part_id.as_str());
        h.update(bm.paragraph_id.0.to_le_bytes());
        h.update((bm.page_index as u64).to_le_bytes());
        hash_str(h, &bm.display_page_number);
        h.update((bm.end_page_index as u64).to_le_bytes());
        hash_str(h, &bm.end_display_page_number);
        h.update([bm.outline_level.unwrap_or(0)]);
        hash_str(h, &bm.text);
    }
    h.update((st.bookmark_id_to_name.len() as u64).to_le_bytes());
    for (k, v) in &st.bookmark_id_to_name {
        hash_str(h, k);
        hash_str(h, v);
    }
    h.update((st.blocked_ref_bookmarks.len() as u64).to_le_bytes());
    for bm in &st.blocked_ref_bookmarks {
        hash_str(h, bm);
    }
    hash_style_occ_map(h, &st.style_occurrences);
    hash_style_occ_map(h, &st.style_number_occurrences);
    h.update((st.paragraph_pages.len() as u64).to_le_bytes());
    for (nid, pi) in &st.paragraph_pages {
        h.update(nid.0.to_le_bytes());
        h.update((pi.page_index as u64).to_le_bytes());
        h.update(pi.display_page_number.to_le_bytes());
        hash_str(h, &pi.formatted_page_number);
        h.update((pi.section_index as u64).to_le_bytes());
        h.update((pi.section_page_count as u64).to_le_bytes());
        h.update([pi.page_number_format as u8]);
    }
    h.update((st.paragraph_order.len() as u64).to_le_bytes());
    for (nid, ord) in &st.paragraph_order {
        h.update(nid.0.to_le_bytes());
        h.update((*ord as u64).to_le_bytes());
    }
}

pub(super) fn hash_bibliography(h: &mut Sha256, bib: &BibliographyStore) {
    hash_str(h, bib.selected_style.as_id_str());
    h.update((bib.sources.len() as u64).to_le_bytes());
    for (tag, src) in &bib.sources {
        hash_str(h, tag);
        hash_str(h, src.source_type.as_ooxml_str());
        hash_str(h, &src.title);
        hash_str(h, &src.year);
        hash_str(h, &src.publisher);
        hash_str(h, &src.city);
        hash_str(h, &src.journal_name);
        hash_str(h, &src.volume);
        hash_str(h, &src.issue);
        hash_str(h, &src.pages);
        hash_str(h, &src.url);
        hash_str(h, &src.doi);
        hash_str(h, &src.access_date);
        h.update((src.authors.len() as u64).to_le_bytes());
        for a in &src.authors {
            hash_str(h, &a.first);
            hash_str(h, &a.middle);
            hash_str(h, &a.last);
            hash_opt_str(h, a.corporate.as_deref());
        }
    }
}

pub(super) fn hash_note_marks(h: &mut Sha256, nm: &ResolvedNoteMarks) {
    h.update((nm.marks.len() as u64).to_le_bytes());
    for ((is_fn, id), lbl) in &nm.marks {
        h.update([u8::from(*is_fn)]);
        h.update(id.to_le_bytes());
        hash_str(h, lbl.as_ref());
    }
    h.update((nm.custom_marked.len() as u64).to_le_bytes());
    for (is_fn, id) in &nm.custom_marked {
        h.update([u8::from(*is_fn)]);
        h.update(id.to_le_bytes());
    }
}
