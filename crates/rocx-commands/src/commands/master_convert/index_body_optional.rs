use super::{
    BTreeMap, BlockBox, BodyBlockIndex, CompatibilityProfile, DocumentLayout, Event,
    FALLBACK_BLOCKS_PER_PAGE, HashMap, MAX_DESCENDANT_DEPTH, MAX_MASTER_SUBDOCS,
    MAX_SPLIT_TITLE_CHARS, NodeId, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PageBlockInfo,
    PartId, Reader, SplitStrategy, StyleCascade, SuggestedSplit, TITLE_LOOKAHEAD_BLOCKS,
    ThemeCatalog, body_movable_len, build_style_heading_fallbacks, find_body_element,
    project_final_paragraph_text, read_app_properties_summary, resolve_paragraph_outline_level,
};

pub(super) fn build_pkg_cascade(pkg: &OoxmlPackage) -> (StyleCascade, BTreeMap<String, u8>) {
    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    let fallbacks = build_style_heading_fallbacks(pkg);
    (cascade, fallbacks)
}

pub(super) fn element_has_ppr_sect_pr(elem: &OoxmlElement) -> bool {
    if elem.kind != NodeKind::Paragraph {
        return false;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("pPr"))
        .is_some_and(|ppr| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("sectPr"))
        })
}

pub(super) fn map_block_descendants(
    root: &OoxmlElement,
    body_idx: usize,
    node_to_body_idx: &mut HashMap<NodeId, usize>,
) {
    let mut stack: Vec<(&OoxmlElement, usize)> = vec![(root, 0)];
    while let Some((elem, depth)) = stack.pop() {
        node_to_body_idx.insert(elem.id, body_idx);
        if depth >= MAX_DESCENDANT_DEPTH {
            continue;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                stack.push((ce, depth + 1));
            }
        }
    }
}

pub(super) fn normalize_title_text(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len().min(MAX_SPLIT_TITLE_CHARS + 8));
    let mut prev_ws = true;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                normalized.push(' ');
                prev_ws = true;
            }
        } else {
            normalized.push(ch);
            prev_ws = false;
        }
    }
    let trimmed = normalized.trim();
    if trimmed.chars().count() <= MAX_SPLIT_TITLE_CHARS {
        return trimmed.to_owned();
    }
    let prefix: String = trimmed.chars().take(MAX_SPLIT_TITLE_CHARS - 1).collect();
    format!("{}…", prefix.trim_end())
}

pub(super) fn first_paragraph_text_in_block(elem: &OoxmlElement) -> Option<String> {
    if elem.kind == NodeKind::Paragraph {
        let text = normalize_title_text(&project_final_paragraph_text(elem));
        return (!text.is_empty()).then_some(text);
    }
    let mut stack: Vec<(&OoxmlElement, usize)> = vec![(elem, 0)];
    while let Some((cur, depth)) = stack.pop() {
        if cur.kind == NodeKind::Paragraph {
            let text = normalize_title_text(&project_final_paragraph_text(cur));
            if !text.is_empty() {
                return Some(text);
            }
            continue;
        }
        if depth >= MAX_DESCENDANT_DEPTH {
            continue;
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, depth + 1));
            }
        }
    }
    None
}

pub(super) fn extract_split_title(
    movable_blocks: &[&OoxmlElement],
    start_idx: usize,
    split_num: usize,
) -> String {
    let limit = (start_idx + TITLE_LOOKAHEAD_BLOCKS).min(movable_blocks.len());
    for block in &movable_blocks[start_idx..limit] {
        if let Some(title) = first_paragraph_text_in_block(block) {
            return title;
        }
    }
    format!("Section {split_num}")
}

