//! OOXML `customXml` Bibliography source store, validation, and 6-style academic citation formatter.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{CitationStyle, PartId, sanitize_hyperlink_url};
use serde::{Deserialize, Serialize};

use crate::errors::{StoreError, StoreRejection};
use crate::namespaces::{BIB_NS, DS_NS, PrefixTag, XmlNamespace};
use crate::opc::{CONTENT_TYPE_XML, REL_TYPE_CUSTOM_XML, REL_TYPE_CUSTOM_XML_PROPS, TargetMode};
use crate::opc_names::{part_name_key, rels_part_for};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_part};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlText,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::is_valid_xml_text;

pub use crate::opc::CONTENT_TYPE_CUSTOM_XML_PROPS;

/// Maximum bibliographic sources permitted per OOXML document.
pub const MAX_BIB_SOURCES: usize = 2_000;
/// Maximum contributors/authors permitted on a single bibliographic source.
pub const MAX_BIB_AUTHORS: usize = 32;
/// Maximum UTF-8 byte length permitted on any bibliographic text field.
pub const MAX_BIB_FIELD_LEN: usize = 1_024;
/// Maximum ASCII byte length permitted on [`BibSource::tag`].
const MAX_BIB_TAG_LEN: usize = 64;

/// OOXML `ST_SourceType` bibliography source category (all 17 standard variants).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum BibSourceType {
    /// Printed or electronic book (`Book`).
    #[default]
    Book = 0,
    /// Peer-reviewed journal article (`JournalArticle`).
    JournalArticle = 1,
    /// Published conference proceedings paper (`ConferenceProceedings`).
    ConferenceProceedings = 2,
    /// Technical or institutional report (`Report`).
    Report = 3,
    /// Online website or web page (`InternetSite`).
    InternetSite = 4,
    /// Chapter or section inside an edited book (`BookSection`).
    BookSection = 5,
    /// Periodical or magazine article (`ArticleInAPeriodical`).
    ArticleInAPeriodical = 6,
    /// Miscellaneous source (`Misc`).
    Misc = 7,
    /// Audio or sound recording (`SoundRecording`).
    SoundRecording = 8,
    /// Live or recorded stage performance (`Performance`).
    Performance = 9,
    /// Visual art or exhibition work (`Art`).
    Art = 10,
    /// Specific document hosted on a website (`DocumentFromInternetSite`).
    DocumentFromInternetSite = 11,
    /// Motion picture or video recording (`Film`).
    Film = 12,
    /// Published or conducted interview (`Interview`).
    Interview = 13,
    /// Registered patent (`Patent`).
    Patent = 14,
    /// Electronic medium or software/dataset (`ElectronicSource`).
    ElectronicSource = 15,
    /// Legal case or court decision (`Case`).
    Case = 16,
}

impl BibSourceType {
    /// All 17 canonical OOXML `ST_SourceType` variants in display order.
    pub const ALL: [Self; 17] = [
        Self::Book,
        Self::BookSection,
        Self::JournalArticle,
        Self::ArticleInAPeriodical,
        Self::ConferenceProceedings,
        Self::Report,
        Self::SoundRecording,
        Self::Performance,
        Self::Art,
        Self::DocumentFromInternetSite,
        Self::InternetSite,
        Self::Film,
        Self::Interview,
        Self::Patent,
        Self::ElectronicSource,
        Self::Case,
        Self::Misc,
    ];

    /// Canonical OOXML `ST_SourceType` element text token.
    #[must_use]
    pub const fn as_ooxml_str(self) -> &'static str {
        match self {
            Self::Book => "Book",
            Self::BookSection => "BookSection",
            Self::JournalArticle => "JournalArticle",
            Self::ArticleInAPeriodical => "ArticleInAPeriodical",
            Self::ConferenceProceedings => "ConferenceProceedings",
            Self::Report => "Report",
            Self::SoundRecording => "SoundRecording",
            Self::Performance => "Performance",
            Self::Art => "Art",
            Self::DocumentFromInternetSite => "DocumentFromInternetSite",
            Self::InternetSite => "InternetSite",
            Self::Film => "Film",
            Self::Interview => "Interview",
            Self::Patent => "Patent",
            Self::ElectronicSource => "ElectronicSource",
            Self::Case => "Case",
            Self::Misc => "Misc",
        }
    }

    /// Parses an OOXML `ST_SourceType` token or friendly UI alias (case-insensitive).
    #[must_use]
    pub fn from_ooxml_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "book" => Some(Self::Book),
            "booksection" | "chapter" => Some(Self::BookSection),
            "journalarticle" | "journal" => Some(Self::JournalArticle),
            "articleinaperiodical" | "periodical" => Some(Self::ArticleInAPeriodical),
            "conferenceproceedings" | "conference" => Some(Self::ConferenceProceedings),
            "report" => Some(Self::Report),
            "soundrecording" | "sound" | "audio" => Some(Self::SoundRecording),
            "performance" => Some(Self::Performance),
            "art" | "artwork" => Some(Self::Art),
            "documentfrominternetsite" | "webdocument" => Some(Self::DocumentFromInternetSite),
            "internetsite" | "website" => Some(Self::InternetSite),
            "film" | "movie" | "video" => Some(Self::Film),
            "interview" => Some(Self::Interview),
            "patent" => Some(Self::Patent),
            "electronicsource" | "electronic" => Some(Self::ElectronicSource),
            "case" | "legalcase" => Some(Self::Case),
            "misc" | "miscellaneous" => Some(Self::Misc),
            _ => None,
        }
    }

    /// Returns `true` when the work title is conventionally quoted in MLA/Chicago/IEEE entries.
    #[must_use]
    pub const fn is_quoted_title_work(self) -> bool {
        matches!(
            self,
            Self::JournalArticle
                | Self::ConferenceProceedings
                | Self::BookSection
                | Self::ArticleInAPeriodical
                | Self::DocumentFromInternetSite
                | Self::Interview
        )
    }

    /// Optional medium/type tag for non-print or specialized OOXML `ST_SourceType` entries.
    #[must_use]
    pub const fn medium_descriptor(self) -> Option<&'static str> {
        match self {
            Self::SoundRecording => Some("Sound recording"),
            Self::Performance => Some("Performance"),
            Self::Art => Some("Artwork"),
            Self::Film => Some("Film"),
            Self::Interview => Some("Interview"),
            Self::Patent => Some("Patent"),
            Self::ElectronicSource => Some("Electronic source"),
            Self::Case => Some("Legal case"),
            _ => None,
        }
    }
}

