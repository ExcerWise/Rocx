use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// WordprocessingML main namespace (`w:`).
pub const WML_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
/// W3C XML namespace (`xml:`).
pub const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
/// W3C XMLNS namespace (`xmlns:`).
pub const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";
/// OOXML Markup Compatibility namespace (`mc:`).
pub const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
/// W3C XML Schema Instance namespace (`xsi:`).
pub const XSI_NS: &str = "http://www.w3.org/2001/XMLSchema-instance";
/// Word 2010 WordprocessingML extension namespace (`w14:`).
pub const W14_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
/// Word 2012 WordprocessingML extension namespace (`w15:`).
pub const W15_NS: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
/// DrawingML main namespace (`a:`).
pub const DRAWINGML_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
/// WordprocessingDrawing namespace (`wp:`).
pub const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
/// Word 2010 WordprocessingDrawing extension namespace (`wp14:`).
pub const WP14_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing";
/// DrawingML Picture namespace (`pic:`).
pub const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
/// Office Document Relationships namespace (`r:`).
pub const RELS_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// WordprocessingShape namespace (`wps:`).
pub const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
/// Vector Markup Language namespace (`v:`).
pub const VML_NS: &str = "urn:schemas-microsoft-com:vml";
/// Office Math Markup Language namespace (`m:`).
pub const OMML_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
/// OPC package relationships namespace.
pub const OPC_RELS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
/// OPC content types namespace.
pub const OPC_CONTENT_TYPES_NS: &str =
    "http://schemas.openxmlformats.org/package/2006/content-types";
/// Office 2019 decorative image extension namespace (`adec:`).
pub const ADEC_NS: &str = "http://schemas.microsoft.com/office/drawing/2017/decorative";
/// OPC core properties namespace (`cp:`).
pub const CP_NS: &str = "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";
/// Dublin Core elements namespace (`dc:`).
pub const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
/// Dublin Core terms namespace (`dcterms:`).
pub const DCTERMS_NS: &str = "http://purl.org/dc/terms/";
/// Dublin Core DCMI type vocabulary namespace (`dcmitype:`).
pub const DCMITYPE_NS: &str = "http://purl.org/dc/dcmitype/";
/// OOXML extended application properties namespace (`docProps/app.xml`).
pub const APP_PROPS_NS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties";
/// OOXML custom properties namespace (`docProps/custom.xml`).
pub const CUSTOM_PROPS_NS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties";
/// OOXML property variant types namespace (`vt:`).
pub const VT_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes";
/// OOXML bibliography sources namespace (`b:`, `customXml/item*.xml`).
pub const BIB_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/bibliography";
/// OOXML custom XML data store properties namespace (`ds:`).
pub const DS_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/customXml";
/// DrawingML diagram (SmartArt) namespace (`dgm:`).
pub const DGM_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
/// Office 2008 DrawingML diagram extension namespace (`dsp:`).
pub const DSP_NS: &str = "http://schemas.microsoft.com/office/drawing/2008/diagram";
/// Microsoft Office OLE/VML companion namespace (`o:`).
pub const OLE_OFFICE_NS: &str = "urn:schemas-microsoft-com:office:office";
/// DrawingML `a:ext/@uri` GUID for lossless Rocx non-destructive image adjustment metadata.
pub const ROCX_IMAGE_ADJUST_EXT_URI: &str = "{8F4E6C1A-9E3B-4A7C-9D1E-5B2A7F8C1018}";
/// DrawingML `a:ext/@uri` GUID for lossless Rocx barcode/QR code metadata.
pub const ROCX_BARCODE_EXT_URI: &str = "{9C3D1B2E-7A4F-4E91-8D2B-4A6C9E0F1802}";
/// DrawingML `a:ext/@uri` GUID for lossless Rocx embedded audio/video/online media metadata.
pub const ROCX_MEDIA_EXT_URI: &str = "{A7E4B91C-3D28-4F61-9B50-8E1C72A4D309}";
/// Microsoft Office WordprocessingML Extensions namespace (`wne:`, `word/customizations.xml`).
pub const WNE_NS: &str = "http://schemas.microsoft.com/office/word/2006/wordml";
/// Word 2010 WordprocessingGroup namespace (`wpg:`).
pub const WPG_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
/// Word 2010 WordprocessingCanvas namespace (`wpc:`).
pub const WPC_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";
/// Word 2012 WordprocessingDrawing extension namespace (`wp15:`).
pub const WP15_NS: &str = "http://schemas.microsoft.com/office/word/2012/wordprocessingDrawing";
/// Word 2015 Symbol Extension namespace (`w16se:`).
pub const W16SE_NS: &str = "http://schemas.microsoft.com/office/word/2015/wordml/symex";
/// Word 2016 Comment ID extension namespace (`w16cid:`).
pub const W16CID_NS: &str = "http://schemas.microsoft.com/office/word/2016/wordml/cid";
/// Word 2018 WordprocessingML extension namespace (`w16:`).
pub const W16_NS: &str = "http://schemas.microsoft.com/office/word/2018/wordml";
/// Word 2018 Comments Extensible namespace (`w16cex:`).
pub const W16CEX_NS: &str = "http://schemas.microsoft.com/office/word/2018/wordml/cex";
/// Word 2020 SDT Data Hash namespace (`w16sdtdh:`).
pub const W16SDTDH_NS: &str = "http://schemas.microsoft.com/office/word/2020/wordml/sdtdatahash";
/// Word 2023 Document Update namespace (`w16du:`).
pub const W16DU_NS: &str = "http://schemas.microsoft.com/office/word/2023/wordml/word16du";
/// DrawingML Chart namespace (`c:`).
pub const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
/// DrawingML Chart Drawing namespace (`cdr:`).
pub const CHART_DRAWING_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chartDrawing";
/// DrawingML Locked Canvas namespace (`lc:`).
pub const LOCKED_CANVAS_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/lockedCanvas";
/// Office 2010 Chart extension namespace (`c14:`).
pub const C14_NS: &str = "http://schemas.microsoft.com/office/drawing/2007/8/2/chart";
/// Office 2013 Chart extension namespace (`c15:`).
pub const C15_NS: &str = "http://schemas.microsoft.com/office/drawing/2012/chart";
/// Office 2016 Chart extension namespace (`c16r2:`).
pub const C16R2_NS: &str = "http://schemas.microsoft.com/office/drawing/2015/06/chart";
/// Office 2014 ChartEx namespace (`cx:`).
pub const CX_NS: &str = "http://schemas.microsoft.com/office/drawing/2014/chartex";
/// Office 2016 ChartEx capability namespace (`cx1:`).
pub const CX1_NS: &str = "http://schemas.microsoft.com/office/drawing/2015/9/8/chartex";
/// Office 2016 ChartEx capability namespace (`cx2:`).
pub const CX2_NS: &str = "http://schemas.microsoft.com/office/drawing/2015/10/21/chartex";
/// Office 2016 ChartEx capability namespace (`cx3:`).
pub const CX3_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/5/9/chartex";
/// Office 2016 SVG DrawingML extension namespace (`asvg:`).
pub const ASVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";
/// Office 2010 DrawingML extension namespace (`a14:`).
pub const A14_NS: &str = "http://schemas.microsoft.com/office/drawing/2010/main";
/// Office 2014 DrawingML extension namespace (`a16:`).
pub const A16_NS: &str = "http://schemas.microsoft.com/office/drawing/2014/main";
/// VML WordprocessingML companion namespace (`w10:`).
pub const VML_WORD_NS: &str = "urn:schemas-microsoft-com:office:word";
/// OOXML Office Document shared types namespace.
pub const SHARED_TYPES_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/sharedTypes";
/// Rocx custom OOXML extension namespace URI for non-ECMA attributes/elements.
pub const ROCX_EXT_NS: &str = "https://github.com/Hefaistos68/rocx";