/// Extracts display titles at or near each `start_indices` entry in `pkg`'s `w:body`.
pub(crate) fn extract_segment_headings_for_blocks(
    pkg: &OoxmlPackage,
    start_indices: &[usize],
) -> Vec<String> {
    let Some(body) = find_body_element(pkg) else {
        return (1..=start_indices.len())
            .map(|i| format!("Section {i}"))
            .collect();
    };
    let movable_len = body_movable_len(body);
    let movable_blocks: Vec<&OoxmlElement> = body.children[..movable_len]
        .iter()
        .filter_map(|n| n.as_element().map(std::ops::Deref::deref))
        .collect();
    start_indices
        .iter()
        .enumerate()
        .map(|(i, &start_idx)| {
            if start_idx < movable_blocks.len() {
                extract_split_title(&movable_blocks, start_idx, i + 1)
            } else {
                format!("Section {}", i + 1)
            }
        })
        .collect()
}

pub(super) fn classify_field_instruction(instr: &str, has_toc: &mut bool, has_index: &mut bool) {
    let Some(keyword) = instr.split_whitespace().next() else {
        return;
    };
    if keyword.eq_ignore_ascii_case("TOC") {
        *has_toc = true;
    } else if keyword.eq_ignore_ascii_case("INDEX") || keyword.eq_ignore_ascii_case("XE") {
        *has_index = true;
    }
}

pub(super) fn collect_text_recursive(elem: &OoxmlElement, buf: &mut String) {
    let mut stack: Vec<(&OoxmlNode, usize)> = elem.children.iter().rev().map(|c| (c, 0)).collect();
    while let Some((node, depth)) = stack.pop() {
        match node {
            OoxmlNode::Text(t) => buf.push_str(&t.value),
            OoxmlNode::Element(ce) if depth < MAX_DESCENDANT_DEPTH => {
                for child in ce.children.iter().rev() {
                    stack.push((child, depth + 1));
                }
            }
            OoxmlNode::Element(_) => {}
        }
    }
}

pub(super) fn scan_paragraph_fields(para: &OoxmlElement, has_toc: &mut bool, has_index: &mut bool) {
    let mut stack: Vec<(&OoxmlElement, usize)> = vec![(para, 0)];
    let mut collecting_instr = false;
    let mut instr_buf = String::new();
    while let Some((elem, depth)) = stack.pop() {
        if elem.kind == NodeKind::FldSimple || elem.is_wml("fldSimple") {
            if let Some(instr) = elem.wml_attr("instr") {
                classify_field_instruction(instr, has_toc, has_index);
            }
        } else if elem.is_wml("fldChar") {
            match elem.wml_attr("fldCharType") {
                Some("begin") => {
                    collecting_instr = true;
                    instr_buf.clear();
                }
                Some("separate" | "end") if collecting_instr => {
                    classify_field_instruction(&instr_buf, has_toc, has_index);
                    collecting_instr = false;
                    instr_buf.clear();
                }
                _ => {}
            }
        } else if elem.is_wml("instrText") {
            if collecting_instr {
                collect_text_recursive(elem, &mut instr_buf);
            } else {
                let mut local = String::new();
                collect_text_recursive(elem, &mut local);
                classify_field_instruction(&local, has_toc, has_index);
            }
        }
        if depth < MAX_DESCENDANT_DEPTH {
            for child in elem.children.iter().rev() {
                if let Some(ce) = child.as_element() {
                    stack.push((ce, depth + 1));
                }
            }
        }
    }
    if collecting_instr && !instr_buf.is_empty() {
        classify_field_instruction(&instr_buf, has_toc, has_index);
    }
}

pub(super) fn sdt_gallery_name(sdt: &OoxmlElement) -> Option<&str> {
    sdt.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sdtPr"))
        .and_then(|pr| {
            pr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("docPartObj"))
        })
        .and_then(|obj| {
            obj.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("docPartGallery"))
        })
        .and_then(|g| g.wml_attr("val"))
}

pub(super) fn scan_block_toc_and_index(
    block: &OoxmlElement,
    has_toc: &mut bool,
    has_index: &mut bool,
) {
    let mut stack: Vec<(&OoxmlElement, usize)> = vec![(block, 0)];
    while let Some((elem, depth)) = stack.pop() {
        if *has_toc && *has_index {
            return;
        }
        if elem.is_wml("sdt")
            && let Some(gallery) = sdt_gallery_name(elem)
        {
            if gallery.eq_ignore_ascii_case("Table of Contents")
                || gallery.eq_ignore_ascii_case("TOC")
            {
                *has_toc = true;
            } else if gallery.eq_ignore_ascii_case("Index") {
                *has_index = true;
            }
        }
        if elem.kind == NodeKind::Paragraph {
            scan_paragraph_fields(elem, has_toc, has_index);
            continue;
        }
        if depth < MAX_DESCENDANT_DEPTH {
            for child in elem.children.iter().rev() {
                if let Some(ce) = child.as_element() {
                    stack.push((ce, depth + 1));
                }
            }
        }
    }
}