/// Individual or corporate author entry inside [`BibSource::authors`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct BibAuthor {
    /// Given / first name.
    pub first: String,
    /// Middle name or initial.
    pub middle: String,
    /// Family / last name.
    pub last: String,
    /// Optional corporate / organizational author name.
    pub corporate: Option<String>,
}

/// One bibliographic source record stored in `customXml/item*.xml` (`<b:Source>`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct BibSource {
    /// Unique ASCII citation tag (`1..=64` printable non-space ASCII bytes without quotes or backslashes).
    pub tag: String,
    /// OOXML source classification (`ST_SourceType`).
    pub source_type: BibSourceType,
    /// Title of work.
    pub title: String,
    /// Ordered personal or corporate contributors.
    pub authors: Vec<BibAuthor>,
    /// Publication year string.
    pub year: String,
    /// Publisher or organization name.
    pub publisher: String,
    /// Publication city/location.
    pub city: String,
    /// Journal, proceedings, or site name.
    pub journal_name: String,
    /// Volume identifier.
    pub volume: String,
    /// Issue number.
    pub issue: String,
    /// Page range (`"12-34"`).
    pub pages: String,
    /// Source URL (validated with `sanitize_hyperlink_url` when non-empty).
    pub url: String,
    /// Digital Object Identifier.
    pub doi: String,
    /// Access date string for web sources.
    pub access_date: String,
}

fn validate_bib_field(label: &str, value: &str) -> Result<(), StoreRejection> {
    if value.len() > MAX_BIB_FIELD_LEN {
        return Err(StoreRejection::InvalidArgs(format!(
            "bibliography {label} exceeds {MAX_BIB_FIELD_LEN} bytes"
        )));
    }
    if !is_valid_xml_text(value) || value.contains(['\r', '\n']) {
        return Err(StoreRejection::InvalidArgs(format!(
            "bibliography {label} must be valid XML 1.0 text without line breaks"
        )));
    }
    Ok(())
}

fn validate_bib_tag(tag: &str) -> Result<(), StoreRejection> {
    if tag.is_empty() || tag.len() > MAX_BIB_TAG_LEN {
        return Err(StoreRejection::InvalidArgs(format!(
            "bibliography tag length must be in 1..={MAX_BIB_TAG_LEN}"
        )));
    }
    if !is_valid_xml_text(tag)
        || !tag
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
    {
        return Err(StoreRejection::InvalidArgs(
            "bibliography tag must be printable non-space ASCII without quotes or backslashes"
                .to_owned(),
        ));
    }
    Ok(())
}

fn validate_bib_author(author: &BibAuthor) -> Result<(), StoreRejection> {
    validate_bib_field("author first name", &author.first)?;
    validate_bib_field("author middle name", &author.middle)?;
    validate_bib_field("author last name", &author.last)?;
    if let Some(corp) = author.corporate.as_deref() {
        validate_bib_field("corporate author", corp)?;
    }
    let has_any = !author.first.trim().is_empty()
        || !author.middle.trim().is_empty()
        || !author.last.trim().is_empty()
        || author
            .corporate
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty());
    if !has_any {
        return Err(StoreRejection::InvalidArgs(
            "bibliography author entry cannot be completely blank".to_owned(),
        ));
    }
    Ok(())
}

impl BibSource {
    /// Validates XML 1.0 well-formedness, ASCII tag bounds, author limits, field lengths, and URL safety.
    pub fn validate(&self) -> Result<(), StoreRejection> {
        validate_bib_tag(&self.tag)?;
        if self.authors.len() > MAX_BIB_AUTHORS {
            return Err(StoreRejection::InvalidArgs(format!(
                "bibliography authors count exceeds {MAX_BIB_AUTHORS}"
            )));
        }
        for author in &self.authors {
            validate_bib_author(author)?;
        }
        for (label, value) in [
            ("title", self.title.as_str()),
            ("year", self.year.as_str()),
            ("publisher", self.publisher.as_str()),
            ("city", self.city.as_str()),
            ("journalName", self.journal_name.as_str()),
            ("volume", self.volume.as_str()),
            ("issue", self.issue.as_str()),
            ("pages", self.pages.as_str()),
            ("url", self.url.as_str()),
            ("doi", self.doi.as_str()),
            ("accessDate", self.access_date.as_str()),
        ] {
            validate_bib_field(label, value)?;
        }
        let url_trimmed = self.url.trim();
        if !url_trimmed.is_empty() && sanitize_hyperlink_url(url_trimmed).is_none() {
            return Err(StoreRejection::InvalidArgs(format!(
                "bibliography URL `{url_trimmed}` rejected by hyperlink allowlist"
            )));
        }
        Ok(())
    }
}

/// Document-level bibliography catalog and active citation style.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BibliographyStore {
    /// Active document-wide citation formatting style.
    pub selected_style: CitationStyle,
    /// Bibliographic sources keyed by unique ASCII `tag`.
    pub sources: BTreeMap<String, BibSource>,
}

fn collect_elem_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &elem.children {
        match ch {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(ce) => out.push_str(&collect_elem_text(ce)),
        }
    }
    out
}

fn find_bib_child_text(elem: &OoxmlElement, local: &str) -> Option<String> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.namespace.as_str() == BIB_NS && c.local_name.as_ref() == local)
        .map(|c| collect_elem_text(c).trim().to_owned())
}

fn parse_citation_style_attr(root: &OoxmlElement) -> CitationStyle {
    for attr_name in ["StyleName", "SelectedStyle"] {
        if let Some(raw) = root
            .attributes
            .iter()
            .find(|a| {
                a.local_name.as_ref() == attr_name
                    && (a.namespace == XmlNamespace::None || a.namespace.as_str() == BIB_NS)
            })
            .map(|a| a.value.trim())
            && let Some(parsed) = parse_ooxml_citation_style(raw)
        {
            return parsed;
        }
    }
    CitationStyle::default()
}

fn parse_ooxml_citation_style(raw: &str) -> Option<CitationStyle> {
    let low = raw.trim().to_ascii_lowercase();
    if let Some(direct) = CitationStyle::from_id_str(&low) {
        return Some(direct);
    }
    if low.contains("apa") {
        Some(CitationStyle::Apa)
    } else if low.contains("mla") {
        Some(CitationStyle::Mla)
    } else if low.contains("chicago") || low.contains("turabian") {
        Some(CitationStyle::Chicago)
    } else if low.contains("ieee") {
        Some(CitationStyle::Ieee)
    } else if low.contains("harvard") {
        Some(CitationStyle::Harvard)
    } else if low.contains("iso690") || low.contains("iso 690") || low.contains("iso-690") {
        Some(CitationStyle::Iso690)
    } else {
        None
    }
}

