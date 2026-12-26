//! 4-tier offline-first CSL 1.0.2 style registry (Zotero dir -> profile cache -> opt-in fetch -> built-in).

use std::fs;
use std::path::{Path, PathBuf};

use hayagriva::citationberg::{IndependentStyle, StyleClass};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use rocx_contracts::{CitationStyle, MAX_ZOTERO_CSL_BYTES, ZoteroConfig};
use serde::{Deserialize, Serialize};

const MAX_CSL_ATTRS_PER_TAG: usize = 64;
const MAX_CSL_XMLNS_DECLS: usize = 16;
const MAX_CSL_XML_DEPTH: usize = 64;

use crate::error::ZoteroError;
use crate::transport::{ZoteroHttpRequest, ZoteroTransport};

/// Origin tier where a CSL style was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CslStyleSource {
    /// Discovered inside the user's local Zotero Data Directory (`styles/*.csl`).
    ZoteroDir,
    /// Loaded from Rocx's profile CSL cache (`<profile>/csl/styles/*.csl`).
    ProfileCache,
    /// Built-in zero-dependency Rocx academic style fallback.
    Builtin,
}

/// Metadata summary of a selectable CSL citation style.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CslStyleDescriptor {
    /// Canonical CSL URI or ID (e.g. `"http://www.zotero.org/styles/apa"`).
    pub id: String,
    /// Human-readable display title.
    pub title: String,
    /// `true` when the CSL style places citations inside footnotes/endnotes (`class="note"`).
    pub is_note_style: bool,
    /// Resolution source tier.
    pub source: CslStyleSource,
}

/// Resolved style ready for [`crate::csl::format_document_citations`].
#[derive(Debug, Clone)]
pub enum ResolvedCslStyle {
    /// Full CSL 1.0.2 XML style parsed via `citationberg`.
    CslXml {
        /// Canonical style descriptor.
        descriptor: CslStyleDescriptor,
        /// Raw `.csl` XML source text.
        xml: String,
        /// Optional matching locale XML text (e.g. `locales-en-US.xml`).
        locale_xml: Option<String>,
    },
    /// Built-in zero-dependency fallback style.
    Builtin {
        /// Canonical style descriptor.
        descriptor: CslStyleDescriptor,
        /// Built-in style enum variant.
        style: CitationStyle,
    },
}

impl ResolvedCslStyle {
    /// Returns the style's descriptor metadata.
    #[must_use]
    pub const fn descriptor(&self) -> &CslStyleDescriptor {
        match self {
            Self::CslXml { descriptor, .. } | Self::Builtin { descriptor, .. } => descriptor,
        }
    }

    /// Returns `true` when citations should be placed in footnotes/endnotes.
    #[must_use]
    pub const fn is_note_style(&self) -> bool {
        self.descriptor().is_note_style
    }
}

/// Converts a Zotero CSL style URI or ID into a safe filename slug (e.g. `"apa"`).
#[must_use]
pub fn style_id_to_slug(style_id: &str) -> String {
    let trimmed = style_id.trim().trim_end_matches('/');
    let tail = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let no_ext = tail.strip_suffix(".csl").unwrap_or(tail);
    let slug: String = no_ext
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        .take(128)
        .map(|b| char::from(b.to_ascii_lowercase()))
        .collect();

    if slug.is_empty() {
        "apa".to_owned()
    } else {
        slug
    }
}

/// Detects the default Zotero Data Directory on desktop platforms without creating anything.
#[must_use]
pub fn default_zotero_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Zotero"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Zotero"))
    }
}

