//! Pure-Rust PDF structural, layout, script, and scan-detection trait classification.

use std::collections::BTreeSet;
use std::sync::Arc;

use hayro_syntax::Pdf;
use hayro_syntax::object::Dict;
use icu_properties::CodePointMapData;
use icu_properties::props::Script;
use rocx_fidelity_core::visual::{PositionedLine, RenderedBaseline};
use serde::{Deserialize, Serialize};

const MAX_SCANNED_PAGES_FOR_IMAGES: usize = 64;
const MAX_XOBJECTS_PER_PAGE: usize = 64;
const MIN_SCANNED_TEXT_CHARS: usize = 5;
const LARGE_PAGE_THRESHOLD: usize = 20;
const PAGE_SIZE_VARIANCE_PT: f32 = 2.0;
const COLUMN_Y_BAND_PT: f64 = 3.0;
const COLUMN_GAP_PT: f64 = 36.0;

/// Extracted structural and content traits used for stratified failure clustering.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PdfTraits {
    pub page_count: usize,
    pub tagged: bool,
    pub encrypted: bool,
    pub scanned_or_image_only: bool,
    pub has_images: bool,
    pub multi_page: bool,
    pub landscape: bool,
    pub mixed_page_sizes: bool,
    pub multi_column_or_tabular: bool,
    pub scripts: Vec<String>,
    pub has_rtl: bool,
    pub tags: Vec<String>,
}

/// Classifies traits from raw PDF bytes and an already-prepared [`RenderedBaseline`].
#[must_use]
pub fn classify_pdf_traits(
    pdf_bytes: &[u8],
    baseline: &RenderedBaseline,
    country_code: Option<&str>,
) -> PdfTraits {
    let mut traits = PdfTraits {
        page_count: baseline.pages.len(),
        multi_page: baseline.pages.len() > 1,
        ..PdfTraits::default()
    };

    if let Ok(pdf) = Pdf::new(Arc::new(pdf_bytes.to_vec())) {
        inspect_pdf_structure(&pdf, &mut traits);
    }

    let non_ws_chars: usize = baseline
        .texts
        .iter()
        .flat_map(|t| t.chars())
        .filter(|c| !c.is_whitespace())
        .count();
    traits.scanned_or_image_only = non_ws_chars < MIN_SCANNED_TEXT_CHARS;
    traits.multi_column_or_tabular = detect_multi_column_or_tabular(&baseline.lines);

    let (scripts, has_rtl) = classify_scripts(&baseline.texts);
    traits.scripts = scripts;
    traits.has_rtl = has_rtl;
    traits.tags = build_trait_tags(&traits, country_code);
    traits
}

/// Returns trait tags for a PDF that failed to parse or was skipped as encrypted.
#[must_use]
pub fn fallback_traits(encrypted: bool, country_code: Option<&str>) -> PdfTraits {
    let mut traits = PdfTraits {
        encrypted,
        ..PdfTraits::default()
    };
    traits.tags = build_trait_tags(&traits, country_code);
    traits
}

fn inspect_pdf_structure(pdf: &Pdf, traits: &mut PdfTraits) {
    if let Some(catalog) = pdf.xref().get::<Dict<'_>>(pdf.xref().root_id()) {
        traits.tagged = catalog.get::<Dict<'_>>(b"StructTreeRoot").is_some();
    }

    let mut first_size: Option<(f32, f32)> = None;
    for page in pdf.pages().iter().take(MAX_SCANNED_PAGES_FOR_IMAGES) {
        let (w, h) = page.render_dimensions();
        if w > h + PAGE_SIZE_VARIANCE_PT {
            traits.landscape = true;
        }
        match first_size {
            None => first_size = Some((w, h)),
            Some((fw, fh))
                if (w - fw).abs() > PAGE_SIZE_VARIANCE_PT
                    || (h - fh).abs() > PAGE_SIZE_VARIANCE_PT =>
            {
                traits.mixed_page_sizes = true;
            }
            Some(_) => {}
        }
        if !traits.has_images && page_has_image_xobject(page) {
            traits.has_images = true;
        }
    }
}