/// Compact XML namespace identifier interned across all standard OOXML URIs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum XmlNamespace {
    /// No namespace (`""`).
    #[default]
    None,
    /// WordprocessingML (`WML_NS`).
    Wml,
    /// W3C XML (`XML_NS`).
    Xml,
    /// W3C XMLNS (`XMLNS_NS`).
    Xmlns,
    /// Markup Compatibility (`MC_NS`).
    Mc,
    /// XML Schema Instance (`XSI_NS`).
    Xsi,
    /// Word 2010 extension (`W14_NS`).
    W14,
    /// Word 2012 extension (`W15_NS`).
    W15,
    /// WordprocessingML Extensions (`WNE_NS`).
    Wne,
    /// DrawingML main (`DRAWINGML_NS`).
    DrawingMl,
    /// WordprocessingDrawing (`WP_NS`).
    Wp,
    /// DrawingML Picture (`PIC_NS`).
    Pic,
    /// Office Document Relationships (`RELS_NS`).
    Rels,
    /// WordprocessingShape (`WPS_NS`).
    Wps,
    /// VML (`VML_NS`).
    Vml,
    /// Office Math (`OMML_NS`).
    Omml,
    /// OPC Relationships (`OPC_RELS_NS`).
    OpcRels,
    /// OPC Content Types (`OPC_CONTENT_TYPES_NS`).
    OpcContentTypes,
    /// Unrecognized or custom namespace URI shared via `Arc<Box<str>>` (thin pointer so enum stays `<= 16` bytes).
    Other(Arc<Box<str>>),
}

/// OOXML conformance profile of a package (ISO/IEC 29500 Transitional vs. Strict).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum OoxmlConformance {
    /// ECMA-376 / ISO/IEC 29500 Transitional (`schemas.openxmlformats.org/wordprocessingml/2006/main`).
    #[default]
    Transitional,
    /// ISO/IEC 29500 Strict (`purl.oclc.org/ooxml/wordprocessingml/main`, `w:document/@conformance="strict"`).
    Strict,
}

/// Strict OOXML (`purl.oclc.org/ooxml/...`) prefix for ISO/IEC 29500 Strict namespaces.
pub const STRICT_OOXML_NS_PREFIX: &str = "http://purl.oclc.org/ooxml/";