fn parse_person_author(person: &OoxmlElement) -> Option<BibAuthor> {
    let first = find_bib_child_text(person, "First").unwrap_or_default();
    let middle = find_bib_child_text(person, "Middle").unwrap_or_default();
    let last = find_bib_child_text(person, "Last").unwrap_or_default();
    if first.is_empty() && middle.is_empty() && last.is_empty() {
        return None;
    }
    Some(BibAuthor {
        first,
        middle,
        last,
        corporate: None,
    })
}

fn parse_bib_authors(source_elem: &OoxmlElement) -> Vec<BibAuthor> {
    let mut authors = Vec::new();
    let Some(author_root) = source_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.namespace.as_str() == BIB_NS && c.local_name.as_ref() == "Author")
    else {
        return authors;
    };

    let mut stack = vec![author_root];
    while let Some(cur) = stack.pop() {
        if authors.len() >= MAX_BIB_AUTHORS {
            break;
        }
        if cur.namespace.as_str() == BIB_NS && cur.local_name.as_ref() == "Person" {
            if let Some(a) = parse_person_author(cur) {
                authors.push(a);
            }
            continue;
        }
        if cur.namespace.as_str() == BIB_NS && cur.local_name.as_ref() == "Corporate" {
            let corp = collect_elem_text(cur).trim().to_owned();
            if !corp.is_empty() {
                authors.push(BibAuthor {
                    first: String::new(),
                    middle: String::new(),
                    last: String::new(),
                    corporate: Some(corp),
                });
            }
            continue;
        }
        for ch in cur.children.iter().rev() {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
    authors
}

fn parse_access_date(source_elem: &OoxmlElement) -> String {
    if let Some(d) = find_bib_child_text(source_elem, "DateAccessed")
        .or_else(|| find_bib_child_text(source_elem, "AccessDate"))
        .filter(|s| !s.is_empty())
    {
        return d;
    }
    let y = find_bib_child_text(source_elem, "YearAccessed").unwrap_or_default();
    let m = find_bib_child_text(source_elem, "MonthAccessed").unwrap_or_default();
    let d = find_bib_child_text(source_elem, "DayAccessed").unwrap_or_default();
    let parts: Vec<&str> = [y.as_str(), m.as_str(), d.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    parts.join("-")
}

fn parse_bib_source_elem(elem: &OoxmlElement) -> Option<BibSource> {
    if elem.namespace.as_str() != BIB_NS || elem.local_name.as_ref() != "Source" {
        return None;
    }
    let tag = find_bib_child_text(elem, "Tag")?;
    if validate_bib_tag(&tag).is_err() {
        return None;
    }
    let source_type = find_bib_child_text(elem, "SourceType")
        .and_then(|s| BibSourceType::from_ooxml_str(&s))
        .unwrap_or(BibSourceType::Misc);
    let url = find_bib_child_text(elem, "URL")
        .and_then(|u| sanitize_hyperlink_url(&u))
        .unwrap_or_default();
    let src = BibSource {
        tag,
        source_type,
        title: find_bib_child_text(elem, "Title").unwrap_or_default(),
        authors: parse_bib_authors(elem),
        year: find_bib_child_text(elem, "Year").unwrap_or_default(),
        publisher: find_bib_child_text(elem, "Publisher").unwrap_or_default(),
        city: find_bib_child_text(elem, "City").unwrap_or_default(),
        journal_name: find_bib_child_text(elem, "JournalName").unwrap_or_default(),
        volume: find_bib_child_text(elem, "Volume").unwrap_or_default(),
        issue: find_bib_child_text(elem, "Issue").unwrap_or_default(),
        pages: find_bib_child_text(elem, "Pages").unwrap_or_default(),
        url,
        doi: find_bib_child_text(elem, "DOI").unwrap_or_default(),
        access_date: parse_access_date(elem),
    };
    src.validate().ok().map(|()| src)
}

fn find_bib_item_part_id(pkg: &OoxmlPackage) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_CUSTOM_XML
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
            && part.root.namespace.as_str() == BIB_NS
            && part.root.local_name.as_ref() == "Sources"
        {
            return Some(target.clone());
        }
    }
    None
}

/// Reads `<b:Sources>` in `BIB_NS` from `REL_TYPE_CUSTOM_XML` targets inside `pkg`.
#[must_use]
pub fn read_bibliography_from_package(pkg: &OoxmlPackage) -> BibliographyStore {
    let Some(item_id) = find_bib_item_part_id(pkg) else {
        return BibliographyStore::default();
    };
    let Some(part) = pkg.part(&item_id) else {
        return BibliographyStore::default();
    };
    let selected_style = parse_citation_style_attr(&part.root);
    let mut sources = BTreeMap::new();
    for child in &part.root.children {
        if sources.len() >= MAX_BIB_SOURCES {
            break;
        }
        if let Some(elem) = child.as_element()
            && let Some(src) = parse_bib_source_elem(elem)
        {
            sources.insert(src.tag.clone(), src);
        }
    }
    BibliographyStore {
        selected_style,
        sources,
    }
}