pub(super) fn count_rendered_page_breaks(block: &OoxmlElement) -> (usize, bool) {
    let mut total = 0usize;
    let mut starts_before_text = false;
    let mut seen_non_empty_text = false;
    let mut stack: Vec<(&OoxmlNode, usize)> = block.children.iter().rev().map(|c| (c, 0)).collect();
    while let Some((node, depth)) = stack.pop() {
        match node {
            OoxmlNode::Text(t) => {
                if !t.value.trim().is_empty() {
                    seen_non_empty_text = true;
                }
            }
            OoxmlNode::Element(elem) => {
                if elem.is_wml("lastRenderedPageBreak") {
                    total += 1;
                    if !seen_non_empty_text {
                        starts_before_text = true;
                    }
                    continue;
                }
                if depth < MAX_DESCENDANT_DEPTH {
                    for child in elem.children.iter().rev() {
                        stack.push((child, depth + 1));
                    }
                }
            }
        }
    }
    (total, starts_before_text)
}

pub(super) fn parse_app_xml_pages_raw(bytes: &[u8]) -> Option<usize> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut in_pages = false;
    let mut text_buf = String::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                if e.local_name().as_ref() == "Pages" {
                    in_pages = true;
                    text_buf.clear();
                }
            }
            Ok(Event::Text(e)) if in_pages => {
                text_buf.push_str(e.as_ref());
            }
            Ok(Event::End(e)) if in_pages && e.local_name().as_ref() == "Pages" => {
                return text_buf.trim().parse::<usize>().ok().filter(|&n| n > 0);
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => {}
        }
        buf.clear();
    }
}

pub(super) fn read_app_xml_page_count(pkg: &OoxmlPackage) -> Option<usize> {
    if let Some(pages) = read_app_properties_summary(pkg).pages
        && pages > 0
        && let Ok(n) = usize::try_from(pages)
    {
        return Some(n);
    }
    if let Ok(app_id) = PartId::new("docProps/app.xml")
        && let Some(raw) = pkg.raw_parts().get(&app_id)
        && let Some(pages) = parse_app_xml_pages_raw(raw)
    {
        return Some(pages);
    }
    for (part_id, raw) in pkg.raw_parts() {
        if part_id.as_str().eq_ignore_ascii_case("docProps/app.xml")
            && let Some(pages) = parse_app_xml_pages_raw(raw)
        {
            return Some(pages);
        }
    }
    None
}

pub(super) fn estimate_page_count_and_block_pages(
    pkg: &OoxmlPackage,
    movable_len: usize,
    rendered_breaks_per_block: &[(usize, bool)],
    total_rendered_breaks: usize,
) -> (usize, Vec<usize>) {
    let est_pages = read_app_xml_page_count(pkg).unwrap_or_else(|| {
        if total_rendered_breaks > 0 {
            total_rendered_breaks + 1
        } else {
            (movable_len / FALLBACK_BLOCKS_PER_PAGE).max(1)
        }
    });
    if movable_len == 0 {
        return (est_pages, Vec::new());
    }

    let max_page_idx = est_pages.saturating_sub(1);
    let mut block_est_pages = Vec::with_capacity(movable_len);
    if total_rendered_breaks > 0 {
        let raw_pages = total_rendered_breaks + 1;
        let mut cum_breaks = 0usize;
        for &(breaks_here, starts_before_text) in rendered_breaks_per_block {
            let raw_page = if starts_before_text && breaks_here > 0 {
                cum_breaks + 1
            } else {
                cum_breaks
            };
            let scaled = if est_pages == raw_pages {
                raw_page
            } else {
                (raw_page.saturating_mul(est_pages)) / raw_pages
            };
            block_est_pages.push(scaled.min(max_page_idx));
            cum_breaks += breaks_here;
        }
    } else {
        for idx in 0..movable_len {
            let scaled = ((idx.saturating_mul(est_pages)) / movable_len).min(max_page_idx);
            block_est_pages.push(scaled);
        }
    }

    (est_pages, block_est_pages)
}