/// Strict OOXML (ISO/IEC 29500 Strict) namespace URIs and their Transitional equivalents.
///
/// Strict packages normalize onto the canonical Transitional `XmlNamespace` tree model on load
/// while tracking their original [`OoxmlConformance`] for lossless Strict or downgraded
/// Transitional export.
pub const STRICT_TO_TRANSITIONAL_NS: &[(&str, &str)] = &[
    ("http://purl.oclc.org/ooxml/wordprocessingml/main", WML_NS),
    (
        "http://purl.oclc.org/ooxml/officeDocument/relationships",
        RELS_NS,
    ),
    ("http://purl.oclc.org/ooxml/officeDocument/math", OMML_NS),
    ("http://purl.oclc.org/ooxml/drawingml/main", DRAWINGML_NS),
    (
        "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing",
        WP_NS,
    ),
    ("http://purl.oclc.org/ooxml/drawingml/picture", PIC_NS),
    ("http://purl.oclc.org/ooxml/drawingml/diagram", DGM_NS),
    (
        "http://purl.oclc.org/ooxml/drawingml/chart",
        CHART_NS,
    ),
    (
        "http://purl.oclc.org/ooxml/drawingml/chartDrawing",
        CHART_DRAWING_NS,
    ),
    (
        "http://purl.oclc.org/ooxml/drawingml/lockedCanvas",
        LOCKED_CANVAS_NS,
    ),
    (
        "http://purl.oclc.org/ooxml/officeDocument/extendedProperties",
        APP_PROPS_NS,
    ),
    (
        "http://purl.oclc.org/ooxml/officeDocument/customProperties",
        CUSTOM_PROPS_NS,
    ),
    (
        "http://purl.oclc.org/ooxml/officeDocument/docPropsVTypes",
        VT_NS,
    ),
    (
        "http://purl.oclc.org/ooxml/officeDocument/bibliography",
        BIB_NS,
    ),
    ("http://purl.oclc.org/ooxml/officeDocument/customXml", DS_NS),
    (
        "http://purl.oclc.org/ooxml/officeDocument/sharedTypes",
        SHARED_TYPES_NS,
    ),
    (
        "http://purl.oclc.org/ooxml/schemaLibrary/main",
        "http://schemas.openxmlformats.org/schemaLibrary/2006/main",
    ),
];

/// Transitional OOXML namespace URIs mapped to their ISO/IEC 29500 Strict equivalents.
pub const TRANSITIONAL_TO_STRICT_NS: &[(&str, &str)] = &[
    (WML_NS, "http://purl.oclc.org/ooxml/wordprocessingml/main"),
    (
        RELS_NS,
        "http://purl.oclc.org/ooxml/officeDocument/relationships",
    ),
    (OMML_NS, "http://purl.oclc.org/ooxml/officeDocument/math"),
    (DRAWINGML_NS, "http://purl.oclc.org/ooxml/drawingml/main"),
    (
        WP_NS,
        "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing",
    ),
    (PIC_NS, "http://purl.oclc.org/ooxml/drawingml/picture"),
    (DGM_NS, "http://purl.oclc.org/ooxml/drawingml/diagram"),
    (CHART_NS, "http://purl.oclc.org/ooxml/drawingml/chart"),
    (
        CHART_DRAWING_NS,
        "http://purl.oclc.org/ooxml/drawingml/chartDrawing",
    ),
    (
        LOCKED_CANVAS_NS,
        "http://purl.oclc.org/ooxml/drawingml/lockedCanvas",
    ),
    (
        APP_PROPS_NS,
        "http://purl.oclc.org/ooxml/officeDocument/extendedProperties",
    ),
    (
        CUSTOM_PROPS_NS,
        "http://purl.oclc.org/ooxml/officeDocument/customProperties",
    ),
    (
        VT_NS,
        "http://purl.oclc.org/ooxml/officeDocument/docPropsVTypes",
    ),
    (
        BIB_NS,
        "http://purl.oclc.org/ooxml/officeDocument/bibliography",
    ),
    (DS_NS, "http://purl.oclc.org/ooxml/officeDocument/customXml"),
    (
        SHARED_TYPES_NS,
        "http://purl.oclc.org/ooxml/officeDocument/sharedTypes",
    ),
    (
        "http://schemas.openxmlformats.org/schemaLibrary/2006/main",
        "http://purl.oclc.org/ooxml/schemaLibrary/main",
    ),
];

/// Returns the Transitional namespace URI for a Strict OOXML namespace URI, if `uri` is one.
#[must_use]
pub fn transitional_namespace_uri(uri: &str) -> Option<&'static str> {
    STRICT_TO_TRANSITIONAL_NS
        .iter()
        .find(|(strict, _)| *strict == uri)
        .map(|(_, transitional)| *transitional)
}

/// Returns the Strict OOXML namespace URI for a Transitional namespace URI, if `uri` is one.
#[must_use]
pub fn strict_namespace_uri(uri: &str) -> Option<&'static str> {
    TRANSITIONAL_TO_STRICT_NS
        .iter()
        .find(|(transitional, _)| *transitional == uri)
        .map(|(_, strict)| *strict)
}

/// Returns `true` when `uri` is a Strict OOXML namespace URI (`http://purl.oclc.org/ooxml/...`).
#[must_use]
pub fn is_strict_namespace_uri(uri: &str) -> bool {
    transitional_namespace_uri(uri).is_some() || uri.starts_with(STRICT_OOXML_NS_PREFIX)
}

/// Maps `uri` to the URI corresponding to `conformance`, returning `uri` unchanged if unmapped.
#[must_use]
pub fn namespace_uri_for_conformance(uri: &str, conformance: OoxmlConformance) -> &str {
    match conformance {
        OoxmlConformance::Transitional => transitional_namespace_uri(uri).unwrap_or(uri),
        OoxmlConformance::Strict => strict_namespace_uri(uri).unwrap_or(uri),
    }
}