fn ns_elem(
    alloc: &mut NodeIdAllocator,
    prefix: &str,
    ns_uri: &str,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    bindings: Vec<NamespaceBinding>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    let (prefix_tag, custom_prefix) =
        PrefixTag::from_prefix((!prefix.is_empty()).then_some(prefix));
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag,
        namespace: XmlNamespace::from_uri(ns_uri),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn bib_text_elem(alloc: &mut NodeIdAllocator, local: &str, value: &str) -> OoxmlNode {
    let leaf = Arc::new(OoxmlText {
        id: alloc.alloc(),
        value: value.into(),
    });
    OoxmlNode::Element(ns_elem(
        alloc,
        "b",
        BIB_NS,
        local,
        Vec::new(),
        Vec::new(),
        vec![OoxmlNode::Text(leaf)],
    ))
}

fn push_opt_bib_field(
    children: &mut Vec<OoxmlNode>,
    alloc: &mut NodeIdAllocator,
    local: &str,
    value: &str,
) {
    if !value.is_empty() {
        children.push(bib_text_elem(alloc, local, value));
    }
}

fn build_bib_authors_node(authors: &[BibAuthor], alloc: &mut NodeIdAllocator) -> Option<OoxmlNode> {
    if authors.is_empty() {
        return None;
    }
    let mut role_children = Vec::new();
    let mut person_nodes = Vec::new();
    for author in authors {
        if let Some(corp) = author.corporate.as_deref().filter(|c| !c.trim().is_empty()) {
            role_children.push(bib_text_elem(alloc, "Corporate", corp.trim()));
        } else {
            let mut p_fields = Vec::with_capacity(3);
            push_opt_bib_field(&mut p_fields, alloc, "Last", author.last.trim());
            push_opt_bib_field(&mut p_fields, alloc, "First", author.first.trim());
            push_opt_bib_field(&mut p_fields, alloc, "Middle", author.middle.trim());
            if !p_fields.is_empty() {
                person_nodes.push(OoxmlNode::Element(ns_elem(
                    alloc,
                    "b",
                    BIB_NS,
                    "Person",
                    Vec::new(),
                    Vec::new(),
                    p_fields,
                )));
            }
        }
    }
    if !person_nodes.is_empty() {
        let name_list = OoxmlNode::Element(ns_elem(
            alloc,
            "b",
            BIB_NS,
            "NameList",
            Vec::new(),
            Vec::new(),
            person_nodes,
        ));
        role_children.insert(0, name_list);
    }
    if role_children.is_empty() {
        return None;
    }
    let inner_author = OoxmlNode::Element(ns_elem(
        alloc,
        "b",
        BIB_NS,
        "Author",
        Vec::new(),
        Vec::new(),
        role_children,
    ));
    Some(OoxmlNode::Element(ns_elem(
        alloc,
        "b",
        BIB_NS,
        "Author",
        Vec::new(),
        Vec::new(),
        vec![inner_author],
    )))
}

fn build_bib_source_node(src: &BibSource, alloc: &mut NodeIdAllocator) -> OoxmlNode {
    let mut ch = Vec::with_capacity(14);
    ch.push(bib_text_elem(alloc, "Tag", &src.tag));
    ch.push(bib_text_elem(
        alloc,
        "SourceType",
        src.source_type.as_ooxml_str(),
    ));
    push_opt_bib_field(&mut ch, alloc, "Title", &src.title);
    if let Some(authors_node) = build_bib_authors_node(&src.authors, alloc) {
        ch.push(authors_node);
    }
    push_opt_bib_field(&mut ch, alloc, "Year", &src.year);
    push_opt_bib_field(&mut ch, alloc, "Publisher", &src.publisher);
    push_opt_bib_field(&mut ch, alloc, "City", &src.city);
    push_opt_bib_field(&mut ch, alloc, "JournalName", &src.journal_name);
    push_opt_bib_field(&mut ch, alloc, "Volume", &src.volume);
    push_opt_bib_field(&mut ch, alloc, "Issue", &src.issue);
    push_opt_bib_field(&mut ch, alloc, "Pages", &src.pages);
    push_opt_bib_field(&mut ch, alloc, "URL", src.url.trim());
    push_opt_bib_field(&mut ch, alloc, "DOI", &src.doi);
    push_opt_bib_field(&mut ch, alloc, "DateAccessed", &src.access_date);
    OoxmlNode::Element(ns_elem(
        alloc,
        "b",
        BIB_NS,
        "Source",
        Vec::new(),
        Vec::new(),
        ch,
    ))
}

const fn style_xsl_token(style: CitationStyle) -> &'static str {
    match style {
        CitationStyle::Apa => r"\APA.XSL",
        CitationStyle::Mla => r"\MLA.XSL",
        CitationStyle::Chicago => r"\CHICAGO.XSL",
        CitationStyle::Ieee => r"\IEEE.XSL",
        CitationStyle::Harvard => r"\HARVARD.XSL",
        CitationStyle::Iso690 => r"\ISO690.XSL",
    }
}

fn build_bib_sources_part(part_id: PartId, store: &BibliographyStore) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let children: Vec<OoxmlNode> = store
        .sources
        .values()
        .map(|src| build_bib_source_node(src, &mut alloc))
        .collect();
    let root = ns_elem(
        &mut alloc,
        "b",
        BIB_NS,
        "Sources",
        vec![
            OoxmlAttribute::unprefixed("SelectedStyle", style_xsl_token(store.selected_style)),
            OoxmlAttribute::unprefixed("StyleName", store.selected_style.display_name()),
        ],
        vec![NamespaceBinding {
            prefix: "b".to_owned(),
            namespace: XmlNamespace::from_uri(BIB_NS),
        }],
        children,
    );
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_XML.to_owned(),
        root,
    }
}

fn build_bib_props_part(props_id: PartId, item_guid: &str) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let ds_ns = XmlNamespace::from_uri(DS_NS);
    let schema_ref = OoxmlNode::Element(ns_elem(
        &mut alloc,
        "ds",
        DS_NS,
        "schemaRef",
        vec![OoxmlAttribute::new(
            ds_ns.clone(),
            "uri",
            Some(Arc::from("ds")),
            BIB_NS,
        )],
        Vec::new(),
        Vec::new(),
    ));
    let schema_refs = OoxmlNode::Element(ns_elem(
        &mut alloc,
        "ds",
        DS_NS,
        "schemaRefs",
        Vec::new(),
        Vec::new(),
        vec![schema_ref],
    ));
    let root = ns_elem(
        &mut alloc,
        "ds",
        DS_NS,
        "datastoreItem",
        vec![OoxmlAttribute::new(
            ds_ns.clone(),
            "itemID",
            Some(Arc::from("ds")),
            item_guid,
        )],
        vec![NamespaceBinding {
            prefix: "ds".to_owned(),
            namespace: ds_ns,
        }],
        vec![schema_refs],
    );
    OoxmlPart {
        part_id: props_id,
        content_type: CONTENT_TYPE_CUSTOM_XML_PROPS.to_owned(),
        root,
    }
}

fn part_exists_ci(pkg: &OoxmlPackage, path: &str) -> bool {
    let key = part_name_key(path);
    pkg.parts().keys().any(|k| part_name_key(k.as_str()) == key)
        || pkg
            .raw_parts()
            .keys()
            .any(|k| part_name_key(k.as_str()) == key)
}

fn allocate_custom_xml_index(pkg: &OoxmlPackage) -> Result<u32, StoreError> {
    for idx in 1u32..10_000 {
        let item = format!("customXml/item{idx}.xml");
        let props = format!("customXml/itemProps{idx}.xml");
        let rels = format!("customXml/_rels/item{idx}.xml.rels");
        if !part_exists_ci(pkg, &item)
            && !part_exists_ci(pkg, &props)
            && !part_exists_ci(pkg, &rels)
        {
            return Ok(idx);
        }
    }
    Err(StoreError::InvalidArgs(
        "exhausted customXml part slots".to_owned(),
    ))
}