fn builtin_styles() -> Vec<(CitationStyle, CslStyleDescriptor)> {
    vec![
        (
            CitationStyle::Apa,
            CslStyleDescriptor {
                id: "http://www.zotero.org/styles/apa".to_owned(),
                title: "American Psychological Association (APA 7th, Built-in)".to_owned(),
                is_note_style: false,
                source: CslStyleSource::Builtin,
            },
        ),
        (
            CitationStyle::Mla,
            CslStyleDescriptor {
                id: "http://www.zotero.org/styles/modern-language-association".to_owned(),
                title: "Modern Language Association (MLA 9th, Built-in)".to_owned(),
                is_note_style: false,
                source: CslStyleSource::Builtin,
            },
        ),
        (
            CitationStyle::Chicago,
            CslStyleDescriptor {
                id: "http://www.zotero.org/styles/chicago-author-date".to_owned(),
                title: "Chicago Manual of Style (Author-Date, Built-in)".to_owned(),
                is_note_style: false,
                source: CslStyleSource::Builtin,
            },
        ),
        (
            CitationStyle::Chicago,
            CslStyleDescriptor {
                id: "http://www.zotero.org/styles/chicago-note-bibliography".to_owned(),
                title: "Chicago Manual of Style (Notes & Bibliography, Built-in)".to_owned(),
                is_note_style: true,
                source: CslStyleSource::Builtin,
            },
        ),
        (
            CitationStyle::Ieee,
            CslStyleDescriptor {
                id: "http://www.zotero.org/styles/ieee".to_owned(),
                title: "IEEE (Numeric, Built-in)".to_owned(),
                is_note_style: false,
                source: CslStyleSource::Builtin,
            },
        ),
        (
            CitationStyle::Harvard,
            CslStyleDescriptor {
                id: "http://www.zotero.org/styles/harvard-cite-them-right".to_owned(),
                title: "Harvard Cite Them Right (Built-in)".to_owned(),
                is_note_style: false,
                source: CslStyleSource::Builtin,
            },
        ),
        (
            CitationStyle::Iso690,
            CslStyleDescriptor {
                id: "http://www.zotero.org/styles/iso690-author-date-en".to_owned(),
                title: "ISO 690 (Author-Date, Built-in)".to_owned(),
                is_note_style: false,
                source: CslStyleSource::Builtin,
            },
        ),
    ]
}

fn match_builtin_style(style_id: &str) -> (CitationStyle, CslStyleDescriptor) {
    let low = style_id.to_ascii_lowercase();
    let wants_note = (low.contains("chicago") && low.contains("note"))
        || (low.contains("turabian") && low.contains("note"))
        || low.contains("oscola")
        || low.contains("mhra");

    if wants_note
        && let Some(entry) = builtin_styles()
            .into_iter()
            .find(|(_, d)| d.id.ends_with("chicago-note-bibliography"))
    {
        return entry;
    }

    let matched = if low.contains("ieee") || low.contains("vancouver") {
        CitationStyle::Ieee
    } else if low.contains("mla") || low.contains("modern-language-association") {
        CitationStyle::Mla
    } else if low.contains("chicago") || low.contains("turabian") {
        CitationStyle::Chicago
    } else if low.contains("harvard") {
        CitationStyle::Harvard
    } else if low.contains("iso690") || low.contains("iso-690") {
        CitationStyle::Iso690
    } else {
        CitationStyle::Apa
    };

    builtin_styles()
        .into_iter()
        .find(|(s, d)| *s == matched && !d.is_note_style)
        .unwrap_or_else(|| builtin_styles().remove(0))
}

fn read_bounded_csl_file(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;

    if !meta.is_file() || meta.len() > MAX_ZOTERO_CSL_BYTES as u64 {
        return None;
    }

    fs::read_to_string(path).ok()
}

fn check_csl_tag_bounds(tag: &BytesStart<'_>, xmlns_total: &mut usize) -> Result<(), ZoteroError> {
    let mut attr_count = 0usize;

    for attr_res in tag.attributes() {
        let attr = attr_res
            .map_err(|err| ZoteroError::CslStyle(format!("malformed CSL attribute: {err}")))?;
        attr_count += 1;

        if attr_count > MAX_CSL_ATTRS_PER_TAG {
            return Err(ZoteroError::CslStyle(format!(
                "CSL tag exceeds {MAX_CSL_ATTRS_PER_TAG} attributes"
            )));
        }

        let key = attr.key.as_ref();

        if key == "xmlns" || key.starts_with("xmlns:") {
            *xmlns_total += 1;

            if *xmlns_total > MAX_CSL_XMLNS_DECLS {
                return Err(ZoteroError::CslStyle(format!(
                    "CSL XML exceeds {MAX_CSL_XMLNS_DECLS} namespace declarations"
                )));
            }
        }
    }

    Ok(())
}