impl XmlNamespace {
    /// Resolves a namespace URI into a compact `XmlNamespace`, interning standard OOXML URIs.
    ///
    /// Strict OOXML namespace URIs resolve to their Transitional equivalents.
    #[must_use]
    pub fn from_uri(uri: &str) -> Self {
        let uri = transitional_namespace_uri(uri).unwrap_or(uri);
        match uri {
            "" => Self::None,
            WML_NS => Self::Wml,
            XML_NS => Self::Xml,
            XMLNS_NS => Self::Xmlns,
            MC_NS => Self::Mc,
            XSI_NS => Self::Xsi,
            W14_NS => Self::W14,
            W15_NS => Self::W15,
            WNE_NS => Self::Wne,
            DRAWINGML_NS => Self::DrawingMl,
            WP_NS => Self::Wp,
            PIC_NS => Self::Pic,
            RELS_NS => Self::Rels,
            WPS_NS => Self::Wps,
            VML_NS => Self::Vml,
            OMML_NS => Self::Omml,
            OPC_RELS_NS => Self::OpcRels,
            OPC_CONTENT_TYPES_NS => Self::OpcContentTypes,
            other => Self::Other(Arc::new(other.into())),
        }
    }

    /// Returns the namespace URI string slice (`""` when [`XmlNamespace::None`]).
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::None => "",
            Self::Wml => WML_NS,
            Self::Xml => XML_NS,
            Self::Xmlns => XMLNS_NS,
            Self::Mc => MC_NS,
            Self::Xsi => XSI_NS,
            Self::W14 => W14_NS,
            Self::W15 => W15_NS,
            Self::Wne => WNE_NS,
            Self::DrawingMl => DRAWINGML_NS,
            Self::Wp => WP_NS,
            Self::Pic => PIC_NS,
            Self::Rels => RELS_NS,
            Self::Wps => WPS_NS,
            Self::Vml => VML_NS,
            Self::Omml => OMML_NS,
            Self::OpcRels => OPC_RELS_NS,
            Self::OpcContentTypes => OPC_CONTENT_TYPES_NS,
            Self::Other(uri) => uri.as_ref(),
        }
    }
}

impl fmt::Display for XmlNamespace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for XmlNamespace {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for XmlNamespace {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let uri = String::deserialize(deserializer)?;
        Ok(Self::from_uri(&uri))
    }
}

/// One-byte XML namespace prefix tag for common OOXML prefixes.
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
pub enum PrefixTag {
    /// Unprefixed name.
    #[default]
    None = 0,
    /// `w`
    W = 1,
    /// `r`
    R = 2,
    /// `a`
    A = 3,
    /// `wp`
    Wp = 4,
    /// `pic`
    Pic = 5,
    /// `mc`
    Mc = 6,
    /// `xsi`
    Xsi = 7,
    /// `w14`
    W14 = 8,
    /// `w15`
    W15 = 9,
    /// `m`
    M = 10,
    /// `v`
    V = 11,
    /// `wps`
    Wps = 12,
    /// `ct`
    Ct = 13,
    /// `xml`
    Xml = 14,
    /// `xmlns`
    Xmlns = 15,
    /// `wne`
    Wne = 16,
    /// Any other prefix; caller stores the `Option<Arc<str>>` returned by [`PrefixTag::from_prefix`].
    Custom = 255,
}

impl PrefixTag {
    /// Classifies an optional XML prefix string into a 1-byte tag plus optional custom string.
    #[must_use]
    pub fn from_prefix(prefix: Option<&str>) -> (Self, Option<Arc<str>>) {
        match prefix {
            None | Some("") => (Self::None, None),
            Some("w") => (Self::W, None),
            Some("r") => (Self::R, None),
            Some("a") => (Self::A, None),
            Some("wp") => (Self::Wp, None),
            Some("pic") => (Self::Pic, None),
            Some("mc") => (Self::Mc, None),
            Some("xsi") => (Self::Xsi, None),
            Some("w14") => (Self::W14, None),
            Some("w15") => (Self::W15, None),
            Some("m") => (Self::M, None),
            Some("v") => (Self::V, None),
            Some("wps") => (Self::Wps, None),
            Some("ct") => (Self::Ct, None),
            Some("xml") => (Self::Xml, None),
            Some("xmlns") => (Self::Xmlns, None),
            Some("wne") => (Self::Wne, None),
            Some(other) => (Self::Custom, Some(Arc::from(other))),
        }
    }

    /// Returns the static prefix string for built-in tags, or `None` for `None` / `Custom`.
    #[must_use]
    pub const fn as_str(self) -> Option<&'static str> {
        match self {
            Self::None | Self::Custom => None,
            Self::W => Some("w"),
            Self::R => Some("r"),
            Self::A => Some("a"),
            Self::Wp => Some("wp"),
            Self::Pic => Some("pic"),
            Self::Mc => Some("mc"),
            Self::Xsi => Some("xsi"),
            Self::W14 => Some("w14"),
            Self::W15 => Some("w15"),
            Self::M => Some("m"),
            Self::V => Some("v"),
            Self::Wps => Some("wps"),
            Self::Ct => Some("ct"),
            Self::Xml => Some("xml"),
            Self::Xmlns => Some("xmlns"),
            Self::Wne => Some("wne"),
        }
    }
}

/// ECMA-376 §17.3.1.26 `CT_PPr` child sequence.
pub const CT_PPR_SEQUENCE: &[&str] = &[
    "pStyle",
    "keepNext",
    "keepLines",
    "pageBreakBefore",
    "framePr",
    "widowControl",
    "numPr",
    "suppressLineNumbers",
    "pBdr",
    "shd",
    "tabs",
    "suppressAutoHyphens",
    "kinsoku",
    "wordWrap",
    "overflowPunct",
    "topLinePunct",
    "autoSpaceDE",
    "autoSpaceDN",
    "bidi",
    "adjustRightInd",
    "snapToGrid",
    "spacing",
    "ind",
    "contextualSpacing",
    "mirrorIndents",
    "suppressOverlap",
    "jc",
    "textDirection",
    "textAlignment",
    "textboxTightWrap",
    "outlineLvl",
    "divId",
    "cnfStyle",
    "rPr",
    "sectPr",
    "pPrChange",
];

