use super::{
    CommandError, DEFAULT_PAGE_INTERVAL, DocumentLayout, HashSet, MAX_MASTER_SUBDOCS,
    MIN_OFFER_PAGES, MIN_OFFER_PAGES_WITH_NAV, MasterConversionAssessment, MasterFolderLayout,
    OoxmlPackage, Path, PlannedConversionPaths, PlannedSubdocPath, SplitStrategy, SuggestedSplit,
    compute_splits_from_index, encode_subdoc_target_uri, index_body_and_optional_pages,
    is_reserved_dos_stem, package_has_subdocs, sanitize_subdoc_filename_stem,
};

/// Computes split boundaries for `strategy`, using `layout` when available or O(blocks) XML
/// metadata estimation when `layout` is `None`.
#[must_use]
pub fn compute_splits_for_strategy_opt(
    pkg: &OoxmlPackage,
    layout: Option<&DocumentLayout>,
    strategy: SplitStrategy,
) -> Vec<SuggestedSplit> {
    let idx_data = index_body_and_optional_pages(pkg, layout);
    compute_splits_from_index(&idx_data, strategy)
}

/// Computes split boundaries for `strategy`, capped to [`MAX_MASTER_SUBDOCS`] evenly when needed.
#[must_use]
pub fn compute_splits_for_strategy(
    pkg: &OoxmlPackage,
    layout: &DocumentLayout,
    strategy: SplitStrategy,
) -> Vec<SuggestedSplit> {
    compute_splits_for_strategy_opt(pkg, Some(layout), strategy)
}

/// Evaluates whether a monolithic document should be offered conversion to a Master Document,
/// using `layout` when available or O(blocks) XML/package metadata estimation when `layout` is `None`.
#[must_use]
pub fn assess_document_for_master_conversion_opt(
    pkg: &OoxmlPackage,
    layout: Option<&DocumentLayout>,
) -> MasterConversionAssessment {
    let idx_data = index_body_and_optional_pages(pkg, layout);
    let page_count = idx_data.estimated_page_count;
    let heading_counts = idx_data.heading_counts;
    let section_count = layout.map_or(idx_data.xml_section_count, |l| {
        l.section_count.max(idx_data.xml_section_count)
    });
    let has_toc = layout.is_some_and(|l| !l.toc_entries.is_empty()) || idx_data.has_toc_xml;
    let has_index = layout.is_some_and(|l| !l.index_entries.is_empty()) || idx_data.has_index_xml;

    if package_has_subdocs(pkg) {
        return MasterConversionAssessment {
            should_offer: false,
            page_count,
            heading_counts,
            section_count,
            has_toc,
            has_index,
            recommended_strategy: SplitStrategy::Heading1,
            suggested_splits: Vec::new(),
            keep_preamble_default: false,
        };
    }

    let [h1, h2, h3] = heading_counts;
    let section_split_count = idx_data.section_starts.len();
    let recommended_strategy = if (2..=MAX_MASTER_SUBDOCS).contains(&h1) {
        SplitStrategy::Heading1
    } else if (2..=MAX_MASTER_SUBDOCS).contains(&h2) {
        SplitStrategy::Heading2
    } else if (2..=MAX_MASTER_SUBDOCS).contains(&section_split_count) {
        SplitStrategy::Sections
    } else if h1 > MAX_MASTER_SUBDOCS {
        SplitStrategy::Heading1
    } else if h2 > MAX_MASTER_SUBDOCS {
        SplitStrategy::Heading2
    } else if h3 >= 2 {
        SplitStrategy::Heading3
    } else {
        SplitStrategy::PageInterval(DEFAULT_PAGE_INTERVAL)
    };

    let suggested_splits = compute_splits_from_index(&idx_data, recommended_strategy);
    let should_offer = (page_count >= MIN_OFFER_PAGES && suggested_splits.len() >= 2)
        || (page_count >= MIN_OFFER_PAGES_WITH_NAV
            && suggested_splits.len() >= 3
            && (has_toc || has_index));
    let keep_preamble_default = suggested_splits
        .first()
        .is_some_and(|first| first.start_block_idx > 0);

    MasterConversionAssessment {
        should_offer,
        page_count,
        heading_counts,
        section_count,
        has_toc,
        has_index,
        recommended_strategy,
        suggested_splits,
        keep_preamble_default,
    }
}