fn find_existing_props_for_item(pkg: &OoxmlPackage, item_id: &PartId) -> Option<PartId> {
    for rel in pkg.relationships().for_owner(Some(item_id)) {
        if rel.rel_type == REL_TYPE_CUSTOM_XML_PROPS
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    None
}

fn read_existing_item_guid(pkg: &OoxmlPackage, props_id: &PartId) -> Option<String> {
    let part = pkg.part(props_id)?;
    part.root
        .attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "itemID")
        .map(|a| a.value.as_ref().to_owned())
        .filter(|s| !s.trim().is_empty())
}

fn props_has_bib_schema(pkg: &OoxmlPackage, props_id: &PartId) -> bool {
    let Some(part) = pkg.part(props_id) else {
        return false;
    };
    let mut stack = vec![&part.root];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "schemaRef"
            && el
                .attributes
                .iter()
                .any(|a| a.local_name.as_ref() == "uri" && a.value.as_ref() == BIB_NS)
        {
            return true;
        }
        for ch in &el.children {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
    false
}

fn resolve_item_props_slot(
    pkg: &OoxmlPackage,
    item_id: &PartId,
) -> Result<(PartId, String, bool), StoreError> {
    if let Some(existing_props) = find_existing_props_for_item(pkg, item_id) {
        let guid = read_existing_item_guid(pkg, &existing_props)
            .unwrap_or_else(|| "{9B1C4E80-2D10-4F3A-B100-000000000001}".to_owned());
        return Ok((existing_props, guid, false));
    }
    let idx = allocate_custom_xml_index(pkg)?;
    let props_id = PartId::new(format!("customXml/itemProps{idx}.xml"))?;
    let guid = format!("{{9B1C4E80-2D10-4F3A-B100-{idx:012}}}");
    Ok((props_id, guid, true))
}

/// Writes `store` into `pkg`'s bibliography `customXml` part and returns all modified/created part IDs.
pub(crate) fn write_bibliography_to_package_with_parts(
    pkg: &mut OoxmlPackage,
    store: &BibliographyStore,
) -> Result<Vec<PartId>, StoreError> {
    if store.sources.len() > MAX_BIB_SOURCES {
        return Err(StoreError::InvalidArgs(format!(
            "bibliography sources exceed limit of {MAX_BIB_SOURCES}"
        )));
    }
    for src in store.sources.values() {
        src.validate()
            .map_err(|e| StoreError::InvalidArgs(e.to_string()))?;
    }

    let main_id = pkg.main_part_id().clone();
    let mut touched = Vec::new();
    let (item_id, props_id, item_guid, need_item_rel, need_props_rel) =
        if let Some(existing_item) = find_bib_item_part_id(pkg) {
            let (pid, guid, need_rel) = resolve_item_props_slot(pkg, &existing_item)?;
            (existing_item, pid, guid, false, need_rel)
        } else {
            let idx = allocate_custom_xml_index(pkg)?;
            let iid = PartId::new(format!("customXml/item{idx}.xml"))?;
            let pid = PartId::new(format!("customXml/itemProps{idx}.xml"))?;
            let guid = format!("{{9B1C4E80-2D10-4F3A-B100-{idx:012}}}");
            (iid, pid, guid, true, true)
        };

    let bib_part = build_bib_sources_part(item_id.clone(), store);
    ensure_part(pkg, bib_part)?;
    touched.push(item_id.clone());

    if need_props_rel || !props_has_bib_schema(pkg, &props_id) {
        let props_part = build_bib_props_part(props_id.clone(), &item_guid);
        ensure_part(pkg, props_part)?;
        touched.push(props_id.clone());
    }

    if need_item_rel {
        let rel_target = format!("../{}", item_id.as_str());
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_CUSTOM_XML,
            &rel_target,
            TargetMode::Internal,
        )?;
        if let Ok(main_rels) = rels_part_for(Some(&main_id)) {
            touched.push(main_rels);
        }
    }

    if need_props_rel {
        let file_name = props_id
            .as_str()
            .rsplit_once('/')
            .map_or(props_id.as_str(), |(_, f)| f);
        add_relationship(
            pkg,
            Some(&item_id),
            REL_TYPE_CUSTOM_XML_PROPS,
            file_name,
            TargetMode::Internal,
        )?;
        if let Ok(item_rels) = rels_part_for(Some(&item_id)) {
            touched.push(item_rels);
        }
    }

    Ok(touched)
}

/// Creates or updates `customXml/itemN.xml`, `itemPropsN.xml`, relationships, and content types.
pub fn write_bibliography_to_package(
    pkg: &mut OoxmlPackage,
    store: &BibliographyStore,
) -> Result<(), StoreError> {
    let _ = write_bibliography_to_package_with_parts(pkg, store)?;
    Ok(())
}

fn author_inline_name(author: &BibAuthor, uppercase_last: bool) -> String {
    if let Some(corp) = author.corporate.as_deref().map(str::trim)
        && !corp.is_empty()
    {
        return corp.to_owned();
    }
    let last = author.last.trim();
    if !last.is_empty() {
        return if uppercase_last {
            last.to_uppercase()
        } else {
            last.to_owned()
        };
    }
    let first = author.first.trim();
    if !first.is_empty() {
        return first.to_owned();
    }
    author.middle.trim().to_owned()
}

fn format_inline_authors(authors: &[BibAuthor], amp_for_two: bool, uppercase: bool) -> String {
    let names: Vec<String> = authors
        .iter()
        .map(|a| author_inline_name(a, uppercase))
        .filter(|s| !s.is_empty())
        .collect();
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        2 => {
            let joiner = if amp_for_two { " & " } else { " and " };
            format!("{}{joiner}{}", names[0], names[1])
        }
        _ => format!("{} et al.", names[0]),
    }
}

fn format_page_ref(pages: &str, with_prefix: bool) -> String {
    let p = pages.trim();
    if !with_prefix {
        return p.to_owned();
    }
    if p.contains(['-', '–', ',']) {
        format!("pp. {p}")
    } else {
        format!("p. {p}")
    }
}

fn wrap_parens(parts: &[String]) -> String {
    if parts.is_empty() {
        String::new()
    } else {
        format!("({})", parts.join(", "))
    }
}