pub(super) fn collect_page_body_indices(
    blocks: &[BlockBox],
    main_id: &PartId,
    node_to_body_idx: &HashMap<NodeId, usize>,
    out: &mut Vec<usize>,
) {
    for block in blocks {
        match block {
            BlockBox::SubDocument(_) => {}
            BlockBox::Paragraph(p) => {
                if &p.part_id == main_id
                    && let Some(&idx) = node_to_body_idx.get(&p.paragraph_id)
                {
                    out.push(idx);
                }
            }
            BlockBox::Table(t) => {
                if &t.part_id == main_id
                    && let Some(&idx) = node_to_body_idx.get(&t.node_id)
                {
                    out.push(idx);
                }
            }
        }
    }
}

pub(super) fn index_body_and_optional_pages<'a>(
    pkg: &'a OoxmlPackage,
    layout_opt: Option<&DocumentLayout>,
) -> BodyBlockIndex<'a> {
    let Some(body) = find_body_element(pkg) else {
        let page_infos = layout_opt.map_or_else(Vec::new, |layout| {
            layout
                .pages
                .iter()
                .map(|p| PageBlockInfo {
                    page_index: p.page_index,
                    display_page_number: p.display_page_number,
                    first_new_block_idx: None,
                    is_continuation_only: true,
                    heading_title: None,
                    heading_level: None,
                })
                .collect()
        });
        let estimated_page_count = layout_opt
            .map(|l| l.pages.len())
            .unwrap_or_else(|| read_app_xml_page_count(pkg).unwrap_or(1));
        return BodyBlockIndex {
            movable_blocks: Vec::new(),
            block_outline_levels: Vec::new(),
            block_first_page: Vec::new(),
            page_infos,
            heading_counts: [0; 3],
            xml_section_count: 0,
            section_starts: Vec::new(),
            has_toc_xml: false,
            has_index_xml: false,
            estimated_page_count,
            block_est_pages: Vec::new(),
        };
    };

    let movable_len = body_movable_len(body);
    let has_trailing_sect_pr = body.children[movable_len..]
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.is_wml("sectPr"));
    let movable_blocks: Vec<&OoxmlElement> = body.children[..movable_len]
        .iter()
        .filter_map(|n| n.as_element().map(std::ops::Deref::deref))
        .collect();

    let (cascade, fallbacks) = build_pkg_cascade(pkg);
    let collect_page_nodes = layout_opt.is_some();
    let mut node_to_body_idx = if collect_page_nodes {
        HashMap::with_capacity(movable_blocks.len() * 2)
    } else {
        HashMap::new()
    };
    let mut block_outline_levels = Vec::with_capacity(movable_blocks.len());
    let mut heading_counts = [0usize; 3];
    let mut explicit_sect_breaks = 0usize;
    let mut section_starts = Vec::new();
    if !movable_blocks.is_empty() {
        section_starts.push(0);
    }
    let mut has_toc_xml = false;
    let mut has_index_xml = false;
    let mut rendered_breaks = if collect_page_nodes {
        Vec::new()
    } else {
        Vec::with_capacity(movable_blocks.len())
    };
    let mut total_rendered_breaks = 0usize;

    for (idx, &block) in movable_blocks.iter().enumerate() {
        if collect_page_nodes {
            map_block_descendants(block, idx, &mut node_to_body_idx);
        } else {
            let (breaks_here, starts_before_text) = count_rendered_page_breaks(block);
            total_rendered_breaks += breaks_here;
            rendered_breaks.push((breaks_here, starts_before_text));
        }
        let level = if block.kind == NodeKind::Paragraph {
            resolve_paragraph_outline_level(block, &cascade, &fallbacks)
        } else {
            None
        };
        if let Some(lvl) = level
            && (1..=3).contains(&lvl)
        {
            heading_counts[usize::from(lvl - 1)] += 1;
        }
        block_outline_levels.push(level);
        if element_has_ppr_sect_pr(block) {
            explicit_sect_breaks += 1;
            if idx + 1 < movable_blocks.len() {
                section_starts.push(idx + 1);
            }
        }
        scan_block_toc_and_index(block, &mut has_toc_xml, &mut has_index_xml);
    }

    let xml_section_count =
        explicit_sect_breaks + usize::from(has_trailing_sect_pr || !movable_blocks.is_empty());

    if let Some(layout) = layout_opt {
        let main_id = pkg.main_part_id();
        let mut seen = vec![false; movable_blocks.len()];
        let mut block_first_page = vec![None; movable_blocks.len()];
        let mut page_infos = Vec::with_capacity(layout.pages.len());
        let mut page_indices_buf = Vec::new();

        for page in layout.pages.iter() {
            page_indices_buf.clear();
            for col in page.columns.iter() {
                collect_page_body_indices(
                    &col.blocks,
                    main_id,
                    &node_to_body_idx,
                    &mut page_indices_buf,
                );
            }

            let mut first_new: Option<usize> = None;
            let mut heading_title: Option<String> = None;
            let mut heading_level: Option<u8> = None;

            for &idx in &page_indices_buf {
                if !seen[idx] {
                    seen[idx] = true;
                    block_first_page[idx] = Some(page.page_index);
                    if first_new.is_none() {
                        first_new = Some(idx);
                    }
                    if heading_level.is_none()
                        && let Some(lvl) = block_outline_levels[idx]
                    {
                        let title = first_paragraph_text_in_block(movable_blocks[idx])
                            .unwrap_or_else(|| format!("Section {}", idx + 1));
                        heading_title = Some(title);
                        heading_level = Some(lvl);
                    }
                }
            }

            page_infos.push(PageBlockInfo {
                page_index: page.page_index,
                display_page_number: page.display_page_number,
                first_new_block_idx: first_new,
                is_continuation_only: first_new.is_none(),
                heading_title,
                heading_level,
            });
        }

        return BodyBlockIndex {
            movable_blocks,
            block_outline_levels,
            block_first_page,
            page_infos,
            heading_counts,
            xml_section_count,
            section_starts,
            has_toc_xml,
            has_index_xml,
            estimated_page_count: layout.pages.len(),
            block_est_pages: Vec::new(),
        };
    }

    let (estimated_page_count, block_est_pages) = estimate_page_count_and_block_pages(
        pkg,
        movable_blocks.len(),
        &rendered_breaks,
        total_rendered_breaks,
    );

    BodyBlockIndex {
        movable_blocks,
        block_outline_levels,
        block_first_page: Vec::new(),
        page_infos: Vec::new(),
        heading_counts,
        xml_section_count,
        section_starts,
        has_toc_xml,
        has_index_xml,
        estimated_page_count,
        block_est_pages,
    }
}