/// Evaluates whether a monolithic document should be offered conversion to a Master Document.
#[must_use]
pub fn assess_document_for_master_conversion(
    pkg: &OoxmlPackage,
    layout: &DocumentLayout,
) -> MasterConversionAssessment {
    assess_document_for_master_conversion_opt(pkg, Some(layout))
}

pub(super) fn reject_path_component_hazards(raw: &str, label: &str) -> Result<(), CommandError> {
    if raw.contains('\0')
        || raw.contains('/')
        || raw.contains('\\')
        || raw.contains(':')
        || raw.contains("..")
    {
        return Err(CommandError::BadRequest(format!(
            "{label} contains forbidden path characters: `{raw}`"
        )));
    }
    Ok(())
}

pub(super) fn check_not_dos_reserved(stem: &str, label: &str) -> Result<(), CommandError> {
    let leading_stem = stem.split('.').next().unwrap_or("");
    if is_reserved_dos_stem(stem) || is_reserved_dos_stem(leading_stem) {
        return Err(CommandError::BadRequest(format!(
            "{label} uses a reserved DOS device name: `{stem}`"
        )));
    }
    Ok(())
}

pub(super) fn strip_invalid_filename_chars(raw: &str) -> String {
    raw.chars()
        .filter(|&c| {
            !c.is_control() && !matches!(c, '<' | '>' | '"' | '|' | '?' | '*' | '/' | '\\' | ':')
        })
        .collect()
}

pub(super) fn sanitize_subfolder_name(
    raw: &str,
    layout_mode: MasterFolderLayout,
) -> Result<String, CommandError> {
    if layout_mode == MasterFolderLayout::SameFolder {
        return Ok(String::new());
    }
    let fallback = match layout_mode {
        MasterFolderLayout::SameFolder => "",
        MasterFolderLayout::AllInSubfolder => "master_document",
        MasterFolderLayout::SubdocsInSubfolder => "subdocuments",
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(fallback.to_owned());
    }
    reject_path_component_hazards(trimmed, "subfolderName")?;
    if trimmed == "." {
        return Ok(fallback.to_owned());
    }
    check_not_dos_reserved(trimmed.trim_end_matches(['.', ' ']), "subfolderName")?;
    let cleaned = strip_invalid_filename_chars(trimmed)
        .trim_matches(['.', ' '])
        .to_owned();
    if cleaned.is_empty() {
        return Ok(fallback.to_owned());
    }
    check_not_dos_reserved(&cleaned, "subfolderName")?;
    Ok(cleaned)
}

pub(super) fn sanitize_docx_filename_stem(raw: &str, label: &str) -> Result<String, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CommandError::BadRequest(format!(
            "{label} must not be empty"
        )));
    }
    reject_path_component_hazards(trimmed, label)?;
    let stripped = strip_invalid_filename_chars(trimmed);
    if stripped != trimmed {
        return Err(CommandError::BadRequest(format!(
            "{label} contains invalid filename characters: `{trimmed}`"
        )));
    }
    let stem = if trimmed.len() >= 5 && trimmed[trimmed.len() - 5..].eq_ignore_ascii_case(".docx") {
        &trimmed[..trimmed.len() - 5]
    } else {
        trimmed
    };
    let stem = stem.trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        return Err(CommandError::BadRequest(format!(
            "{label} must have a non-empty filename stem"
        )));
    }
    check_not_dos_reserved(stem, label)?;
    Ok(stem.to_owned())
}

pub(super) fn sanitize_prefix(raw: &str) -> Result<String, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    reject_path_component_hazards(trimmed, "prefix")?;
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in trimmed.chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_sep = false;
        } else if (ch == '_' || ch == '-' || ch == ' ') && !prev_sep {
            out.push(if ch == ' ' { '_' } else { ch });
            prev_sep = true;
        }
        if out.chars().count() >= 24 {
            break;
        }
    }
    let out = out.trim_start_matches(['_', '-']).to_owned();
    if !out.is_empty() {
        check_not_dos_reserved(out.trim_matches(['_', '-']), "prefix")?;
    }
    Ok(out)
}

pub(super) fn allocate_unique_docx_name(
    base_stem: &str,
    used_lower: &mut HashSet<String>,
) -> String {
    let first = format!("{base_stem}.docx");
    if used_lower.insert(first.to_ascii_lowercase()) {
        return first;
    }
    for n in 2..=100_000 {
        let cand = format!("{base_stem}_{n}.docx");
        if used_lower.insert(cand.to_ascii_lowercase()) {
            return cand;
        }
    }
    format!("{base_stem}_{}.docx", used_lower.len() + 1)
}