/// Pre-validates CSL XML bounds using workspace `quick-xml 0.42.0` before invoking `citationberg`.
pub(crate) fn validate_csl_xml_bounds(xml: &str) -> Result<(), ZoteroError> {
    if xml.len() > MAX_ZOTERO_CSL_BYTES {
        return Err(ZoteroError::SizeLimit(format!(
            "CSL style exceeds {MAX_ZOTERO_CSL_BYTES} bytes"
        )));
    }

    let mut reader = Reader::from_str(xml);
    let mut depth = 0usize;
    let mut xmlns_total = 0usize;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                depth += 1;

                if depth > MAX_CSL_XML_DEPTH {
                    return Err(ZoteroError::CslStyle(format!(
                        "CSL XML exceeds nesting depth {MAX_CSL_XML_DEPTH}"
                    )));
                }

                check_csl_tag_bounds(&e, &mut xmlns_total)?;
            }
            Ok(Event::Empty(e)) => {
                if depth + 1 > MAX_CSL_XML_DEPTH {
                    return Err(ZoteroError::CslStyle(format!(
                        "CSL XML exceeds nesting depth {MAX_CSL_XML_DEPTH}"
                    )));
                }

                check_csl_tag_bounds(&e, &mut xmlns_total)?;
            }
            Ok(Event::End(_)) => {
                depth = depth.saturating_sub(1);
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                return Err(ZoteroError::CslStyle(format!("malformed CSL XML: {err}")));
            }
        }
    }

    Ok(())
}

fn descriptor_from_csl_xml(xml: &str, source: CslStyleSource) -> Option<CslStyleDescriptor> {
    validate_csl_xml_bounds(xml).ok()?;
    let parsed = IndependentStyle::from_xml(xml).ok()?;
    let id = parsed.info.id.clone();
    let title = parsed.info.title.value.clone();
    let is_note_style = parsed.settings.class == StyleClass::Note;

    Some(CslStyleDescriptor {
        id,
        title,
        is_note_style,
        source,
    })
}

/// Offline-first 4-tier CSL style discovery and cache manager.
#[derive(Debug, Clone, Default)]
pub struct CslStyleRegistry {
    zotero_styles_dir: Option<PathBuf>,
    profile_csl_dir: Option<PathBuf>,
}

impl CslStyleRegistry {
    /// Creates a registry reading Zotero's `styles/` folder and Rocx's profile CSL cache.
    #[must_use]
    pub fn new(zotero_data_dir: Option<&Path>, profile_dir: Option<&Path>) -> Self {
        let zotero_styles_dir = zotero_data_dir
            .map(PathBuf::from)
            .or_else(default_zotero_data_dir)
            .map(|d| d.join("styles"));
        let profile_csl_dir = profile_dir.map(|p| p.join("csl"));

        Self {
            zotero_styles_dir,
            profile_csl_dir,
        }
    }

    /// Creates a registry configured from a [`ZoteroConfig`] and optional profile directory.
    #[must_use]
    pub fn from_config(cfg: &ZoteroConfig, profile_dir: Option<&Path>) -> Self {
        let data_dir = cfg
            .zotero_data_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(Path::new);

        Self::new(data_dir, profile_dir)
    }

    fn scan_dir(dir: &Path, source: CslStyleSource, out: &mut Vec<CslStyleDescriptor>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };

        for entry in entries.flatten().take(500) {
            let path = entry.path();

            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("csl"))
                && let Some(xml) = read_bounded_csl_file(&path)
                && let Some(desc) = descriptor_from_csl_xml(&xml, source)
                && !out.iter().any(|d| d.id == desc.id)
            {
                out.push(desc);
            }
        }
    }

    /// Lists all discoverable styles across Zotero data dir, profile cache, and built-in fallbacks.
    #[must_use]
    pub fn list_available_styles(&self) -> Vec<CslStyleDescriptor> {
        let mut out = Vec::new();

        if let Some(ref zdir) = self.zotero_styles_dir {
            Self::scan_dir(zdir, CslStyleSource::ZoteroDir, &mut out);
        }

        if let Some(ref pdir) = self.profile_csl_dir {
            Self::scan_dir(&pdir.join("styles"), CslStyleSource::ProfileCache, &mut out);
        }

        out.sort_by_key(|a| a.title.to_lowercase());

        for (_, builtin) in builtin_styles() {
            if !out.iter().any(|d| d.id == builtin.id) {
                out.push(builtin);
            }
        }

        out
    }

    fn load_locale_xml(&self, locale: &str) -> Option<String> {
        let pdir = self.profile_csl_dir.as_ref()?;
        let clean = locale.trim();

        if clean.is_empty() || clean.contains(['/', '\\', '.']) {
            return None;
        }

        read_bounded_csl_file(&pdir.join("locales").join(format!("locales-{clean}.xml")))
    }

    /// Resolves `style_id` using local Zotero dir, profile cache, and built-in fallback.
    #[must_use]
    pub fn resolve_style(&self, style_id: &str, locale: &str) -> ResolvedCslStyle {
        let slug = style_id_to_slug(style_id);
        let locale_xml = self.load_locale_xml(locale);

        for (dir_opt, source) in [
            (self.zotero_styles_dir.as_ref(), CslStyleSource::ZoteroDir),
            (self.profile_csl_dir.as_ref(), CslStyleSource::ProfileCache),
        ] {
            if let Some(base) = dir_opt {
                let candidate = if source == CslStyleSource::ProfileCache {
                    base.join("styles").join(format!("{slug}.csl"))
                } else {
                    base.join(format!("{slug}.csl"))
                };

                if let Some(xml) = read_bounded_csl_file(&candidate)
                    && let Some(descriptor) = descriptor_from_csl_xml(&xml, source)
                {
                    return ResolvedCslStyle::CslXml {
                        descriptor,
                        xml,
                        locale_xml,
                    };
                }
            }
        }

        let (style, descriptor) = match_builtin_style(style_id);

        ResolvedCslStyle::Builtin { descriptor, style }
    }

    /// Validates and saves a user-imported `.csl` XML file into `<profile>/csl/styles/`.
    pub fn import_csl_xml(&self, xml: &str) -> Result<CslStyleDescriptor, ZoteroError> {
        if xml.len() > MAX_ZOTERO_CSL_BYTES {
            return Err(ZoteroError::SizeLimit(format!(
                "CSL style exceeds {MAX_ZOTERO_CSL_BYTES} bytes"
            )));
        }

        let descriptor =
            descriptor_from_csl_xml(xml, CslStyleSource::ProfileCache).ok_or_else(|| {
                ZoteroError::CslStyle("invalid CSL 1.0.2 independent style XML".to_owned())
            })?;
        let pdir = self.profile_csl_dir.as_ref().ok_or_else(|| {
            ZoteroError::InvalidConfig("no profile CSL cache directory configured".to_owned())
        })?;
        let styles_dir = pdir.join("styles");
        fs::create_dir_all(&styles_dir).map_err(|e| ZoteroError::Io(e.to_string()))?;
        let slug = style_id_to_slug(&descriptor.id);
        let dest = styles_dir.join(format!("{slug}.csl"));
        fs::write(&dest, xml.as_bytes()).map_err(|e| ZoteroError::Io(e.to_string()))?;

        Ok(descriptor)
    }

    /// Explicitly fetches an official CSL style from `https://www.zotero.org/styles/<slug>` and caches it.
    pub fn fetch_and_cache_style(
        &self,
        style_id: &str,
        transport: &dyn ZoteroTransport,
        timeout_ms: u32,
        block_external_network: bool,
    ) -> Result<CslStyleDescriptor, ZoteroError> {
        if block_external_network {
            return Err(ZoteroError::BlockedByPolicy(
                "remote CSL style download blocked by session policy".to_owned(),
            ));
        }

        let slug = style_id_to_slug(style_id);
        let url = format!("https://www.zotero.org/styles/{slug}");
        let resp = transport.get(&ZoteroHttpRequest {
            url,
            headers: Vec::new(),
            timeout_ms,
            max_bytes: MAX_ZOTERO_CSL_BYTES,
            is_local: false,
            allow_remote_local: false,
            block_external_network,
        })?;

        if !(200..300).contains(&resp.status) {
            return Err(ZoteroError::CslStyle(format!(
                "style download returned HTTP {}",
                resp.status
            )));
        }

        let xml = String::from_utf8(resp.body)
            .map_err(|e| ZoteroError::CslStyle(format!("invalid UTF-8 CSL style: {e}")))?;

        self.import_csl_xml(&xml)
    }
}
