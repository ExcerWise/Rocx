//! Embedded clean `Normal.dotx` Word template package.

use rocx_contracts::{PartId, ResourceLimits};

use crate::errors::WarningCollector;
use crate::namespaces::WML_NS;
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_STYLES, CONTENT_TYPE_TEMPLATE_MAIN, PackageKind,
};
use crate::package::OoxmlPackage;
use crate::package_edit::ensure_part;
use crate::tree::build_ooxml_part;
use crate::xml::read_xml_bounded;
use crate::xml_util::escape_xml_attr;

/// Canonical paper size preset metadata shared by `Normal.dotx` builders and Page Setup UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaperFormatSpec {
    pub id: &'static str,
    pub width_twips: u32,
    pub height_twips: u32,
    pub category: &'static str,
}

/// Standard paper formats covering ISO, American, and 14-locale country standards.
pub const PAPER_FORMATS: &[PaperFormatSpec] = &[
    PaperFormatSpec {
        id: "a4",
        width_twips: 11_906,
        height_twips: 16_838,
        category: "iso",
    },
    PaperFormatSpec {
        id: "letter",
        width_twips: 12_240,
        height_twips: 15_840,
        category: "american",
    },
    PaperFormatSpec {
        id: "legal",
        width_twips: 12_240,
        height_twips: 20_160,
        category: "american",
    },
    PaperFormatSpec {
        id: "tabloid",
        width_twips: 15_840,
        height_twips: 24_480,
        category: "american",
    },
    PaperFormatSpec {
        id: "executive",
        width_twips: 10_440,
        height_twips: 15_120,
        category: "american",
    },
    PaperFormatSpec {
        id: "statement",
        width_twips: 7_920,
        height_twips: 12_240,
        category: "american",
    },
    PaperFormatSpec {
        id: "govLetter",
        width_twips: 11_520,
        height_twips: 15_120,
        category: "american",
    },
    PaperFormatSpec {
        id: "oficio",
        width_twips: 12_240,
        height_twips: 19_276,
        category: "american",
    },
    PaperFormatSpec {
        id: "a3",
        width_twips: 16_838,
        height_twips: 23_811,
        category: "iso",
    },
    PaperFormatSpec {
        id: "a5",
        width_twips: 8_391,
        height_twips: 11_906,
        category: "iso",
    },
    PaperFormatSpec {
        id: "a6",
        width_twips: 5_953,
        height_twips: 8_391,
        category: "iso",
    },
    PaperFormatSpec {
        id: "b4",
        width_twips: 14_173,
        height_twips: 20_013,
        category: "iso",
    },
    PaperFormatSpec {
        id: "b5",
        width_twips: 9_979,
        height_twips: 14_173,
        category: "iso",
    },
    PaperFormatSpec {
        id: "c5",
        width_twips: 9_184,
        height_twips: 12_983,
        category: "iso",
    },
    PaperFormatSpec {
        id: "dl",
        width_twips: 6_236,
        height_twips: 12_472,
        category: "iso",
    },
    PaperFormatSpec {
        id: "jisB4",
        width_twips: 14_570,
        height_twips: 20_636,
        category: "regional",
    },
    PaperFormatSpec {
        id: "jisB5",
        width_twips: 10_318,
        height_twips: 14_570,
        category: "regional",
    },
    PaperFormatSpec {
        id: "hagaki",
        width_twips: 5_669,
        height_twips: 8_391,
        category: "regional",
    },
    PaperFormatSpec {
        id: "prc16k",
        width_twips: 10_432,
        height_twips: 14_740,
        category: "regional",
    },
    PaperFormatSpec {
        id: "prc32k",
        width_twips: 7_370,
        height_twips: 10_432,
        category: "regional",
    },
    PaperFormatSpec {
        id: "folio",
        width_twips: 12_189,
        height_twips: 18_709,
        category: "regional",
    },
    PaperFormatSpec {
        id: "quarto",
        width_twips: 12_189,
        height_twips: 15_591,
        category: "regional",
    },
];

/// Looks up a paper format entry in [`PAPER_FORMATS`] by canonical `id`.
#[must_use]
pub fn paper_format_by_id(id: &str) -> Option<&'static PaperFormatSpec> {
    PAPER_FORMATS.iter().find(|spec| spec.id == id)
}