pub(super) fn page_for_block(idx_data: &BodyBlockIndex<'_>, block_idx: usize) -> usize {
    if !idx_data.block_first_page.is_empty() {
        if let Some(p) = idx_data.block_first_page.get(block_idx).copied().flatten() {
            return p;
        }
        for idx in (0..block_idx).rev() {
            if let Some(p) = idx_data.block_first_page[idx] {
                return p;
            }
        }
        return 0;
    }
    idx_data
        .block_est_pages
        .get(block_idx)
        .copied()
        .unwrap_or(0)
}

pub(super) fn thin_splits_to_max(
    candidates: Vec<SuggestedSplit>,
    max_splits: usize,
) -> Vec<SuggestedSplit> {
    if max_splits == 0 {
        return Vec::new();
    }
    if candidates.len() <= max_splits {
        return candidates;
    }
    if max_splits == 1 {
        return vec![candidates[0].clone()];
    }
    let n = candidates.len();
    let mut selected = Vec::with_capacity(max_splits);
    let mut last_idx = usize::MAX;
    for slot in 0..max_splits {
        let idx = ((slot * n) / max_splits).min(n - 1);
        if idx != last_idx {
            selected.push(candidates[idx].clone());
            last_idx = idx;
        }
    }
    selected
}

pub(super) fn compute_splits_from_index(
    idx_data: &BodyBlockIndex<'_>,
    strategy: SplitStrategy,
) -> Vec<SuggestedSplit> {
    if idx_data.movable_blocks.is_empty() {
        return Vec::new();
    }

    let candidates: Vec<SuggestedSplit> = match strategy {
        SplitStrategy::Custom => return Vec::new(),
        SplitStrategy::Heading1 | SplitStrategy::Heading2 | SplitStrategy::Heading3 => {
            let max_level = match strategy {
                SplitStrategy::Heading1 => 1,
                SplitStrategy::Heading2 => 2,
                SplitStrategy::Heading3 => 3,
                _ => unreachable!(),
            };
            let mut out = Vec::new();
            for (block_idx, lvl_opt) in idx_data.block_outline_levels.iter().enumerate() {
                let Some(lvl) = *lvl_opt else {
                    continue;
                };
                if lvl <= max_level {
                    let split_num = out.len() + 1;
                    out.push(SuggestedSplit {
                        start_block_idx: block_idx,
                        page_index: page_for_block(idx_data, block_idx),
                        heading_title: extract_split_title(
                            &idx_data.movable_blocks,
                            block_idx,
                            split_num,
                        ),
                        heading_level: Some(lvl),
                    });
                }
            }
            out
        }
        SplitStrategy::Sections => idx_data
            .section_starts
            .iter()
            .enumerate()
            .map(|(i, &start_idx)| SuggestedSplit {
                start_block_idx: start_idx,
                page_index: page_for_block(idx_data, start_idx),
                heading_title: extract_split_title(&idx_data.movable_blocks, start_idx, i + 1),
                heading_level: idx_data.block_outline_levels[start_idx],
            })
            .collect(),
        SplitStrategy::PageInterval(interval) => {
            if interval == 0 {
                return Vec::new();
            }
            if !idx_data.page_infos.is_empty() {
                let mut out = Vec::new();
                let mut next_target_page = 0usize;
                let mut last_start_block: Option<usize> = None;
                let mut p = 0usize;
                while p < idx_data.page_infos.len() {
                    if p < next_target_page {
                        p += 1;
                        continue;
                    }
                    if let Some(start_idx) = idx_data.page_infos[p].first_new_block_idx
                        && last_start_block.is_none_or(|prev| start_idx > prev)
                    {
                        let split_num = out.len() + 1;
                        out.push(SuggestedSplit {
                            start_block_idx: start_idx,
                            page_index: idx_data.page_infos[p].page_index,
                            heading_title: extract_split_title(
                                &idx_data.movable_blocks,
                                start_idx,
                                split_num,
                            ),
                            heading_level: idx_data.block_outline_levels[start_idx],
                        });
                        last_start_block = Some(start_idx);
                        next_target_page = p.saturating_add(interval);
                    }
                    p += 1;
                }
                out
            } else {
                let mut out = Vec::new();
                let mut next_target_page = 0usize;
                for (block_idx, &est_page) in idx_data.block_est_pages.iter().enumerate() {
                    if est_page >= next_target_page {
                        let split_num = out.len() + 1;
                        out.push(SuggestedSplit {
                            start_block_idx: block_idx,
                            page_index: est_page,
                            heading_title: extract_split_title(
                                &idx_data.movable_blocks,
                                block_idx,
                                split_num,
                            ),
                            heading_level: idx_data.block_outline_levels[block_idx],
                        });
                        next_target_page = est_page.saturating_add(interval);
                    }
                }
                out
            }
        }
    };

    thin_splits_to_max(candidates, MAX_MASTER_SUBDOCS)
}

/// Builds a linear per-page mapping of first-starting top-level `w:body` blocks and headings.
#[must_use]
pub fn build_page_block_index(pkg: &OoxmlPackage, layout: &DocumentLayout) -> Vec<PageBlockInfo> {
    index_body_and_optional_pages(pkg, Some(layout)).page_infos
}
