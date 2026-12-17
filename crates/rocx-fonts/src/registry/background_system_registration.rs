use super::{
    Arc, BTreeSet, Duration, FaceRegistration, FontError, FontRef, FontRegistry, FontStyle,
    FontVariationCoord, FontWeight, MetadataProvider, NamedFontInstance, OPENTYPE_FEATURE_CATALOG,
    OpenTypeFeatureInfo, Ordering, SkrifaStyle, StringId, TableProvider, VariableAxisInfo,
};

pub(super) fn opentype_feature_name(tag: &[u8; 4]) -> Option<&'static str> {
    OPENTYPE_FEATURE_CATALOG
        .iter()
        .find(|(known, _)| known == tag)
        .map(|(_, label)| *label)
}

pub(super) fn run_background_system_registration(
    weak: std::sync::Weak<FontRegistry>,
    priority_families: Vec<String>,
) {
    let mut seen_priority = BTreeSet::new();
    for raw in priority_families {
        let norm = normalize_family(&raw);
        if norm.is_empty() || !seen_priority.insert(norm) {
            continue;
        }
        let Some(reg) = weak.upgrade() else {
            return;
        };
        let _ = reg.prewarm_family_variants(raw.trim());
        drop(reg);
        std::thread::yield_now();
    }

    let remaining: Vec<String> = {
        let Some(reg) = weak.upgrade() else {
            return;
        };
        let Some(discovery) = reg.system_discovery.as_ref() else {
            return;
        };
        let Ok(mut disc) = discovery.lock() else {
            return;
        };
        disc.collection
            .family_names()
            .map(str::to_owned)
            .filter(|name| !seen_priority.contains(&normalize_family(name)))
            .collect()
    };

    for (idx, family) in remaining.into_iter().enumerate() {
        let Some(reg) = weak.upgrade() else {
            return;
        };
        if reg.system_faces_at_capacity() {
            break;
        }
        let _ = reg.prewarm_family_variants(&family);
        drop(reg);
        std::thread::yield_now();
        if idx % 4 == 3 {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    if let Some(reg) = weak.upgrade() {
        reg.bg_registration_complete.store(true, Ordering::Release);
    }
}

pub(super) fn normalize_family(family: &str) -> String {
    family.trim().to_ascii_lowercase()
}

pub(super) fn generic_bundled_alias(family: &str) -> Option<&'static str> {
    if family.eq_ignore_ascii_case("sans-serif") || family.eq_ignore_ascii_case("helvetica") {
        Some("Liberation Sans")
    } else if family.eq_ignore_ascii_case("serif") || family.eq_ignore_ascii_case("times") {
        Some("Liberation Serif")
    } else if family.eq_ignore_ascii_case("monospace") || family.eq_ignore_ascii_case("courier") {
        Some("Liberation Mono")
    } else {
        None
    }
}

pub(super) fn extract_sfnt_metadata(
    font_ref: &FontRef<'_>,
    family_override: Option<&str>,
) -> Result<(Arc<str>, FontWeight, FontStyle), FontError> {
    let attrs = font_ref.attributes();
    let weight_num = attrs.weight.value().clamp(1.0, 1000.0).round() as u16;
    let style = match attrs.style {
        SkrifaStyle::Normal => FontStyle::Normal,
        SkrifaStyle::Italic => FontStyle::Italic,
        SkrifaStyle::Oblique(_) => FontStyle::Oblique,
    };

    let family_name = match family_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => name.to_owned(),
        None => read_sfnt_family_name(font_ref).ok_or_else(|| {
            FontError::InvalidFontData("font lacks a non-empty family name table entry".to_owned())
        })?,
    };

    Ok((Arc::from(family_name), FontWeight(weight_num), style))
}

pub(super) fn read_localized_english_name(font_ref: &FontRef<'_>, id: StringId) -> Option<String> {
    let mut fallback: Option<String> = None;
    for entry in font_ref.localized_strings(id) {
        let value = entry.chars().collect::<String>();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if entry.language().is_some_and(|lang| lang.starts_with("en")) {
            return Some(trimmed.to_owned());
        }
        if fallback.is_none() {
            fallback = Some(trimmed.to_owned());
        }
    }
    fallback
}

pub(super) fn read_sfnt_family_name(font_ref: &FontRef<'_>) -> Option<String> {
    for id in [StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME] {
        if let Some(name) = read_localized_english_name(font_ref, id) {
            return Some(name);
        }
    }
    None
}