/// ECMA-376 §17.3.2.28 `CT_RPr` / `CT_ParaRPr` child sequence.
pub const CT_RPR_SEQUENCE: &[&str] = &[
    "ins",
    "del",
    "moveFrom",
    "moveTo",
    "rStyle",
    "rFonts",
    "b",
    "bCs",
    "i",
    "iCs",
    "caps",
    "smallCaps",
    "strike",
    "dstrike",
    "outline",
    "shadow",
    "emboss",
    "imprint",
    "noProof",
    "snapToGrid",
    "vanish",
    "webHidden",
    "color",
    "spacing",
    "w",
    "kern",
    "position",
    "sz",
    "szCs",
    "highlight",
    "u",
    "effect",
    "bdr",
    "shd",
    "fitText",
    "vertAlign",
    "rtl",
    "cs",
    "em",
    "lang",
    "eastAsianLayout",
    "specVanish",
    "oMath",
    "rPrChange",
];

/// ECMA-376 §17.4.78 `CT_TblPrBase` + `tblPrChange` child sequence.
pub const CT_TBLPR_SEQUENCE: &[&str] = &[
    "tblStyle",
    "tblpPr",
    "tblOverlap",
    "bidiVisual",
    "tblStyleRowBandSize",
    "tblStyleColBandSize",
    "tblW",
    "jc",
    "tblCellSpacing",
    "tblInd",
    "tblBorders",
    "shd",
    "tblLayout",
    "tblCellMar",
    "tblLook",
    "tblCaption",
    "tblDescription",
    "tblPrChange",
];

/// ECMA-376 §17.4.61 `CT_TblPrExBase` + `tblPrExChange` child sequence.
pub const CT_TBLPREX_SEQUENCE: &[&str] = &[
    "tblW",
    "jc",
    "tblCellSpacing",
    "tblInd",
    "tblBorders",
    "shd",
    "tblLayout",
    "tblCellMar",
    "tblLook",
    "tblPrExChange",
];

/// ECMA-376 §17.4.80 `CT_TrPrBase` + trailing `ins`/`del`/`trPrChange` sequence.
pub const CT_TRPR_SEQUENCE: &[&str] = &[
    "cnfStyle",
    "divId",
    "gridBefore",
    "gridAfter",
    "wBefore",
    "wAfter",
    "cantSplit",
    "trHeight",
    "tblHeader",
    "tblCellSpacing",
    "jc",
    "hidden",
    "ins",
    "del",
    "trPrChange",
];

/// ECMA-376 §17.4.68 `CT_TcPrBase` + cell markup/`tcPrChange` child sequence.
pub const CT_TCPR_SEQUENCE: &[&str] = &[
    "cnfStyle",
    "tcW",
    "gridSpan",
    "hMerge",
    "vMerge",
    "tcBorders",
    "shd",
    "noWrap",
    "tcMar",
    "textDirection",
    "tcFitText",
    "vAlign",
    "hideMark",
    "headers",
    "cellIns",
    "cellDel",
    "cellMerge",
    "tcPrChange",
];

/// ECMA-376 §17.15.1.78 `CT_Settings` child element sequence.
pub const CT_SETTINGS_SEQUENCE: &[&str] = &[
    "writeProtection",
    "view",
    "zoom",
    "removePersonalInformation",
    "removeDateAndTime",
    "doNotDisplayPageBoundaries",
    "displayBackgroundShape",
    "printPostScriptOverText",
    "printFractionalCharacterWidth",
    "printFormsData",
    "embedTrueTypeFonts",
    "embedSystemFonts",
    "saveSubsetFonts",
    "saveFormsData",
    "mirrorMargins",
    "alignBordersAndEdges",
    "bordersDoNotSurroundHeader",
    "bordersDoNotSurroundFooter",
    "gutterAtTop",
    "hideSpellingErrors",
    "hideGrammaticalErrors",
    "activeWritingStyle",
    "proofState",
    "formsDesign",
    "attachedTemplate",
    "linkStyles",
    "stylePaneFormatFilter",
    "stylePaneSortMethod",
    "documentType",
    "mailMerge",
    "revisionView",
    "trackRevisions",
    "doNotTrackMoves",
    "doNotTrackFormatting",
    "documentProtection",
    "autoFormatOverride",
    "styleLockTheme",
    "styleLockQFSet",
    "defaultTabStop",
    "autoHyphenation",
    "consecutiveHyphenLimit",
    "hyphenationZone",
    "doNotHyphenateCaps",
    "showEnvelope",
    "summaryLength",
    "clickAndTypeStyle",
    "defaultTableStyle",
    "evenAndOddHeaders",
    "bookFoldRevPrinting",
    "bookFoldPrinting",
    "bookFoldPrintingSheets",
    "drawingGridHorizontalSpacing",
    "drawingGridVerticalSpacing",
    "displayHorizontalDrawingGridEvery",
    "displayVerticalDrawingGridEvery",
    "doNotUseMarginsForDrawingGridOrigin",
    "drawingGridHorizontalOrigin",
    "drawingGridVerticalOrigin",
    "doNotShadeFormData",
    "punctuationKerning",
    "characterSpacingControl",
    "printTwoPagesPerSheet",
    "printBodyTextBeforeHeader",
    "printColorsBlack",
    "noLineBreaksAfter",
    "noLineBreaksBefore",
    "savePreviewPicture",
    "doNotValidateAgainstSchema",
    "saveInvalidXml",
    "ignoreMixedContent",
    "alwaysShowPlaceholderText",
    "doNotUnderlineInvalidXml",
    "useXSLTWhenSaving",
    "saveThroughXslt",
    "showXMLTags",
    "alwaysMergeEmptyNamespace",
    "updateStylesOnOpen",
    "hdrShapeDefaults",
    "footnotePr",
    "endnotePr",
    "compat",
    "docVars",
    "rsids",
    "mathPr",
    "uiCompat97To2003",
    "attachedSchema",
    "themeFontLang",
    "clrSchemeMapping",
    "doNotIncludeSubdocsInStats",
    "doNotAutoCompressPictures",
    "forceUpgrade",
    "captions",
    "readModeInkLockDown",
    "smartTagType",
    "schemaLibrary",
    "shapeDefaults",
    "doNotEmbedSmartTags",
    "decimalSymbol",
    "listSeparator",
];