fn format_inline_ieee(ieee_index: Option<usize>, pages: Option<&str>) -> String {
    let num = ieee_index.unwrap_or(1).max(1);
    match pages {
        Some(p) => format!("[{num}, {}]", format_page_ref(p, true)),
        None => format!("[{num}]"),
    }
}

fn format_inline_author_date(
    source: &BibSource,
    style: CitationStyle,
    pages: Option<&str>,
    suppress_author: bool,
    suppress_year: bool,
    suppress_title: bool,
) -> String {
    let amp_for_two = style == CitationStyle::Apa;
    let uppercase = style == CitationStyle::Iso690;
    let author_str = if suppress_author {
        String::new()
    } else {
        format_inline_authors(&source.authors, amp_for_two, uppercase)
    };
    let title_str = source.title.trim();
    let show_title = !suppress_title
        && !title_str.is_empty()
        && ((author_str.is_empty() && !suppress_author)
            || (suppress_author && (suppress_year || style == CitationStyle::Mla)));

    let lead = if !author_str.is_empty() {
        author_str
    } else if show_title {
        title_str.to_owned()
    } else {
        String::new()
    };

    if style == CitationStyle::Mla {
        let mut inner = lead;
        if inner.is_empty() && !suppress_year && !source.year.trim().is_empty() {
            inner = source.year.trim().to_owned();
        }
        if let Some(p) = pages {
            if inner.is_empty() {
                inner = format_page_ref(p, false);
            } else {
                inner.push(' ');
                inner.push_str(&format_page_ref(p, false));
            }
        }
        return if inner.is_empty() {
            String::new()
        } else {
            format!("({inner})")
        };
    }

    let year_val = if suppress_year {
        String::new()
    } else if !source.year.trim().is_empty() {
        source.year.trim().to_owned()
    } else if matches!(style, CitationStyle::Apa | CitationStyle::Harvard) && !lead.is_empty() {
        "n.d.".to_owned()
    } else {
        String::new()
    };

    if matches!(style, CitationStyle::Chicago | CitationStyle::Iso690) {
        let mut head = String::new();
        if !lead.is_empty() {
            head.push_str(&lead);
        }
        if !year_val.is_empty() {
            if !head.is_empty() {
                head.push(' ');
            }
            head.push_str(&year_val);
        }
        let mut parts = Vec::with_capacity(2);
        if !head.is_empty() {
            parts.push(head);
        }
        if let Some(p) = pages {
            parts.push(format_page_ref(p, style == CitationStyle::Iso690));
        }
        return wrap_parens(&parts);
    }

    let mut parts = Vec::with_capacity(3);
    if !lead.is_empty() {
        parts.push(lead);
    }
    if !year_val.is_empty() {
        parts.push(year_val);
    }
    if let Some(p) = pages {
        parts.push(format_page_ref(p, true));
    }
    wrap_parens(&parts)
}

/// Formats an inline citation display string for `source` under `style`.
#[must_use]
pub fn format_inline_citation(
    source: &BibSource,
    style: CitationStyle,
    ieee_index: Option<usize>,
    pages: Option<&str>,
    suppress_author: bool,
    suppress_year: bool,
    suppress_title: bool,
) -> String {
    let clean_pages = pages.map(str::trim).filter(|p| !p.is_empty());
    if style == CitationStyle::Ieee {
        return format_inline_ieee(ieee_index, clean_pages);
    }
    format_inline_author_date(
        source,
        style,
        clean_pages,
        suppress_author,
        suppress_year,
        suppress_title,
    )
}

fn initials_from(first: &str, middle: &str) -> String {
    let mut parts = Vec::new();
    for word in first
        .split_whitespace()
        .chain(middle.split_whitespace())
        .filter(|w| !w.is_empty())
    {
        if let Some(ch) = word.chars().next() {
            parts.push(format!("{}.", ch.to_uppercase()));
        }
    }
    parts.join(" ")
}