/// Plans sanitized output paths and encoded `<w:subDoc>` URIs for master-document conversion.
pub fn derive_master_conversion_paths(
    target_dir: &Path,
    layout_mode: MasterFolderLayout,
    subfolder_name: &str,
    prefix: &str,
    master_filename: &str,
    segment_headings: &[String],
) -> Result<PlannedConversionPaths, CommandError> {
    derive_master_conversion_paths_with_overrides(
        target_dir,
        layout_mode,
        subfolder_name,
        prefix,
        master_filename,
        segment_headings,
        None,
    )
}

/// Companion to [`derive_master_conversion_paths`] accepting explicit `subdoc_filenames` overrides.
pub fn derive_master_conversion_paths_with_overrides(
    target_dir: &Path,
    layout_mode: MasterFolderLayout,
    subfolder_name: &str,
    prefix: &str,
    master_filename: &str,
    segment_headings: &[String],
    subdoc_filenames: Option<&[String]>,
) -> Result<PlannedConversionPaths, CommandError> {
    if target_dir.as_os_str().is_empty() {
        return Err(CommandError::BadRequest(
            "targetDir must not be empty".to_owned(),
        ));
    }
    if segment_headings.is_empty() {
        return Err(CommandError::BadRequest(
            "at least one subdocument segment is required".to_owned(),
        ));
    }
    if segment_headings.len() > MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "subdocument count {} exceeds maximum of {MAX_MASTER_SUBDOCS}",
            segment_headings.len()
        )));
    }
    if let Some(overrides) = subdoc_filenames
        && overrides.len() != segment_headings.len()
    {
        return Err(CommandError::BadRequest(format!(
            "subdocFilenames length ({}) must match split count ({})",
            overrides.len(),
            segment_headings.len()
        )));
    }

    let clean_subfolder = sanitize_subfolder_name(subfolder_name, layout_mode)?;
    let master_stem = sanitize_docx_filename_stem(master_filename, "masterFilename")?;
    let master_file = format!("{master_stem}.docx");
    let clean_prefix = sanitize_prefix(prefix)?;

    let (master_dir, subdoc_dir) = match layout_mode {
        MasterFolderLayout::SameFolder => (target_dir.to_path_buf(), target_dir.to_path_buf()),
        MasterFolderLayout::AllInSubfolder => {
            let sub = target_dir.join(&clean_subfolder);
            (sub.clone(), sub)
        }
        MasterFolderLayout::SubdocsInSubfolder => {
            (target_dir.to_path_buf(), target_dir.join(&clean_subfolder))
        }
    };
    let master_path = master_dir.join(&master_file);

    let mut used_lower = HashSet::with_capacity(segment_headings.len() + 1);
    if master_dir == subdoc_dir {
        used_lower.insert(master_file.to_ascii_lowercase());
    }

    let width = if segment_headings.len() > 99 { 3 } else { 2 };
    let mut subdocs = Vec::with_capacity(segment_headings.len());
    for (idx, heading) in segment_headings.iter().enumerate() {
        let base_stem = if let Some(overrides) = subdoc_filenames {
            sanitize_docx_filename_stem(&overrides[idx], "subdocFilenames[]")?
        } else {
            let headline_stem = sanitize_subdoc_filename_stem(heading);
            let combined = format!("{clean_prefix}{:0width$}_{headline_stem}", idx + 1);
            check_not_dos_reserved(&combined, "subdocument filename")?;
            combined
        };
        let file_name = allocate_unique_docx_name(&base_stem, &mut used_lower);
        let full_path = subdoc_dir.join(&file_name);
        let raw_rel = match layout_mode {
            MasterFolderLayout::SameFolder | MasterFolderLayout::AllInSubfolder => {
                file_name.clone()
            }
            MasterFolderLayout::SubdocsInSubfolder => format!("{clean_subfolder}/{file_name}"),
        };
        let relative_uri = encode_subdoc_target_uri(&raw_rel);
        subdocs.push(PlannedSubdocPath {
            file_name,
            full_path,
            relative_uri,
        });
    }

    Ok(PlannedConversionPaths {
        master_path,
        subdoc_dir,
        master_dir,
        subdocs,
    })
}