pub(super) fn collect_opentype_features(font_ref: &FontRef<'_>) -> Vec<OpenTypeFeatureInfo> {
    let mut present = BTreeSet::new();
    let lists = [
        font_ref.gsub().ok().and_then(|g| g.feature_list().ok()),
        font_ref.gpos().ok().and_then(|g| g.feature_list().ok()),
    ];
    for feature_list in lists.into_iter().flatten() {
        for rec in feature_list.feature_records() {
            let tag = rec.feature_tag().into_bytes();
            if opentype_feature_name(&tag).is_some() {
                present.insert(tag);
            }
        }
    }
    OPENTYPE_FEATURE_CATALOG
        .iter()
        .filter(|(tag, _)| present.contains(tag))
        .map(|&(tag, name)| OpenTypeFeatureInfo { tag, name })
        .collect()
}

pub(super) fn collect_variation_axes(font_ref: &FontRef<'_>) -> Vec<VariableAxisInfo> {
    font_ref
        .axes()
        .iter()
        .filter_map(|axis| {
            let min_value = axis.min_value();
            let default_value = axis.default_value();
            let max_value = axis.max_value();
            if !min_value.is_finite() || !default_value.is_finite() || !max_value.is_finite() {
                return None;
            }
            let tag = axis.tag().into_bytes();
            let name = read_localized_english_name(font_ref, axis.name_id()).unwrap_or_else(|| {
                std::str::from_utf8(&tag)
                    .map(str::to_owned)
                    .unwrap_or_else(|_| String::from_utf8_lossy(&tag).into_owned())
            });
            Some(VariableAxisInfo {
                tag,
                name,
                min_value,
                default_value,
                max_value,
            })
        })
        .collect()
}

pub(super) fn collect_named_instances(
    font_ref: &FontRef<'_>,
    axes: &[VariableAxisInfo],
) -> Vec<NamedFontInstance> {
    if axes.is_empty() {
        return Vec::new();
    }
    font_ref
        .named_instances()
        .iter()
        .enumerate()
        .map(|(idx, inst)| {
            let name = read_localized_english_name(font_ref, inst.subfamily_name_id())
                .unwrap_or_else(|| format!("Instance {}", idx + 1));
            let coords = axes
                .iter()
                .zip(inst.user_coords())
                .filter_map(|(axis, val)| FontVariationCoord::new(axis.tag, val).ok())
                .collect();
            NamedFontInstance { name, coords }
        })
        .collect()
}

pub(super) fn select_best_face<'a>(
    candidates: &[&'a FaceRegistration],
    target_weight: FontWeight,
    target_italic: bool,
) -> Option<(&'a FaceRegistration, bool, bool)> {
    if candidates.is_empty() {
        return None;
    }

    let posture_pool: Vec<&'a FaceRegistration> = if target_italic {
        let italics: Vec<&'a FaceRegistration> = candidates
            .iter()
            .copied()
            .filter(|c| matches!(c.style, FontStyle::Italic | FontStyle::Oblique))
            .collect();
        if italics.is_empty() {
            candidates.to_vec()
        } else {
            italics
        }
    } else {
        let normals: Vec<&'a FaceRegistration> = candidates
            .iter()
            .copied()
            .filter(|c| c.style == FontStyle::Normal)
            .collect();
        if normals.is_empty() {
            candidates.to_vec()
        } else {
            normals
        }
    };

    let chosen = pick_closest_weight(&posture_pool, target_weight.0)?;
    let faux_italic = target_italic && chosen.style == FontStyle::Normal;
    let faux_bold =
        target_weight.0 >= 600 && chosen.weight.0.saturating_add(200) <= target_weight.0;
    Some((chosen, faux_bold, faux_italic))
}

pub(super) fn pick_closest_weight<'a>(
    pool: &[&'a FaceRegistration],
    target: u16,
) -> Option<&'a FaceRegistration> {
    if let Some(exact) = pool.iter().copied().find(|c| c.weight.0 == target) {
        return Some(exact);
    }

    if target < 400 {
        pool.iter()
            .copied()
            .filter(|c| c.weight.0 <= target)
            .max_by_key(|c| c.weight.0)
            .or_else(|| pool.iter().copied().min_by_key(|c| c.weight.0))
    } else if target <= 500 {
        pool.iter()
            .copied()
            .filter(|c| c.weight.0 >= target && c.weight.0 <= 500)
            .min_by_key(|c| c.weight.0)
            .or_else(|| {
                pool.iter()
                    .copied()
                    .filter(|c| c.weight.0 < target)
                    .max_by_key(|c| c.weight.0)
            })
            .or_else(|| pool.iter().copied().min_by_key(|c| c.weight.0))
    } else {
        pool.iter()
            .copied()
            .filter(|c| c.weight.0 >= target)
            .min_by_key(|c| c.weight.0)
            .or_else(|| pool.iter().copied().max_by_key(|c| c.weight.0))
    }
}