fn page_has_image_xobject(page: &hayro_syntax::page::Page<'_>) -> bool {
    let xobjects = &page.resources().x_objects;
    for (name, _) in xobjects.entries().take(MAX_XOBJECTS_PER_PAGE) {
        if let Some(stream) = xobjects.get::<hayro_syntax::object::Stream<'_>>(name.as_ref())
            && let Some(subtype) = stream
                .dict()
                .get::<hayro_syntax::object::Name<'_>>(b"Subtype")
            && subtype.as_ref() == b"Image"
        {
            return true;
        }
    }
    false
}

fn detect_multi_column_or_tabular(lines: &[PositionedLine]) -> bool {
    let mut left_anchors: Vec<i32> = Vec::new();
    let mut parallel_band_hits = 0usize;

    for (idx, line) in lines.iter().take(400).enumerate() {
        let anchor = (line.min_x_pt / 24.0).round() as i32;
        if !left_anchors.contains(&anchor) {
            left_anchors.push(anchor);
        }
        for other in lines.iter().skip(idx + 1).take(16) {
            if other.page_index != line.page_index {
                continue;
            }
            if (other.y_pt - line.y_pt).abs() <= COLUMN_Y_BAND_PT {
                let gap = (other.min_x_pt - line.max_x_pt).max(line.min_x_pt - other.max_x_pt);
                if gap >= COLUMN_GAP_PT {
                    parallel_band_hits += 1;
                    if parallel_band_hits >= 3 {
                        return true;
                    }
                }
            }
        }
    }
    left_anchors.len() >= 4
}

fn classify_scripts(texts: &[String]) -> (Vec<String>, bool) {
    let script_map = CodePointMapData::<Script>::new();
    let mut scripts: BTreeSet<&'static str> = BTreeSet::new();
    let mut has_rtl = false;

    for text in texts {
        for ch in text.chars() {
            if !ch.is_alphabetic() {
                continue;
            }
            match script_map.get(ch) {
                Script::Latin => {
                    scripts.insert("script_latin");
                }
                Script::Cyrillic => {
                    scripts.insert("script_cyrillic");
                }
                Script::Arabic => {
                    scripts.insert("script_arabic");
                    has_rtl = true;
                }
                Script::Hebrew => {
                    scripts.insert("script_hebrew");
                    has_rtl = true;
                }
                Script::Syriac | Script::Thaana => {
                    scripts.insert("script_other_non_latin");
                    has_rtl = true;
                }
                Script::Bengali => {
                    scripts.insert("script_bengali");
                }
                Script::Devanagari => {
                    scripts.insert("script_devanagari");
                }
                Script::Greek => {
                    scripts.insert("script_greek");
                }
                Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul => {
                    scripts.insert("script_cjk");
                }
                Script::Common | Script::Inherited | Script::Unknown => {}
                _ => {
                    scripts.insert("script_other_non_latin");
                }
            }
        }
    }

    (scripts.into_iter().map(str::to_owned).collect(), has_rtl)
}

fn build_trait_tags(traits: &PdfTraits, country_code: Option<&str>) -> Vec<String> {
    let mut tags: BTreeSet<String> = BTreeSet::new();
    if traits.encrypted {
        tags.insert("encrypted".to_owned());
    } else if traits.tagged {
        tags.insert("tagged".to_owned());
    } else if traits.page_count > 0 {
        tags.insert("untagged".to_owned());
    }
    if traits.scanned_or_image_only && traits.page_count > 0 {
        tags.insert("scanned_or_image_only".to_owned());
    }
    if traits.has_images {
        tags.insert("has_images".to_owned());
    }
    if traits.multi_page {
        tags.insert("multi_page".to_owned());
    }
    if traits.page_count >= LARGE_PAGE_THRESHOLD {
        tags.insert("large_page_count".to_owned());
    }
    if traits.landscape {
        tags.insert("landscape".to_owned());
    }
    if traits.mixed_page_sizes {
        tags.insert("mixed_page_sizes".to_owned());
    }
    if traits.multi_column_or_tabular {
        tags.insert("multi_column_or_tabular".to_owned());
    }
    if traits.has_rtl {
        tags.insert("rtl".to_owned());
    }
    for script in &traits.scripts {
        tags.insert(script.clone());
    }
    if let Some(cc) = country_code
        && !cc.trim().is_empty()
    {
        tags.insert(format!("country:{}", cc.trim().to_ascii_uppercase()));
    }
    tags.into_iter().collect()
}

#[cfg(test)]
mod tests;