fn full_given_names(first: &str, middle: &str) -> String {
    [first.trim(), middle.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_single_bib_author(author: &BibAuthor, style: CitationStyle, is_first: bool) -> String {
    if let Some(corp) = author.corporate.as_deref().map(str::trim)
        && !corp.is_empty()
    {
        return corp.to_owned();
    }
    let last = author.last.trim();
    let given = full_given_names(&author.first, &author.middle);
    let inits = initials_from(&author.first, &author.middle);
    match style {
        CitationStyle::Apa | CitationStyle::Harvard => match (last.is_empty(), inits.is_empty()) {
            (false, false) => format!("{last}, {inits}"),
            (false, true) => last.to_owned(),
            (true, false) => inits,
            (true, true) => String::new(),
        },
        CitationStyle::Ieee => match (inits.is_empty(), last.is_empty()) {
            (false, false) => format!("{inits} {last}"),
            (false, true) => inits,
            (true, false) => last.to_owned(),
            (true, true) => String::new(),
        },
        CitationStyle::Iso690 => {
            let up_last = last.to_uppercase();
            match (up_last.is_empty(), given.is_empty()) {
                (false, false) => format!("{up_last}, {given}"),
                (false, true) => up_last,
                (true, false) => given,
                (true, true) => String::new(),
            }
        }
        CitationStyle::Mla | CitationStyle::Chicago => {
            if is_first {
                match (last.is_empty(), given.is_empty()) {
                    (false, false) => format!("{last}, {given}"),
                    (false, true) => last.to_owned(),
                    (true, false) => given,
                    (true, true) => String::new(),
                }
            } else {
                match (given.is_empty(), last.is_empty()) {
                    (false, false) => format!("{given} {last}"),
                    (false, true) => given,
                    (true, false) => last.to_owned(),
                    (true, true) => String::new(),
                }
            }
        }
    }
}

fn format_bib_author_list(authors: &[BibAuthor], style: CitationStyle) -> String {
    let formatted: Vec<String> = authors
        .iter()
        .enumerate()
        .map(|(i, a)| format_single_bib_author(a, style, i == 0))
        .filter(|s| !s.is_empty())
        .collect();
    let n = formatted.len();
    if n == 0 {
        return String::new();
    }
    if n == 1 {
        return formatted[0].clone();
    }
    if style == CitationStyle::Mla && n >= 3 {
        return format!("{}, et al.", formatted[0]);
    }
    if style == CitationStyle::Iso690 {
        return formatted.join("; ");
    }
    let last_sep = match style {
        CitationStyle::Apa => ", & ",
        _ => ", and ",
    };
    if n == 2 && style != CitationStyle::Apa {
        return format!("{} and {}", formatted[0], formatted[1]);
    }
    let head = formatted[..n - 1].join(", ");
    format!("{head}{last_sep}{}", formatted[n - 1])
}

fn format_doi_or_url(source: &BibSource) -> Option<String> {
    let doi = source.doi.trim();
    if !doi.is_empty() {
        return Some(if doi.starts_with("http") {
            doi.to_owned()
        } else {
            format!("https://doi.org/{doi}")
        });
    }
    let url = source.url.trim();
    (!url.is_empty()).then(|| url.to_owned())
}

fn ensure_trailing_dot(s: &mut String) {
    if !s.is_empty() && !s.ends_with(['.', '!', '?', '"']) {
        s.push('.');
    }
}

fn format_venue_apa(source: &BibSource) -> Option<String> {
    let journal = source.journal_name.trim();
    if !journal.is_empty() {
        let mut s = journal.to_owned();
        let vol = source.volume.trim();
        let iss = source.issue.trim();
        if !vol.is_empty() {
            s.push_str(", ");
            s.push_str(vol);
            if !iss.is_empty() {
                s.push('(');
                s.push_str(iss);
                s.push(')');
            }
        }
        let pages = source.pages.trim();
        if !pages.is_empty() {
            s.push_str(", ");
            s.push_str(pages);
        }
        s.push('.');
        return Some(s);
    }
    let pub_name = source.publisher.trim();
    (!pub_name.is_empty()).then(|| format!("{pub_name}."))
}

fn format_entry_apa_or_harvard(source: &BibSource, style: CitationStyle) -> String {
    let authors = format_bib_author_list(&source.authors, style);
    let year = if source.year.trim().is_empty() {
        "n.d."
    } else {
        source.year.trim()
    };
    let title = source.title.trim();
    let mut out = String::new();
    if !authors.is_empty() {
        out.push_str(&authors);
        out.push_str(&format!(" ({year})"));
        if style == CitationStyle::Apa {
            out.push('.');
        }
    } else if !title.is_empty() {
        out.push_str(title);
        out.push_str(&format!(" ({year})"));
        if style == CitationStyle::Apa {
            out.push('.');
        }
    } else {
        out.push_str(&format!("({year})"));
        if style == CitationStyle::Apa {
            out.push('.');
        }
    }
    if !authors.is_empty() && !title.is_empty() {
        out.push(' ');
        out.push_str(title);
        if let Some(desc) = source.source_type.medium_descriptor() {
            out.push_str(&format!(" [{desc}]"));
        }
        ensure_trailing_dot(&mut out);
    } else if authors.is_empty()
        && !title.is_empty()
        && let Some(desc) = source.source_type.medium_descriptor()
    {
        out.push_str(&format!(" [{desc}]."));
    }
    if style == CitationStyle::Harvard
        && !source.city.trim().is_empty()
        && source.journal_name.trim().is_empty()
    {
        let city = source.city.trim();
        let pub_name = source.publisher.trim();
        if !pub_name.is_empty() {
            out.push_str(&format!(" {city}: {pub_name}."));
        } else {
            out.push_str(&format!(" {city}."));
        }
    } else if let Some(venue) = format_venue_apa(source) {
        out.push(' ');
        out.push_str(&venue);
    }
    if style == CitationStyle::Harvard {
        let url = source.url.trim();
        if !url.is_empty() {
            out.push_str(&format!(" Available at: {url}"));
            if !source.access_date.trim().is_empty() {
                out.push_str(&format!(" (Accessed: {})", source.access_date.trim()));
            }
            out.push('.');
        }
    } else if let Some(link) = format_doi_or_url(source) {
        out.push(' ');
        out.push_str(&link);
    }
    out
}

fn format_entry_mla(source: &BibSource) -> String {
    let mut parts = Vec::new();
    let authors = format_bib_author_list(&source.authors, CitationStyle::Mla);
    if !authors.is_empty() {
        let mut a = authors;
        ensure_trailing_dot(&mut a);
        parts.push(a);
    }
    let title = source.title.trim();
    if !title.is_empty() {
        let is_article = source.source_type.is_quoted_title_work()
            || source.source_type == BibSourceType::InternetSite;
        if is_article {
            parts.push(format!("\"{title}.\""));
        } else {
            parts.push(format!("{title}."));
        }
    }
    if let Some(desc) = source.source_type.medium_descriptor() {
        parts.push(format!("{desc}."));
    }
    let mut pub_bits = Vec::new();
    if !source.journal_name.trim().is_empty() {
        pub_bits.push(source.journal_name.trim().to_owned());
    }
    if !source.volume.trim().is_empty() {
        pub_bits.push(format!("vol. {}", source.volume.trim()));
    }
    if !source.issue.trim().is_empty() {
        pub_bits.push(format!("no. {}", source.issue.trim()));
    }
    if !source.publisher.trim().is_empty() {
        pub_bits.push(source.publisher.trim().to_owned());
    }
    if !source.year.trim().is_empty() {
        pub_bits.push(source.year.trim().to_owned());
    }
    if !source.pages.trim().is_empty() {
        pub_bits.push(format!("pp. {}", source.pages.trim()));
    }
    if !pub_bits.is_empty() {
        parts.push(format!("{}.", pub_bits.join(", ")));
    }
    if let Some(link) = format_doi_or_url(source) {
        parts.push(format!("{link}."));
    }
    parts.join(" ")
}

fn format_entry_chicago(source: &BibSource) -> String {
    let mut parts = Vec::new();
    let authors = format_bib_author_list(&source.authors, CitationStyle::Chicago);
    if !authors.is_empty() {
        let mut a = authors;
        ensure_trailing_dot(&mut a);
        parts.push(a);
    }
    if !source.year.trim().is_empty() {
        parts.push(format!("{}.", source.year.trim()));
    }
    let title = source.title.trim();
    if !title.is_empty() {
        if source.source_type.is_quoted_title_work() {
            parts.push(format!("\"{title}.\""));
        } else {
            parts.push(format!("{title}."));
        }
    }
    if let Some(desc) = source.source_type.medium_descriptor() {
        parts.push(format!("{desc}."));
    }
    if !source.journal_name.trim().is_empty() {
        let mut j = source.journal_name.trim().to_owned();
        if !source.volume.trim().is_empty() {
            j.push(' ');
            j.push_str(source.volume.trim());
        }
        if !source.issue.trim().is_empty() {
            j.push_str(", no. ");
            j.push_str(source.issue.trim());
        }
        if !source.pages.trim().is_empty() {
            j.push_str(": ");
            j.push_str(source.pages.trim());
        }
        j.push('.');
        parts.push(j);
    } else if !source.publisher.trim().is_empty() {
        let pub_s = if !source.city.trim().is_empty() {
            format!("{}: {}.", source.city.trim(), source.publisher.trim())
        } else {
            format!("{}.", source.publisher.trim())
        };
        parts.push(pub_s);
    }
    if let Some(link) = format_doi_or_url(source) {
        parts.push(format!("{link}."));
    }
    parts.join(" ")
}

fn format_entry_ieee(source: &BibSource, ieee_index: Option<usize>) -> String {
    let prefix = ieee_index.map_or_else(String::new, |n| format!("[{n}] "));
    let mut segments = Vec::new();
    let authors = format_bib_author_list(&source.authors, CitationStyle::Ieee);
    if !authors.is_empty() {
        segments.push(authors);
    }
    let title = source.title.trim();
    if !title.is_empty() {
        if source.source_type.is_quoted_title_work() {
            segments.push(format!("\"{title},\""));
        } else {
            segments.push(format!("{title}."));
        }
    }
    if let Some(desc) = source.source_type.medium_descriptor() {
        segments.push(desc.to_owned());
    }
    if !source.journal_name.trim().is_empty() {
        segments.push(source.journal_name.trim().to_owned());
    }
    if !source.volume.trim().is_empty() {
        segments.push(format!("vol. {}", source.volume.trim()));
    }
    if !source.issue.trim().is_empty() {
        segments.push(format!("no. {}", source.issue.trim()));
    }
    if !source.pages.trim().is_empty() {
        segments.push(format!("pp. {}", source.pages.trim()));
    }
    if source.journal_name.trim().is_empty() && !source.publisher.trim().is_empty() {
        let pub_s = if !source.city.trim().is_empty() {
            format!("{}: {}", source.city.trim(), source.publisher.trim())
        } else {
            source.publisher.trim().to_owned()
        };
        segments.push(pub_s);
    }
    if !source.year.trim().is_empty() {
        segments.push(source.year.trim().to_owned());
    }
    let mut body = segments.join(", ");
    ensure_trailing_dot(&mut body);
    if !source.url.trim().is_empty() {
        body.push_str(&format!(" [Online]. Available: {}", source.url.trim()));
    } else if !source.doi.trim().is_empty() {
        body.push_str(&format!(" doi: {}.", source.doi.trim()));
    }
    format!("{prefix}{body}")
}

fn format_entry_iso690(source: &BibSource) -> String {
    let mut parts = Vec::new();
    let authors = format_bib_author_list(&source.authors, CitationStyle::Iso690);
    if !authors.is_empty() {
        parts.push(format!("{authors}."));
    }
    if !source.title.trim().is_empty() {
        if let Some(desc) = source.source_type.medium_descriptor() {
            parts.push(format!("{} [{desc}].", source.title.trim()));
        } else {
            parts.push(format!("{}.", source.title.trim()));
        }
    }
    if !source.journal_name.trim().is_empty() {
        parts.push(format!("{}.", source.journal_name.trim()));
    }
    if !source.city.trim().is_empty() && !source.publisher.trim().is_empty() {
        parts.push(format!(
            "{}: {}.",
            source.city.trim(),
            source.publisher.trim()
        ));
    } else if !source.publisher.trim().is_empty() {
        parts.push(format!("{}.", source.publisher.trim()));
    }
    if !source.year.trim().is_empty() {
        parts.push(format!("{}.", source.year.trim()));
    }
    if !source.pages.trim().is_empty() {
        parts.push(format!("pp. {}.", source.pages.trim()));
    }
    if !source.url.trim().is_empty() {
        parts.push(format!("Available from: {}.", source.url.trim()));
    }
    parts.join(" ")
}

/// Formats a reference-list entry for `source` under `style`.
#[must_use]
pub fn format_bibliography_entry(
    source: &BibSource,
    style: CitationStyle,
    ieee_index: Option<usize>,
) -> String {
    match style {
        CitationStyle::Apa | CitationStyle::Harvard => format_entry_apa_or_harvard(source, style),
        CitationStyle::Mla => format_entry_mla(source),
        CitationStyle::Chicago => format_entry_chicago(source),
        CitationStyle::Ieee => format_entry_ieee(source, ieee_index),
        CitationStyle::Iso690 => format_entry_iso690(source),
    }
}

fn author_sort_key(source: &BibSource) -> String {
    if let Some(first) = source.authors.first() {
        let name = author_inline_name(first, false);
        if !name.is_empty() {
            return name.to_lowercase();
        }
    }
    let title = source.title.trim();
    if !title.is_empty() {
        return title.to_lowercase();
    }
    source.tag.to_ascii_lowercase()
}

fn cmp_author_date(a: &BibSource, b: &BibSource) -> Ordering {
    author_sort_key(a)
        .cmp(&author_sort_key(b))
        .then_with(|| a.year.trim().cmp(b.year.trim()))
        .then_with(|| {
            a.title
                .trim()
                .to_lowercase()
                .cmp(&b.title.trim().to_lowercase())
        })
        .then_with(|| a.tag.cmp(&b.tag))
}

/// Sorts `sources` deterministically for bibliography compilation and assigns IEEE 1-based numbers.
#[must_use]
pub fn sort_bibliography_sources<'a>(
    sources: &[&'a BibSource],
    style: CitationStyle,
    cited_order: &[String],
) -> Vec<(Option<usize>, &'a BibSource)> {
    if style == CitationStyle::Ieee {
        let known_tags: BTreeSet<&str> = sources.iter().map(|s| s.tag.as_str()).collect();
        let mut rank_map: BTreeMap<&str, usize> = BTreeMap::new();
        for tag in cited_order {
            if known_tags.contains(tag.as_str()) && !rank_map.contains_key(tag.as_str()) {
                let next = rank_map.len() + 1;
                rank_map.insert(tag.as_str(), next);
            }
        }
        let mut items: Vec<(Option<usize>, &'a BibSource)> = sources
            .iter()
            .copied()
            .map(|src| (rank_map.get(src.tag.as_str()).copied(), src))
            .collect();
        items.sort_by(|(ra, sa), (rb, sb)| match (ra, rb) {
            (Some(ia), Some(ib)) => ia.cmp(ib),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => cmp_author_date(sa, sb),
        });
        return items;
    }

    let mut items: Vec<&'a BibSource> = sources.to_vec();
    items.sort_by(|a, b| cmp_author_date(a, b));
    items.into_iter().map(|s| (None, s)).collect()
}

#[cfg(test)]
mod tests;