/// Detects the matching paper format `id` in [`PAPER_FORMATS`] for portrait or landscape twips,
/// returning `"custom"` when no format matches within `40` twips.
#[must_use]
pub fn detect_paper_format_id(width_twips: i32, height_twips: i32) -> &'static str {
    let short = width_twips.min(height_twips);
    let long = width_twips.max(height_twips);
    for spec in PAPER_FORMATS {
        let sw = spec.width_twips as i32;
        let sh = spec.height_twips as i32;
        if (short - sw).abs() <= 40 && (long - sh).abs() <= 40 {
            return spec.id;
        }
    }
    "custom"
}

fn strip_posix_suffix(tag: &str) -> &str {
    let trimmed = tag.trim();
    let before_mod = trimmed.split_once('@').map_or(trimmed, |(p, _)| p);
    before_mod.split_once('.').map_or(before_mod, |(p, _)| p)
}

fn parse_normalized_lang_parts(lang_tag: &str) -> Option<(String, Option<String>)> {
    let base = strip_posix_suffix(lang_tag);
    if base.is_empty() {
        return None;
    }
    let mut parts = base.split(['-', '_']).filter(|s| !s.is_empty());
    let raw_primary = parts.next()?;
    if !(2..=3).contains(&raw_primary.len())
        || !raw_primary.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return None;
    }
    let primary = match raw_primary.to_ascii_lowercase().as_str() {
        "iw" => "he".to_owned(),
        "in" => "id".to_owned(),
        other => other.to_owned(),
    };
    let region = parts
        .find(|sub| {
            (sub.len() == 2 && sub.bytes().all(|b| b.is_ascii_alphabetic()))
                || (sub.len() == 3 && sub.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_ascii_uppercase);
    Some((primary, region))
}

/// Returns the default paper format ID (`"letter"` or `"a4"`) for `lang_tag`.
///
/// `en` and `en-US` default to `"letter"`; `en-GB` and all other locales default to `"a4"`.
#[must_use]
pub fn default_paper_format_id_for_lang(lang_tag: &str) -> &'static str {
    let Some((primary, region)) = parse_normalized_lang_parts(lang_tag) else {
        return "a4";
    };
    if primary == "en" && matches!(region.as_deref(), None | Some("US")) {
        "letter"
    } else {
        "a4"
    }
}

/// Returns the default portrait page size `(width_twips, height_twips)` for `lang_tag`.
///
/// `en` / `en-US` -> US Letter `(12240, 15840)`; `en-GB` and all other locales -> A4 `(11906, 16838)`.
#[must_use]
pub fn default_page_size_twips_for_lang(lang_tag: &str) -> (u32, u32) {
    let id = default_paper_format_id_for_lang(lang_tag);
    paper_format_by_id(id).map_or((11_906, 16_838), |spec| {
        (spec.width_twips, spec.height_twips)
    })
}

fn normalize_ooxml_lang_tag(lang_tag: &str) -> String {
    let Some((primary, region)) = parse_normalized_lang_parts(lang_tag) else {
        return "en-US".to_owned();
    };
    if let Some(reg) = region {
        return format!("{primary}-{reg}");
    }
    match primary.as_str() {
        "ar" => "ar-SA".to_owned(),
        "de" => "de-DE".to_owned(),
        "en" => "en-US".to_owned(),
        "es" => "es-ES".to_owned(),
        "fr" => "fr-FR".to_owned(),
        "he" => "he-IL".to_owned(),
        "hi" => "hi-IN".to_owned(),
        "id" => "id-ID".to_owned(),
        "ja" => "ja-JP".to_owned(),
        "ko" => "ko-KR".to_owned(),
        "pl" => "pl-PL".to_owned(),
        "pt" => "pt-BR".to_owned(),
        "ru" => "ru-RU".to_owned(),
        "tr" => "tr-TR".to_owned(),
        "zh" => "zh-CN".to_owned(),
        other => other.to_owned(),
    }
}

/// Builds a clean default `Normal.dotx` package (`PackageKind::Template`) for `en-US`.
#[must_use]
pub fn embedded_default_normal_dotx() -> OoxmlPackage {
    embedded_default_normal_dotx_for_lang("en-US")
}