/// ECMA-376 §17.3.1.19 `CT_NumPr` child element sequence.
pub const CT_NUMPR_SEQUENCE: &[&str] = &["ilvl", "numId", "numberingChange", "ins"];

/// ECMA-376 §17.4.49 `CT_TblGrid` child element sequence.
pub const CT_TBLGRID_SEQUENCE: &[&str] = &["gridCol", "tblGridChange"];

/// ECMA-376 §17.7.4.18 `CT_Styles` child element sequence.
pub const CT_STYLES_SEQUENCE: &[&str] = &["docDefaults", "latentStyles", "style"];

/// ECMA-376 §17.7.4.17 `CT_Style` child element sequence.
pub const CT_STYLE_SEQUENCE: &[&str] = &[
    "name",
    "aliases",
    "basedOn",
    "next",
    "link",
    "autoRedefine",
    "hidden",
    "uiPriority",
    "semiHidden",
    "unhideWhenUsed",
    "qFormat",
    "locked",
    "personal",
    "personalCompose",
    "personalReply",
    "rsid",
    "pPr",
    "rPr",
    "tblPr",
    "trPr",
    "tcPr",
    "tblStylePr",
];

/// ECMA-376 §17.7.6.6 `CT_TblStylePr` child element sequence.
pub const CT_TBLSTYLEPR_SEQUENCE: &[&str] = &["pPr", "rPr", "tblPr", "trPr", "tcPr"];

/// ECMA-376 §17.3.3.28 `CT_RubyPr` child element sequence.
pub const CT_RUBYPR_SEQUENCE: &[&str] = &["rubyAlign", "hps", "hpsRaise", "hpsBaseText", "lid"];

/// ECMA-376 §17.4.43 `CT_TblCellMar` / `CT_TcMar` child element sequence.
pub const CT_CELL_MAR_SEQUENCE: &[&str] = &["top", "left", "start", "bottom", "right", "end"];

/// ECMA-376 §17.4.40 `CT_TblBorders` child element sequence.
pub const CT_TBL_BORDERS_SEQUENCE: &[&str] = &[
    "top", "left", "start", "bottom", "right", "end", "insideH", "insideV",
];

/// ECMA-376 §17.4.66 `CT_TcBorders` child element sequence.
pub const CT_TC_BORDERS_SEQUENCE: &[&str] = &[
    "top", "left", "start", "bottom", "right", "end", "insideH", "insideV", "tl2br", "tr2bl",
];

/// Returns the ECMA-376 schema sequence slice for a WordprocessingML property container.
#[must_use]
pub fn property_container_sequence(container_local: &str) -> Option<&'static [&'static str]> {
    match container_local {
        "pPr" => Some(CT_PPR_SEQUENCE),
        "rPr" => Some(CT_RPR_SEQUENCE),
        "tblPr" => Some(CT_TBLPR_SEQUENCE),
        "tblPrEx" => Some(CT_TBLPREX_SEQUENCE),
        "trPr" => Some(CT_TRPR_SEQUENCE),
        "tcPr" => Some(CT_TCPR_SEQUENCE),
        "numPr" => Some(CT_NUMPR_SEQUENCE),
        "tblGrid" => Some(CT_TBLGRID_SEQUENCE),
        "tblCellMar" | "tcMar" => Some(CT_CELL_MAR_SEQUENCE),
        "tblBorders" => Some(CT_TBL_BORDERS_SEQUENCE),
        "tcBorders" => Some(CT_TC_BORDERS_SEQUENCE),
        "styles" => Some(CT_STYLES_SEQUENCE),
        "style" => Some(CT_STYLE_SEQUENCE),
        "tblStylePr" => Some(CT_TBLSTYLEPR_SEQUENCE),
        "rubyPr" => Some(CT_RUBYPR_SEQUENCE),
        _ => None,
    }
}

/// `[MS-DOCX]` Word 2010 `w14:` run-property text-effect & typography extension child sequence,
/// ordered deterministically after standard `w:` `CT_RPr` children and strictly before `w:rPrChange`.
pub const W14_RPR_TYPOGRAPHY_SEQUENCE: &[&str] = &[
    "glow",
    "shadow",
    "reflection",
    "textOutline",
    "textFill",
    "scene3d",
    "props3d",
    "ligatures",
    "numForm",
    "numSpacing",
    "stylisticSets",
    "cntxtAlts",
];