/// Builds a clean default `Normal.dotx` package (`PackageKind::Template`) configured with
/// language-specific page size (`w:pgSz`), `w:lang`, and paragraph RTL defaults (`<w:bidi/>`).
#[must_use]
pub fn embedded_default_normal_dotx_for_lang(lang_tag: &str) -> OoxmlPackage {
    let mut pkg = OoxmlPackage::new_blank_template();
    let (page_w, page_h) = default_page_size_twips_for_lang(lang_tag);
    let norm_lang = normalize_ooxml_lang_tag(lang_tag);
    let primary = norm_lang
        .split_once('-')
        .map_or(norm_lang.as_str(), |(p, _)| p);
    let is_east_asia = matches!(primary, "ja" | "zh" | "ko");
    let is_rtl = matches!(primary, "ar" | "he");
    let escaped_lang = escape_xml_attr(&norm_lang).unwrap_or(std::borrow::Cow::Borrowed("en-US"));

    let mut lang_attrs = format!(r#"w:val="{escaped_lang}""#);
    if is_east_asia {
        lang_attrs.push_str(&format!(r#" w:eastAsia="{escaped_lang}""#));
    }
    if is_rtl {
        lang_attrs.push_str(&format!(r#" w:bidi="{escaped_lang}""#));
    }
    let bidi_ppr = if is_rtl { "<w:bidi/>" } else { "" };

    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr><w:pgSz w:w="{page_w}" w:h="{page_h}"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );

    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}">
  <w:docDefaults>
    <w:rPrDefault>
      <w:rPr>
        <w:rFonts w:ascii="Calibri" w:eastAsia="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/>
        <w:sz w:val="22"/>
        <w:szCs w:val="22"/>
        <w:lang {lang_attrs}/>
      </w:rPr>
    </w:rPrDefault>
    <w:pPrDefault>
      <w:pPr>
        {bidi_ppr}<w:spacing w:after="160" w:line="259" w:lineRule="auto"/>
      </w:pPr>
    </w:pPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/>
    <w:qFormat/>
  </w:style>
  <w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont">
    <w:name w:val="Default Paragraph Font"/>
    <w:uiPriority w:val="1"/>
    <w:semiHidden/>
    <w:unhideWhenUsed/>
  </w:style>
  <w:style w:type="table" w:default="1" w:styleId="TableNormal">
    <w:name w:val="Normal Table"/>
    <w:uiPriority w:val="99"/>
    <w:semiHidden/>
    <w:unhideWhenUsed/>
    <w:tblPr>
      <w:tblCellMar>
        <w:top w:w="0" w:type="dxa"/>
        <w:left w:w="108" w:type="dxa"/>
        <w:bottom w:w="0" w:type="dxa"/>
        <w:right w:w="108" w:type="dxa"/>
      </w:tblCellMar>
    </w:tblPr>
  </w:style>
  <w:style w:type="numbering" w:default="1" w:styleId="NoList">
    <w:name w:val="No List"/>
    <w:uiPriority w:val="99"/>
    <w:semiHidden/>
    <w:unhideWhenUsed/>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading1">
    <w:name w:val="heading 1"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:link w:val="Heading1Char"/>
    <w:uiPriority w:val="9"/>
    <w:qFormat/>
    <w:pPr>
      <w:keepNext/>
      <w:keepLines/>
      <w:spacing w:before="240" w:after="0"/>
      <w:outlineLvl w:val="0"/>
    </w:pPr>
    <w:rPr>
      <w:color w:val="2F5496"/>
      <w:sz w:val="32"/>
      <w:szCs w:val="32"/>
    </w:rPr>
  </w:style>
  <w:style w:type="character" w:customStyle="1" w:styleId="Heading1Char">
    <w:name w:val="Heading 1 Char"/>
    <w:basedOn w:val="DefaultParagraphFont"/>
    <w:link w:val="Heading1"/>
    <w:uiPriority w:val="9"/>
    <w:rPr>
      <w:color w:val="2F5496"/>
      <w:sz w:val="32"/>
      <w:szCs w:val="32"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading2">
    <w:name w:val="heading 2"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:link w:val="Heading2Char"/>
    <w:uiPriority w:val="9"/>
    <w:unhideWhenUsed/>
    <w:qFormat/>
    <w:pPr>
      <w:keepNext/>
      <w:keepLines/>
      <w:spacing w:before="40" w:after="0"/>
      <w:outlineLvl w:val="1"/>
    </w:pPr>
    <w:rPr>
      <w:color w:val="2F5496"/>
      <w:sz w:val="26"/>
      <w:szCs w:val="26"/>
    </w:rPr>
  </w:style>
  <w:style w:type="character" w:customStyle="1" w:styleId="Heading2Char">
    <w:name w:val="Heading 2 Char"/>
    <w:basedOn w:val="DefaultParagraphFont"/>
    <w:link w:val="Heading2"/>
    <w:uiPriority w:val="9"/>
    <w:rPr>
      <w:color w:val="2F5496"/>
      <w:sz w:val="26"/>
      <w:szCs w:val="26"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading3">
    <w:name w:val="heading 3"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:link w:val="Heading3Char"/>
    <w:uiPriority w:val="9"/>
    <w:unhideWhenUsed/>
    <w:qFormat/>
    <w:pPr>
      <w:keepNext/>
      <w:keepLines/>
      <w:spacing w:before="40" w:after="0"/>
      <w:outlineLvl w:val="2"/>
    </w:pPr>
    <w:rPr>
      <w:color w:val="1F3763"/>
      <w:sz w:val="24"/>
      <w:szCs w:val="24"/>
    </w:rPr>
  </w:style>
  <w:style w:type="character" w:customStyle="1" w:styleId="Heading3Char">
    <w:name w:val="Heading 3 Char"/>
    <w:basedOn w:val="DefaultParagraphFont"/>
    <w:link w:val="Heading3"/>
    <w:uiPriority w:val="9"/>
    <w:rPr>
      <w:color w:val="1F3763"/>
      <w:sz w:val="24"/>
      <w:szCs w:val="24"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Title">
    <w:name w:val="Title"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:link w:val="TitleChar"/>
    <w:uiPriority w:val="10"/>
    <w:qFormat/>
    <w:pPr>
      <w:spacing w:after="0" w:line="240" w:lineRule="auto"/>
      <w:contextualSpacing/>
    </w:pPr>
    <w:rPr>
      <w:sz w:val="56"/>
      <w:szCs w:val="56"/>
    </w:rPr>
  </w:style>
  <w:style w:type="character" w:customStyle="1" w:styleId="TitleChar">
    <w:name w:val="Title Char"/>
    <w:basedOn w:val="DefaultParagraphFont"/>
    <w:link w:val="Title"/>
    <w:uiPriority w:val="10"/>
    <w:rPr>
      <w:sz w:val="56"/>
      <w:szCs w:val="56"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Subtitle">
    <w:name w:val="Subtitle"/>
    <w:basedOn w:val="Normal"/>
    <w:next w:val="Normal"/>
    <w:link w:val="SubtitleChar"/>
    <w:uiPriority w:val="11"/>
    <w:qFormat/>
    <w:pPr>
      <w:spacing w:after="160" w:line="259" w:lineRule="auto"/>
    </w:pPr>
    <w:rPr>
      <w:color w:val="5A5A5A"/>
      <w:sz w:val="24"/>
      <w:szCs w:val="24"/>
    </w:rPr>
  </w:style>
  <w:style w:type="character" w:customStyle="1" w:styleId="SubtitleChar">
    <w:name w:val="Subtitle Char"/>
    <w:basedOn w:val="DefaultParagraphFont"/>
    <w:link w:val="Subtitle"/>
    <w:uiPriority w:val="11"/>
    <w:rPr>
      <w:color w:val="5A5A5A"/>
      <w:sz w:val="24"/>
      <w:szCs w:val="24"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="ListParagraph">
    <w:name w:val="List Paragraph"/>
    <w:basedOn w:val="Normal"/>
    <w:uiPriority w:val="34"/>
    <w:qFormat/>
    <w:pPr>
      <w:ind w:left="720"/>
      <w:contextualSpacing/>
    </w:pPr>
  </w:style>
  <w:style w:type="character" w:styleId="Hyperlink">
    <w:name w:val="Hyperlink"/>
    <w:basedOn w:val="DefaultParagraphFont"/>
    <w:uiPriority w:val="99"/>
    <w:unhideWhenUsed/>
    <w:rPr>
      <w:color w:val="0563C1"/>
      <w:u w:val="single"/>
    </w:rPr>
  </w:style>
  <w:style w:type="table" w:styleId="TableGrid">
    <w:name w:val="Table Grid"/>
    <w:basedOn w:val="TableNormal"/>
    <w:uiPriority w:val="39"/>
    <w:tblPr>
      <w:tblBorders>
        <w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/>
        <w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/>
        <w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/>
        <w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/>
        <w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/>
        <w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/>
      </w:tblBorders>
    </w:tblPr>
  </w:style>
</w:styles>"#
    );

    let limits = ResourceLimits::DEFAULT;
    let mut warnings = WarningCollector::new(limits.max_warnings);
    let doc_id = pkg.main_part_id().clone();
    let doc_ct = match pkg.package_kind() {
        PackageKind::Template => CONTENT_TYPE_TEMPLATE_MAIN,
        PackageKind::Document => CONTENT_TYPE_DOCUMENT_MAIN,
    };
    let raw_doc = read_xml_bounded(document_xml.as_bytes(), &limits).expect("static document xml");
    let doc_part =
        build_ooxml_part(doc_id, doc_ct, &raw_doc, &mut warnings).expect("static document part");
    ensure_part(&mut pkg, doc_part).expect("replace default document part");

    let styles_id = PartId::new("word/styles.xml").expect("valid styles part id");
    let raw_styles = read_xml_bounded(styles_xml.as_bytes(), &limits).expect("static styles xml");
    let styles_part = build_ooxml_part(styles_id, CONTENT_TYPE_STYLES, &raw_styles, &mut warnings)
        .expect("static styles part");
    debug_assert!(warnings.is_empty());
    ensure_part(&mut pkg, styles_part).expect("replace default styles part");
    pkg
}

#[cfg(test)]
mod tests {
    use rocx_contracts::PartId;

    use crate::styles::model::find_wml_child;

    use super::{
        PAPER_FORMATS, default_page_size_twips_for_lang, embedded_default_normal_dotx,
        embedded_default_normal_dotx_for_lang,
    };

    fn read_pg_sz_twips(pkg: &crate::package::OoxmlPackage) -> (String, String) {
        let body = pkg.main_part().root.children[0]
            .as_element()
            .expect("body element");
        let sect_pr = find_wml_child(body, "sectPr").expect("sectPr");
        let pg_sz = find_wml_child(sect_pr, "pgSz").expect("pgSz");
        (
            pg_sz.wml_attr("w").expect("w:w").to_owned(),
            pg_sz.wml_attr("h").expect("w:h").to_owned(),
        )
    }

    fn read_doc_defaults_lang(
        pkg: &crate::package::OoxmlPackage,
    ) -> (Option<String>, Option<String>, Option<String>, bool) {
        let styles = pkg
            .part(&PartId::new("word/styles.xml").unwrap())
            .expect("styles part");
        let dd = find_wml_child(&styles.root, "docDefaults").expect("docDefaults");
        let rpr_def = find_wml_child(dd, "rPrDefault").expect("rPrDefault");
        let rpr = find_wml_child(rpr_def, "rPr").expect("rPr");
        let lang = find_wml_child(rpr, "lang").expect("w:lang");
        let ppr_def = find_wml_child(dd, "pPrDefault").expect("pPrDefault");
        let has_bidi = find_wml_child(ppr_def, "pPr")
            .and_then(|ppr| find_wml_child(ppr, "bidi"))
            .is_some();
        (
            lang.wml_attr("val").map(str::to_owned),
            lang.wml_attr("eastAsia").map(str::to_owned),
            lang.wml_attr("bidi").map(str::to_owned),
            has_bidi,
        )
    }

    #[test]
    fn embedded_normal_dotx_for_lang_sets_standard_page_size_and_lang() {
        assert!(PAPER_FORMATS.len() >= 20);
        assert_eq!(default_page_size_twips_for_lang("en-US"), (12_240, 15_840));
        assert_eq!(default_page_size_twips_for_lang("en"), (12_240, 15_840));
        assert_eq!(default_page_size_twips_for_lang("en-GB"), (11_906, 16_838));
        for tag in [
            "ar", "de", "es", "fr", "he", "hi", "id", "ja", "pl", "pt-BR", "ru", "tr", "zh-CN",
        ] {
            assert_eq!(
                default_page_size_twips_for_lang(tag),
                (11_906, 16_838),
                "expected A4 for `{tag}`"
            );
        }

        let en_us = embedded_default_normal_dotx_for_lang("en-US");
        en_us.validate_invariants().expect("en-US valid");
        assert_eq!(
            read_pg_sz_twips(&en_us),
            ("12240".to_owned(), "15840".to_owned())
        );
        assert_eq!(
            read_doc_defaults_lang(&en_us),
            (Some("en-US".to_owned()), None, None, false)
        );
        assert_eq!(
            read_pg_sz_twips(&embedded_default_normal_dotx()),
            ("12240".to_owned(), "15840".to_owned())
        );

        let en_gb = embedded_default_normal_dotx_for_lang("en-GB");
        en_gb.validate_invariants().expect("en-GB valid");
        assert_eq!(
            read_pg_sz_twips(&en_gb),
            ("11906".to_owned(), "16838".to_owned())
        );
        assert_eq!(
            read_doc_defaults_lang(&en_gb),
            (Some("en-GB".to_owned()), None, None, false)
        );

        let de = embedded_default_normal_dotx_for_lang("de");
        de.validate_invariants().expect("de valid");
        assert_eq!(
            read_pg_sz_twips(&de),
            ("11906".to_owned(), "16838".to_owned())
        );
        assert_eq!(
            read_doc_defaults_lang(&de),
            (Some("de-DE".to_owned()), None, None, false)
        );

        let ja = embedded_default_normal_dotx_for_lang("ja");
        ja.validate_invariants().expect("ja valid");
        assert_eq!(
            read_pg_sz_twips(&ja),
            ("11906".to_owned(), "16838".to_owned())
        );
        assert_eq!(
            read_doc_defaults_lang(&ja),
            (
                Some("ja-JP".to_owned()),
                Some("ja-JP".to_owned()),
                None,
                false
            )
        );

        let zh = embedded_default_normal_dotx_for_lang("zh-CN");
        zh.validate_invariants().expect("zh-CN valid");
        assert_eq!(
            read_doc_defaults_lang(&zh),
            (
                Some("zh-CN".to_owned()),
                Some("zh-CN".to_owned()),
                None,
                false
            )
        );

        let ar = embedded_default_normal_dotx_for_lang("ar");
        ar.validate_invariants().expect("ar valid");
        assert_eq!(
            read_pg_sz_twips(&ar),
            ("11906".to_owned(), "16838".to_owned())
        );
        assert_eq!(
            read_doc_defaults_lang(&ar),
            (
                Some("ar-SA".to_owned()),
                None,
                Some("ar-SA".to_owned()),
                true
            )
        );

        let he = embedded_default_normal_dotx_for_lang("he");
        he.validate_invariants().expect("he valid");
        assert_eq!(
            read_doc_defaults_lang(&he),
            (
                Some("he-IL".to_owned()),
                None,
                Some("he-IL".to_owned()),
                true
            )
        );
    }

    #[test]
    fn embedded_normal_dotx_for_korean_sets_a4_and_east_asia_lang() {
        assert_eq!(default_page_size_twips_for_lang("ko"), (11_906, 16_838));
        assert_eq!(default_page_size_twips_for_lang("ko-KR"), (11_906, 16_838));

        for tag in ["ko", "ko-KR"] {
            let pkg = embedded_default_normal_dotx_for_lang(tag);
            pkg.validate_invariants().expect("ko pkg valid");
            assert_eq!(
                read_pg_sz_twips(&pkg),
                ("11906".to_owned(), "16838".to_owned()),
                "expected A4 for `{tag}`"
            );
            assert_eq!(
                read_doc_defaults_lang(&pkg),
                (
                    Some("ko-KR".to_owned()),
                    Some("ko-KR".to_owned()),
                    None,
                    false
                ),
                "expected ko-KR eastAsia defaults for `{tag}`"
            );
        }
    }
}