/// Returns the ECMA-376 child rank inside `container_local`, plus deterministic ranks for
/// modeled `w14:` typography children inside `rPr`, or `None` for unmodeled containers/children.
#[must_use]
pub fn property_order_rank(
    container_local: &str,
    child_ns: &XmlNamespace,
    child_local: &str,
) -> Option<usize> {
    if container_local == "rPr" && *child_ns == XmlNamespace::W14 {
        let w14_pos = W14_RPR_TYPOGRAPHY_SEQUENCE
            .iter()
            .position(|&name| name == child_local)?;
        let rpr_change_pos = CT_RPR_SEQUENCE.len().saturating_sub(1);
        return Some(rpr_change_pos + w14_pos);
    }
    if *child_ns != XmlNamespace::Wml {
        return None;
    }
    let seq = property_container_sequence(container_local)?;
    let pos = seq.iter().position(|&name| name == child_local)?;
    if container_local == "rPr" && child_local == "rPrChange" {
        return Some(pos + W14_RPR_TYPOGRAPHY_SEQUENCE.len());
    }
    Some(pos)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{
        DRAWINGML_NS, MC_NS, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, PIC_NS, PrefixTag,
        RELS_NS, ROCX_EXT_NS, VML_NS, W14_NS, W14_RPR_TYPOGRAPHY_SEQUENCE, W15_NS, WML_NS, WP_NS,
        WPS_NS, XML_NS, XMLNS_NS, XSI_NS, XmlNamespace, property_order_rank,
    };

    #[test]
    fn resolves_standard_namespaces_and_prefixes() {
        for uri in [
            WML_NS,
            XML_NS,
            XMLNS_NS,
            MC_NS,
            XSI_NS,
            W14_NS,
            W15_NS,
            DRAWINGML_NS,
            WP_NS,
            PIC_NS,
            RELS_NS,
            WPS_NS,
            VML_NS,
            OMML_NS,
            OPC_RELS_NS,
            OPC_CONTENT_TYPES_NS,
        ] {
            let ns = XmlNamespace::from_uri(uri);
            assert_eq!(ns.as_str(), uri);
            assert_eq!(ns.to_string(), uri);
        }

        assert_eq!(XmlNamespace::from_uri(""), XmlNamespace::None);
        assert_eq!(XmlNamespace::from_uri("").as_str(), "");
        let custom = XmlNamespace::from_uri("urn:example:custom");
        assert_eq!(custom.as_str(), "urn:example:custom");

        assert_eq!(PrefixTag::from_prefix(None), (PrefixTag::None, None));
        assert_eq!(PrefixTag::from_prefix(Some("")), (PrefixTag::None, None));
        assert_eq!(PrefixTag::from_prefix(Some("w")), (PrefixTag::W, None));
        assert_eq!(PrefixTag::W.as_str(), Some("w"));
        assert_eq!(PrefixTag::None.as_str(), None);
        assert_eq!(PrefixTag::Custom.as_str(), None);
        assert_eq!(
            PrefixTag::from_prefix(Some("custom")),
            (PrefixTag::Custom, Some(Arc::from("custom")))
        );

        let json = serde_json::to_string(&custom).expect("serialize");
        let back: XmlNamespace = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, custom);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn xml_namespace_and_prefix_tag_stay_within_size_budget() {
        assert!(std::mem::size_of::<XmlNamespace>() <= 16);
        assert_eq!(std::mem::size_of::<PrefixTag>(), 1);
    }

    #[test]
    fn resolves_ecma376_property_order_ranks() {
        assert!(
            property_order_rank("pPr", &XmlNamespace::Wml, "pStyle")
                < property_order_rank("pPr", &XmlNamespace::Wml, "jc")
        );
        assert!(
            property_order_rank("pPr", &XmlNamespace::Wml, "rPr")
                < property_order_rank("pPr", &XmlNamespace::Wml, "sectPr")
        );
        assert!(
            property_order_rank("pPr", &XmlNamespace::Wml, "sectPr")
                < property_order_rank("pPr", &XmlNamespace::Wml, "pPrChange")
        );
        assert!(
            property_order_rank("rPr", &XmlNamespace::Wml, "ins")
                < property_order_rank("rPr", &XmlNamespace::Wml, "b")
        );
        assert!(
            property_order_rank("rPr", &XmlNamespace::Wml, "oMath")
                < property_order_rank("rPr", &XmlNamespace::Wml, "rPrChange")
        );
        // Unmodeled non-WML extensions stay unranked (`None`).
        assert_eq!(
            property_order_rank("rPr", &XmlNamespace::W15, "unknownExt"),
            None
        );
        assert_eq!(
            property_order_rank("rPr", &XmlNamespace::W14, "unmodeled"),
            None
        );
        assert_eq!(
            property_order_rank("unknown", &XmlNamespace::Wml, "b"),
            None
        );

        assert_eq!(ROCX_EXT_NS, "https://github.com/Hefaistos68/rocx");
        let omath_rank = property_order_rank("rPr", &XmlNamespace::Wml, "oMath").unwrap();
        let rpr_change_rank = property_order_rank("rPr", &XmlNamespace::Wml, "rPrChange").unwrap();
        let w14_ranks: Vec<usize> = W14_RPR_TYPOGRAPHY_SEQUENCE
            .iter()
            .map(|name| property_order_rank("rPr", &XmlNamespace::W14, name).unwrap())
            .collect();
        assert_eq!(w14_ranks.len(), 12);
        assert!(w14_ranks.windows(2).all(|w| w[0] < w[1]));
        assert!(omath_rank < w14_ranks[0]);
        assert!(w14_ranks[w14_ranks.len() - 1] < rpr_change_rank);
        assert!(
            property_order_rank("rPr", &XmlNamespace::W14, "textOutline").unwrap()
                < property_order_rank("rPr", &XmlNamespace::W14, "ligatures").unwrap()
        );

        for container in ["tblCellMar", "tcMar", "tblBorders", "tcBorders"] {
            assert!(
                property_order_rank(container, &XmlNamespace::Wml, "top").unwrap()
                    < property_order_rank(container, &XmlNamespace::Wml, "left").unwrap()
            );
            assert!(
                property_order_rank(container, &XmlNamespace::Wml, "start").unwrap()
                    < property_order_rank(container, &XmlNamespace::Wml, "bottom").unwrap()
            );
            assert!(
                property_order_rank(container, &XmlNamespace::Wml, "right").unwrap()
                    < property_order_rank(container, &XmlNamespace::Wml, "end").unwrap()
            );
        }
        assert!(
            property_order_rank("tblBorders", &XmlNamespace::Wml, "insideH").unwrap()
                < property_order_rank("tblBorders", &XmlNamespace::Wml, "insideV").unwrap()
        );
        assert!(
            property_order_rank("tcBorders", &XmlNamespace::Wml, "tl2br").unwrap()
                < property_order_rank("tcBorders", &XmlNamespace::Wml, "tr2bl").unwrap()
        );
    }

    #[test]
    fn maps_strict_ooxml_namespaces_to_transitional() {
        use super::transitional_namespace_uri;

        assert_eq!(
            transitional_namespace_uri("http://purl.oclc.org/ooxml/wordprocessingml/main"),
            Some(WML_NS)
        );
        assert_eq!(
            XmlNamespace::from_uri("http://purl.oclc.org/ooxml/wordprocessingml/main"),
            XmlNamespace::Wml
        );
        assert_eq!(
            XmlNamespace::from_uri("http://purl.oclc.org/ooxml/officeDocument/relationships"),
            XmlNamespace::Rels
        );
        assert_eq!(
            XmlNamespace::from_uri("http://purl.oclc.org/ooxml/officeDocument/math"),
            XmlNamespace::Omml
        );
        assert_eq!(
            XmlNamespace::from_uri("http://purl.oclc.org/ooxml/drawingml/main"),
            XmlNamespace::DrawingMl
        );
        assert_eq!(
            XmlNamespace::from_uri("http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing"),
            XmlNamespace::Wp
        );
        assert_eq!(
            XmlNamespace::from_uri("http://purl.oclc.org/ooxml/drawingml/picture"),
            XmlNamespace::Pic
        );
        assert_eq!(
            XmlNamespace::from_uri("http://purl.oclc.org/ooxml/drawingml/diagram"),
            XmlNamespace::from_uri(super::DGM_NS)
        );
        assert_eq!(
            XmlNamespace::from_uri("http://purl.oclc.org/ooxml/officeDocument/extendedProperties"),
            XmlNamespace::from_uri(super::APP_PROPS_NS)
        );
        assert_eq!(
            XmlNamespace::from_uri("http://purl.oclc.org/ooxml/officeDocument/bibliography"),
            XmlNamespace::from_uri(super::BIB_NS)
        );
        assert_eq!(
            XmlNamespace::from_uri("http://purl.oclc.org/ooxml/officeDocument/customXml"),
            XmlNamespace::from_uri(super::DS_NS)
        );
        assert_eq!(transitional_namespace_uri(WML_NS), None);
        assert_eq!(transitional_namespace_uri("urn:example:custom"), None);
    }

    #[test]
    fn maps_transitional_namespaces_to_strict_and_detects_strict_uris() {
        use super::{
            MC_NS, OoxmlConformance, STRICT_TO_TRANSITIONAL_NS, TRANSITIONAL_TO_STRICT_NS,
            is_strict_namespace_uri, namespace_uri_for_conformance, strict_namespace_uri,
            transitional_namespace_uri,
        };

        assert_eq!(
            STRICT_TO_TRANSITIONAL_NS.len(),
            TRANSITIONAL_TO_STRICT_NS.len()
        );
        for &(strict, transitional) in STRICT_TO_TRANSITIONAL_NS {
            assert_eq!(transitional_namespace_uri(strict), Some(transitional));
            assert_eq!(strict_namespace_uri(transitional), Some(strict));
            assert!(is_strict_namespace_uri(strict));
            assert!(!is_strict_namespace_uri(transitional));
            assert_eq!(
                namespace_uri_for_conformance(transitional, OoxmlConformance::Strict),
                strict
            );
            assert_eq!(
                namespace_uri_for_conformance(strict, OoxmlConformance::Transitional),
                transitional
            );
        }

        // Part 3 MCE and MS extensions keep identical URIs across Strict and Transitional.
        assert_eq!(strict_namespace_uri(MC_NS), None);
        assert_eq!(
            namespace_uri_for_conformance(MC_NS, OoxmlConformance::Strict),
            MC_NS
        );
        assert_eq!(
            namespace_uri_for_conformance(W14_NS, OoxmlConformance::Strict),
            W14_NS
        );
        assert!(is_strict_namespace_uri(
            "http://purl.oclc.org/ooxml/spreadsheetml/main"
        ));
        assert!(!is_strict_namespace_uri("urn:example:custom"));
        assert_eq!(OoxmlConformance::default(), OoxmlConformance::Transitional);
    }
}
