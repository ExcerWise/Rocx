use std::sync::Arc;

use rocx_contracts::{NodeId, PartId};
use serde::{Deserialize, Serialize};

use crate::namespaces::{PrefixTag, XmlNamespace};
use crate::xml::NamespaceBinding;

/// Canonical classification of an OOXML element node (100 typed kinds plus `Generic`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeKind {
    // Core document, story, paragraph, run, hyperlink, bookmarks (13)
    /// `w:document` root element.
    Document = 0,
    /// `w:body` main story container.
    Body = 1,
    /// `w:p` paragraph block.
    Paragraph = 2,
    /// `w:r` text run.
    Run = 3,
    /// `w:rPr` run character properties.
    RunProperties = 4,
    /// `w:t` run text element.
    Text = 5,
    /// `w:pPr` paragraph properties.
    ParagraphProperties = 6,
    /// `w:tab` run tab atom.
    Tab = 7,
    /// `w:br` or `w:cr` run break atom.
    HardBreak = 8,
    /// `w:hyperlink` inline hyperlink wrapper.
    Hyperlink = 9,
    /// `w:bookmarkStart` point anchor.
    BookmarkStart = 10,
    /// `w:bookmarkEnd` closing point anchor.
    BookmarkEnd = 11,
    /// `w:delText` deleted run text element.
    DeletedText = 12,

    // Fields (3)
    /// `w:fldChar` complex field delimiter.
    FldChar = 13,
    /// `w:instrText` field instruction text.
    InstrText = 14,
    /// `w:fldSimple` simple field wrapper.
    FldSimple = 15,

    // Notes (7)
    /// `w:footnotes` part root.
    Footnotes = 16,
    /// `w:endnotes` part root.
    Endnotes = 17,
    /// `w:footnote` or `w:endnote`.
    Note = 18,
    /// `w:footnoteReference` or `w:endnoteReference`.
    NoteReference = 19,
    /// `w:footnoteRef` or `w:endnoteRef`.
    NoteRef = 20,
    /// `w:separator` note separator mark.
    Separator = 21,
    /// `w:continuationSeparator` note continuation mark.
    ContinuationSeparator = 22,

    // Tables (5)
    /// `w:tbl` table block.
    Table = 23,
    /// `w:tr` table row.
    TableRow = 24,
    /// `w:tc` table cell.
    TableCell = 25,
    /// `w:tblGrid` table column grid.
    TableGrid = 26,
    /// `w:tblPr` table properties.
    TableProperties = 27,

    // Revisions and comments (13)
    /// Content-position `w:ins`.
    RevisionInsert = 28,
    /// Content-position `w:del`.
    RevisionDelete = 29,
    /// Content-position `w:moveFrom`.
    RevisionMoveFrom = 30,
    /// Content-position `w:moveTo`.
    RevisionMoveTo = 31,
    /// `w:moveFromRangeStart` marker.
    MoveFromRangeStart = 32,
    /// `w:moveFromRangeEnd` marker.
    MoveFromRangeEnd = 33,
    /// `w:moveToRangeStart` marker.
    MoveToRangeStart = 34,
    /// `w:moveToRangeEnd` marker.
    MoveToRangeEnd = 35,
    /// `w:commentRangeStart` marker.
    CommentRangeStart = 36,
    /// `w:commentRangeEnd` marker.
    CommentRangeEnd = 37,
    /// `w:commentReference` marker.
    CommentReference = 38,
    /// `w:comments` part root.
    Comments = 39,
    /// `w:comment` entry.
    Comment = 40,

    // Content controls / SDTs (18)
    /// `w:sdt` structured document tag.
    ContentControl = 41,
    /// `w:sdtPr` inside `w:sdt`.
    ContentControlProperties = 42,
    /// `w:sdtEndPr` inside `w:sdt`.
    ContentControlEndProperties = 43,
    /// `w:sdtContent` inside `w:sdt`.
    ContentControlContent = 44,
    /// `w:dropDownList` SDT type.
    ContentControlDropDownList = 45,
    /// `w:comboBox` SDT type.
    ContentControlComboBox = 46,
    /// `w:listItem` inside dropdown/combobox.
    ContentControlListItem = 47,
    /// `w:date` SDT type.
    ContentControlDate = 48,
    /// `w:dateFormat` inside `w:date`.
    ContentControlDateFormat = 49,
    /// `w:lid` inside `w:date`.
    ContentControlLid = 50,
    /// `w:storeMappedDataAs` inside `w:date`.
    ContentControlStoreMappedDataAs = 51,
    /// `w:calendar` inside `w:date`.
    ContentControlCalendar = 52,
    /// `w:text` SDT type.
    ContentControlText = 53,
    /// `w:dataBinding` SDT property.
    ContentControlDataBinding = 54,
    /// `w14:checkbox` SDT extension.
    ContentControlCheckbox = 55,
    /// `w14:checked` inside `w14:checkbox`.
    ContentControlChecked = 56,
    /// `w14:checkedState` inside `w14:checkbox`.
    ContentControlCheckedState = 57,
    /// `w14:uncheckedState` inside `w14:checkbox`.
    ContentControlUncheckedState = 58,

    // Drawings and pictures (34)
    /// `w:drawing` under `w:r`.
    Drawing = 59,
    /// `wp:inline` under `w:drawing`.
    InlineDrawing = 60,
    /// `wp:anchor` under `w:drawing`.
    AnchoredDrawing = 61,
    /// `wp:extent`.
    DrawingExtent = 62,
    /// `wp:effectExtent`.
    DrawingEffectExtent = 63,
    /// `wp:docPr`.
    DrawingDocPr = 64,
    /// `wp:cNvGraphicFramePr`.
    DrawingGraphicFramePr = 65,
    /// `a:graphic`.
    DrawingGraphic = 66,
    /// `a:graphicData`.
    DrawingGraphicData = 67,
    /// `wp:simplePos`.
    DrawingSimplePos = 68,
    /// `wp:positionH`.
    DrawingPositionH = 69,
    /// `wp:positionV`.
    DrawingPositionV = 70,
    /// `wp:align`.
    DrawingPositionAlign = 71,
    /// `wp:posOffset`.
    DrawingPositionOffset = 72,
    /// `wp:wrapNone`.
    DrawingWrapNone = 73,
    /// `wp:wrapSquare`.
    DrawingWrapSquare = 74,
    /// `wp:wrapTight`.
    DrawingWrapTight = 75,
    /// `wp:wrapThrough`.
    DrawingWrapThrough = 76,
    /// `wp:wrapTopAndBottom`.
    DrawingWrapTopBottom = 77,
    /// `wp:wrapPolygon`.
    DrawingWrapPolygon = 78,
    /// `wp:start` inside `wp:wrapPolygon`.
    DrawingWrapPolygonStart = 79,
    /// `wp:lineTo` inside `wp:wrapPolygon`.
    DrawingWrapPolygonLineTo = 80,
    /// `pic:pic` inside picture `a:graphicData`.
    Picture = 81,
    /// `pic:nvPicPr`.
    PictureNvPicPr = 82,
    /// `pic:blipFill`.
    PictureBlipFill = 83,
    /// `a:blip`.
    PictureBlip = 84,
    /// `a:srcRect`.
    PictureSrcRect = 85,
    /// `a:stretch`.
    PictureStretch = 86,
    /// `a:tile`.
    PictureTile = 87,
    /// `pic:spPr`.
    PictureShapeProperties = 88,
    /// `a:xfrm`.
    PictureTransform = 89,
    /// `a:off`.
    PictureTransformOffset = 90,
    /// `a:ext`.
    PictureTransformExtent = 91,
    /// `a:prstGeom`.
    PicturePresetGeometry = 92,
    /// `w:subDoc` master-document subdocument reference.
    SubDoc = 93,
    /// `w:object` embedded OLE object or ActiveX control container inside `w:r`.
    EmbeddedObject = 94,
    /// `w:picture` SDT property type under `w:sdtPr`.
    ContentControlPicture = 95,
    /// `w:ruby` East Asian phonetic guide container inside `w:r`.
    Ruby = 96,
    /// `w:rubyPr` phonetic guide properties inside `w:ruby`.
    RubyProperties = 97,
    /// `w:rt` phonetic guide annotation text container inside `w:ruby`.
    RubyText = 98,
    /// `w:rubyBase` phonetic guide base text container inside `w:ruby`.
    RubyBase = 99,

    // Lossless fallback catch-all (1)
    /// Unmodeled or demoted OOXML element preserved losslessly.
    Generic = 100,
}

impl NodeKind {
    /// All 100 typed OOXML element kinds (excluding `Generic`).
    pub const ALL_TYPED: [Self; 100] = [
        Self::Document,
        Self::Body,
        Self::Paragraph,
        Self::Run,
        Self::RunProperties,
        Self::Text,
        Self::ParagraphProperties,
        Self::Tab,
        Self::HardBreak,
        Self::Hyperlink,
        Self::BookmarkStart,
        Self::BookmarkEnd,
        Self::DeletedText,
        Self::FldChar,
        Self::InstrText,
        Self::FldSimple,
        Self::Footnotes,
        Self::Endnotes,
        Self::Note,
        Self::NoteReference,
        Self::NoteRef,
        Self::Separator,
        Self::ContinuationSeparator,
        Self::Table,
        Self::TableRow,
        Self::TableCell,
        Self::TableGrid,
        Self::TableProperties,
        Self::RevisionInsert,
        Self::RevisionDelete,
        Self::RevisionMoveFrom,
        Self::RevisionMoveTo,
        Self::MoveFromRangeStart,
        Self::MoveFromRangeEnd,
        Self::MoveToRangeStart,
        Self::MoveToRangeEnd,
        Self::CommentRangeStart,
        Self::CommentRangeEnd,
        Self::CommentReference,
        Self::Comments,
        Self::Comment,
        Self::ContentControl,
        Self::ContentControlProperties,
        Self::ContentControlEndProperties,
        Self::ContentControlContent,
        Self::ContentControlDropDownList,
        Self::ContentControlComboBox,
        Self::ContentControlListItem,
        Self::ContentControlDate,
        Self::ContentControlDateFormat,
        Self::ContentControlLid,
        Self::ContentControlStoreMappedDataAs,
        Self::ContentControlCalendar,
        Self::ContentControlText,
        Self::ContentControlDataBinding,
        Self::ContentControlCheckbox,
        Self::ContentControlChecked,
        Self::ContentControlCheckedState,
        Self::ContentControlUncheckedState,
        Self::Drawing,
        Self::InlineDrawing,
        Self::AnchoredDrawing,
        Self::DrawingExtent,
        Self::DrawingEffectExtent,
        Self::DrawingDocPr,
        Self::DrawingGraphicFramePr,
        Self::DrawingGraphic,
        Self::DrawingGraphicData,
        Self::DrawingSimplePos,
        Self::DrawingPositionH,
        Self::DrawingPositionV,
        Self::DrawingPositionAlign,
        Self::DrawingPositionOffset,
        Self::DrawingWrapNone,
        Self::DrawingWrapSquare,
        Self::DrawingWrapTight,
        Self::DrawingWrapThrough,
        Self::DrawingWrapTopBottom,
        Self::DrawingWrapPolygon,
        Self::DrawingWrapPolygonStart,
        Self::DrawingWrapPolygonLineTo,
        Self::Picture,
        Self::PictureNvPicPr,
        Self::PictureBlipFill,
        Self::PictureBlip,
        Self::PictureSrcRect,
        Self::PictureStretch,
        Self::PictureTile,
        Self::PictureShapeProperties,
        Self::PictureTransform,
        Self::PictureTransformOffset,
        Self::PictureTransformExtent,
        Self::PicturePresetGeometry,
        Self::SubDoc,
        Self::EmbeddedObject,
        Self::ContentControlPicture,
        Self::Ruby,
        Self::RubyProperties,
        Self::RubyText,
        Self::RubyBase,
    ];

    /// Returns `true` when `self` is one of the 34 drawing/picture kinds.
    #[must_use]
    pub const fn is_drawing_kind(self) -> bool {
        matches!(
            self,
            Self::Drawing
                | Self::InlineDrawing
                | Self::AnchoredDrawing
                | Self::DrawingExtent
                | Self::DrawingEffectExtent
                | Self::DrawingDocPr
                | Self::DrawingGraphicFramePr
                | Self::DrawingGraphic
                | Self::DrawingGraphicData
                | Self::DrawingSimplePos
                | Self::DrawingPositionH
                | Self::DrawingPositionV
                | Self::DrawingPositionAlign
                | Self::DrawingPositionOffset
                | Self::DrawingWrapNone
                | Self::DrawingWrapSquare
                | Self::DrawingWrapTight
                | Self::DrawingWrapThrough
                | Self::DrawingWrapTopBottom
                | Self::DrawingWrapPolygon
                | Self::DrawingWrapPolygonStart
                | Self::DrawingWrapPolygonLineTo
                | Self::Picture
                | Self::PictureNvPicPr
                | Self::PictureBlipFill
                | Self::PictureBlip
                | Self::PictureSrcRect
                | Self::PictureStretch
                | Self::PictureTile
                | Self::PictureShapeProperties
                | Self::PictureTransform
                | Self::PictureTransformOffset
                | Self::PictureTransformExtent
                | Self::PicturePresetGeometry
        )
    }

    /// Returns `true` for the four content-position revision wrapper kinds.
    #[must_use]
    pub const fn is_content_revision_kind(self) -> bool {
        matches!(
            self,
            Self::RevisionInsert
                | Self::RevisionDelete
                | Self::RevisionMoveFrom
                | Self::RevisionMoveTo
        )
    }

    /// Returns `true` for empty move-range and comment-range boundary markers.
    #[must_use]
    pub const fn is_range_marker_kind(self) -> bool {
        matches!(
            self,
            Self::MoveFromRangeStart
                | Self::MoveFromRangeEnd
                | Self::MoveToRangeStart
                | Self::MoveToRangeEnd
                | Self::CommentRangeStart
                | Self::CommentRangeEnd
        )
    }

    /// Returns `true` when this node kind may sit anywhere a `Generic` child is admitted.
    #[must_use]
    pub const fn is_preserved_child(self) -> bool {
        matches!(
            self,
            Self::Generic
                | Self::BookmarkStart
                | Self::BookmarkEnd
                | Self::Hyperlink
                | Self::ContentControl
        ) || self.is_range_marker_kind()
    }

    /// Returns `true` when `w:val` is permitted on this typed node kind.
    #[must_use]
    pub const fn allows_wml_val(self) -> bool {
        matches!(
            self,
            Self::ContentControlDateFormat
                | Self::ContentControlLid
                | Self::ContentControlStoreMappedDataAs
                | Self::ContentControlCalendar
                | Self::Paragraph
                | Self::Run
                | Self::Text
                | Self::DeletedText
                | Self::Hyperlink
                | Self::Table
                | Self::TableRow
                | Self::TableCell
        )
    }

    /// Returns `true` when `(namespace, local_name)` matches the canonical schema name of `self`.
    #[must_use]
    pub fn matches_element_name(self, namespace: &XmlNamespace, local_name: &str) -> bool {
        let Some((expected_ns, expected_local)) = self.canonical_name() else {
            return true;
        };
        if *namespace != expected_ns {
            return false;
        }
        match self {
            Self::HardBreak => local_name == "br" || local_name == "cr",
            Self::Note => local_name == "footnote" || local_name == "endnote",
            Self::NoteReference => {
                local_name == "footnoteReference" || local_name == "endnoteReference"
            }
            Self::NoteRef => local_name == "footnoteRef" || local_name == "endnoteRef",
            _ => local_name == expected_local,
        }
    }

    /// Returns the primary `(XmlNamespace, local_name)` pair for typed kinds, or `None` for `Generic`.
    #[must_use]
    pub const fn canonical_name(self) -> Option<(XmlNamespace, &'static str)> {
        match self {
            Self::Document => Some((XmlNamespace::Wml, "document")),
            Self::Body => Some((XmlNamespace::Wml, "body")),
            Self::Paragraph => Some((XmlNamespace::Wml, "p")),
            Self::Run => Some((XmlNamespace::Wml, "r")),
            Self::RunProperties => Some((XmlNamespace::Wml, "rPr")),
            Self::Text => Some((XmlNamespace::Wml, "t")),
            Self::ParagraphProperties => Some((XmlNamespace::Wml, "pPr")),
            Self::Tab => Some((XmlNamespace::Wml, "tab")),
            Self::HardBreak => Some((XmlNamespace::Wml, "br")),
            Self::Hyperlink => Some((XmlNamespace::Wml, "hyperlink")),
            Self::BookmarkStart => Some((XmlNamespace::Wml, "bookmarkStart")),
            Self::BookmarkEnd => Some((XmlNamespace::Wml, "bookmarkEnd")),
            Self::DeletedText => Some((XmlNamespace::Wml, "delText")),
            Self::FldChar => Some((XmlNamespace::Wml, "fldChar")),
            Self::InstrText => Some((XmlNamespace::Wml, "instrText")),
            Self::FldSimple => Some((XmlNamespace::Wml, "fldSimple")),
            Self::Footnotes => Some((XmlNamespace::Wml, "footnotes")),
            Self::Endnotes => Some((XmlNamespace::Wml, "endnotes")),
            Self::Note => Some((XmlNamespace::Wml, "footnote")),
            Self::NoteReference => Some((XmlNamespace::Wml, "footnoteReference")),
            Self::NoteRef => Some((XmlNamespace::Wml, "footnoteRef")),
            Self::Separator => Some((XmlNamespace::Wml, "separator")),
            Self::ContinuationSeparator => Some((XmlNamespace::Wml, "continuationSeparator")),
            Self::Table => Some((XmlNamespace::Wml, "tbl")),
            Self::TableRow => Some((XmlNamespace::Wml, "tr")),
            Self::TableCell => Some((XmlNamespace::Wml, "tc")),
            Self::TableGrid => Some((XmlNamespace::Wml, "tblGrid")),
            Self::TableProperties => Some((XmlNamespace::Wml, "tblPr")),
            Self::RevisionInsert => Some((XmlNamespace::Wml, "ins")),
            Self::RevisionDelete => Some((XmlNamespace::Wml, "del")),
            Self::RevisionMoveFrom => Some((XmlNamespace::Wml, "moveFrom")),
            Self::RevisionMoveTo => Some((XmlNamespace::Wml, "moveTo")),
            Self::MoveFromRangeStart => Some((XmlNamespace::Wml, "moveFromRangeStart")),
            Self::MoveFromRangeEnd => Some((XmlNamespace::Wml, "moveFromRangeEnd")),
            Self::MoveToRangeStart => Some((XmlNamespace::Wml, "moveToRangeStart")),
            Self::MoveToRangeEnd => Some((XmlNamespace::Wml, "moveToRangeEnd")),
            Self::CommentRangeStart => Some((XmlNamespace::Wml, "commentRangeStart")),
            Self::CommentRangeEnd => Some((XmlNamespace::Wml, "commentRangeEnd")),
            Self::CommentReference => Some((XmlNamespace::Wml, "commentReference")),
            Self::Comments => Some((XmlNamespace::Wml, "comments")),
            Self::Comment => Some((XmlNamespace::Wml, "comment")),
            Self::ContentControl => Some((XmlNamespace::Wml, "sdt")),
            Self::ContentControlProperties => Some((XmlNamespace::Wml, "sdtPr")),
            Self::ContentControlEndProperties => Some((XmlNamespace::Wml, "sdtEndPr")),
            Self::ContentControlContent => Some((XmlNamespace::Wml, "sdtContent")),
            Self::ContentControlDropDownList => Some((XmlNamespace::Wml, "dropDownList")),
            Self::ContentControlComboBox => Some((XmlNamespace::Wml, "comboBox")),
            Self::ContentControlListItem => Some((XmlNamespace::Wml, "listItem")),
            Self::ContentControlDate => Some((XmlNamespace::Wml, "date")),
            Self::ContentControlDateFormat => Some((XmlNamespace::Wml, "dateFormat")),
            Self::ContentControlLid => Some((XmlNamespace::Wml, "lid")),
            Self::ContentControlStoreMappedDataAs => Some((XmlNamespace::Wml, "storeMappedDataAs")),
            Self::ContentControlCalendar => Some((XmlNamespace::Wml, "calendar")),
            Self::ContentControlText => Some((XmlNamespace::Wml, "text")),
            Self::ContentControlDataBinding => Some((XmlNamespace::Wml, "dataBinding")),
            Self::ContentControlCheckbox => Some((XmlNamespace::W14, "checkbox")),
            Self::ContentControlChecked => Some((XmlNamespace::W14, "checked")),
            Self::ContentControlCheckedState => Some((XmlNamespace::W14, "checkedState")),
            Self::ContentControlUncheckedState => Some((XmlNamespace::W14, "uncheckedState")),
            Self::Drawing => Some((XmlNamespace::Wml, "drawing")),
            Self::InlineDrawing => Some((XmlNamespace::Wp, "inline")),
            Self::AnchoredDrawing => Some((XmlNamespace::Wp, "anchor")),
            Self::DrawingExtent => Some((XmlNamespace::Wp, "extent")),
            Self::DrawingEffectExtent => Some((XmlNamespace::Wp, "effectExtent")),
            Self::DrawingDocPr => Some((XmlNamespace::Wp, "docPr")),
            Self::DrawingGraphicFramePr => Some((XmlNamespace::Wp, "cNvGraphicFramePr")),
            Self::DrawingGraphic => Some((XmlNamespace::DrawingMl, "graphic")),
            Self::DrawingGraphicData => Some((XmlNamespace::DrawingMl, "graphicData")),
            Self::DrawingSimplePos => Some((XmlNamespace::Wp, "simplePos")),
            Self::DrawingPositionH => Some((XmlNamespace::Wp, "positionH")),
            Self::DrawingPositionV => Some((XmlNamespace::Wp, "positionV")),
            Self::DrawingPositionAlign => Some((XmlNamespace::Wp, "align")),
            Self::DrawingPositionOffset => Some((XmlNamespace::Wp, "posOffset")),
            Self::DrawingWrapNone => Some((XmlNamespace::Wp, "wrapNone")),
            Self::DrawingWrapSquare => Some((XmlNamespace::Wp, "wrapSquare")),
            Self::DrawingWrapTight => Some((XmlNamespace::Wp, "wrapTight")),
            Self::DrawingWrapThrough => Some((XmlNamespace::Wp, "wrapThrough")),
            Self::DrawingWrapTopBottom => Some((XmlNamespace::Wp, "wrapTopAndBottom")),
            Self::DrawingWrapPolygon => Some((XmlNamespace::Wp, "wrapPolygon")),
            Self::DrawingWrapPolygonStart => Some((XmlNamespace::Wp, "start")),
            Self::DrawingWrapPolygonLineTo => Some((XmlNamespace::Wp, "lineTo")),
            Self::Picture => Some((XmlNamespace::Pic, "pic")),
            Self::PictureNvPicPr => Some((XmlNamespace::Pic, "nvPicPr")),
            Self::PictureBlipFill => Some((XmlNamespace::Pic, "blipFill")),
            Self::PictureBlip => Some((XmlNamespace::DrawingMl, "blip")),
            Self::PictureSrcRect => Some((XmlNamespace::DrawingMl, "srcRect")),
            Self::PictureStretch => Some((XmlNamespace::DrawingMl, "stretch")),
            Self::PictureTile => Some((XmlNamespace::DrawingMl, "tile")),
            Self::PictureShapeProperties => Some((XmlNamespace::Pic, "spPr")),
            Self::PictureTransform => Some((XmlNamespace::DrawingMl, "xfrm")),
            Self::PictureTransformOffset => Some((XmlNamespace::DrawingMl, "off")),
            Self::PictureTransformExtent => Some((XmlNamespace::DrawingMl, "ext")),
            Self::PicturePresetGeometry => Some((XmlNamespace::DrawingMl, "prstGeom")),
            Self::SubDoc => Some((XmlNamespace::Wml, "subDoc")),
            Self::EmbeddedObject => Some((XmlNamespace::Wml, "object")),
            Self::ContentControlPicture => Some((XmlNamespace::Wml, "picture")),
            Self::Ruby => Some((XmlNamespace::Wml, "ruby")),
            Self::RubyProperties => Some((XmlNamespace::Wml, "rubyPr")),
            Self::RubyText => Some((XmlNamespace::Wml, "rt")),
            Self::RubyBase => Some((XmlNamespace::Wml, "rubyBase")),
            Self::Generic => None,
        }
    }
}

/// Classification of an [`OoxmlAttribute`] derived from its namespace, name, prefix, and value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OoxmlAttributeKind {
    /// Valid `xml:space="default"|"preserve"`.
    XmlSpace,
    /// `w:val`.
    WmlVal,
    /// Any other attribute (including malformed `xml:space`).
    Generic,
}

/// Namespace-resolved attribute stored on an [`OoxmlElement`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OoxmlAttribute {
    /// Resolved namespace URI (`XmlNamespace::None` when unprefixed).
    pub namespace: XmlNamespace,
    /// Local attribute name without prefix.
    pub local_name: Arc<str>,
    /// Authored prefix (`None` when unprefixed).
    pub prefix: Option<Arc<str>>,
    /// Normalized attribute value string.
    pub value: Box<str>,
}

impl OoxmlAttribute {
    /// Constructs a new attribute.
    #[must_use]
    pub fn new(
        namespace: XmlNamespace,
        local_name: impl Into<Arc<str>>,
        prefix: Option<Arc<str>>,
        value: impl Into<Box<str>>,
    ) -> Self {
        Self {
            namespace,
            local_name: local_name.into(),
            prefix,
            value: value.into(),
        }
    }

    /// Constructs a `w:<local_name>="<value>"` WordprocessingML attribute.
    #[must_use]
    pub fn wml(local_name: impl Into<Arc<str>>, value: impl Into<Box<str>>) -> Self {
        Self {
            namespace: XmlNamespace::Wml,
            local_name: local_name.into(),
            prefix: Some(Arc::from("w")),
            value: value.into(),
        }
    }

    /// Constructs an unprefixed `<local_name>="<value>"` attribute.
    #[must_use]
    pub fn unprefixed(local_name: impl Into<Arc<str>>, value: impl Into<Box<str>>) -> Self {
        Self {
            namespace: XmlNamespace::None,
            local_name: local_name.into(),
            prefix: None,
            value: value.into(),
        }
    }

    /// Derives the typed attribute kind from its expanded name, prefix, and value.
    #[must_use]
    pub fn kind(&self) -> OoxmlAttributeKind {
        if self.namespace == XmlNamespace::Xml
            && self.local_name.as_ref() == "space"
            && self.prefix.as_deref() == Some("xml")
            && matches!(self.value.as_ref(), "default" | "preserve")
        {
            return OoxmlAttributeKind::XmlSpace;
        }
        if self.namespace == XmlNamespace::Wml && self.local_name.as_ref() == "val" {
            return OoxmlAttributeKind::WmlVal;
        }
        OoxmlAttributeKind::Generic
    }
}

/// Optional rare metadata kept out of [`OoxmlElement`] to preserve its 96-byte size budget.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ElementMeta {
    /// Authored prefix string when `prefix_tag == PrefixTag::Custom`.
    pub custom_prefix: Option<Arc<str>>,
    /// Namespace declarations authored directly on this element in source order.
    pub namespace_bindings: Arc<[NamespaceBinding]>,
}

impl ElementMeta {
    /// Wraps `custom_prefix` and `namespace_bindings` into `Some(Box<Self>)` only when non-empty.
    #[must_use]
    pub fn from_parts(
        custom_prefix: Option<Arc<str>>,
        namespace_bindings: Arc<[NamespaceBinding]>,
    ) -> Option<Box<Self>> {
        if custom_prefix.is_none() && namespace_bindings.is_empty() {
            None
        } else {
            Some(Box::new(Self {
                custom_prefix,
                namespace_bindings,
            }))
        }
    }
}

/// Leaf character data node in the canonical OOXML tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OoxmlText {
    /// Stable non-zero node identity within its part.
    pub id: NodeId,
    /// Literal UTF-8 character data.
    pub value: Box<str>,
}

/// Canonical element node in the `Arc`-shared OOXML tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OoxmlElement {
    /// Stable non-zero node identity within its part.
    pub id: NodeId,
    /// Classified semantic kind (or `NodeKind::Generic`).
    pub kind: NodeKind,
    /// Compact 1-byte tag for the authored namespace prefix.
    pub prefix_tag: PrefixTag,
    /// Resolved element namespace.
    pub namespace: XmlNamespace,
    /// Local element name without prefix.
    pub local_name: Arc<str>,
    /// Rare authored metadata (`custom_prefix` and `xmlns` declarations).
    pub meta: Option<Box<ElementMeta>>,
    /// Namespace-resolved attributes in authored order.
    pub attributes: Box<[OoxmlAttribute]>,
    /// Ordered child elements and text leaves.
    pub children: Box<[OoxmlNode]>,
}

impl OoxmlElement {
    /// Returns the value of an attribute matching `(ns, local)`.
    #[must_use]
    pub fn attr(&self, ns: &XmlNamespace, local: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|a| a.namespace == *ns && a.local_name.as_ref() == local)
            .map(|a| a.value.as_ref())
    }

    /// Returns the value of a WordprocessingML attribute (`w:<local>`).
    #[must_use]
    pub fn wml_attr(&self, local: &str) -> Option<&str> {
        self.attr(&XmlNamespace::Wml, local)
    }

    /// Returns a copy-on-write clone of this element with `children` replaced.
    #[must_use]
    pub fn with_children(&self, children: Vec<OoxmlNode>) -> Arc<OoxmlElement> {
        Arc::new(Self {
            id: self.id,
            kind: self.kind,
            prefix_tag: self.prefix_tag,
            namespace: self.namespace.clone(),
            local_name: Arc::clone(&self.local_name),
            meta: self.meta.clone(),
            attributes: self.attributes.clone(),
            children: children.into_boxed_slice(),
        })
    }

    /// Returns a copy-on-write clone of this element with `attributes` replaced.
    #[must_use]
    pub fn with_attributes(&self, attrs: Vec<OoxmlAttribute>) -> Arc<OoxmlElement> {
        Arc::new(Self {
            id: self.id,
            kind: self.kind,
            prefix_tag: self.prefix_tag,
            namespace: self.namespace.clone(),
            local_name: Arc::clone(&self.local_name),
            meta: self.meta.clone(),
            attributes: attrs.into_boxed_slice(),
            children: self.children.clone(),
        })
    }

    /// Returns a copy-on-write clone of this element with `kind` and `children` replaced.
    #[must_use]
    pub fn with_kind_and_children(
        &self,
        kind: NodeKind,
        children: Vec<OoxmlNode>,
    ) -> Arc<OoxmlElement> {
        Arc::new(Self {
            id: self.id,
            kind,
            prefix_tag: self.prefix_tag,
            namespace: self.namespace.clone(),
            local_name: Arc::clone(&self.local_name),
            meta: self.meta.clone(),
            attributes: self.attributes.clone(),
            children: children.into_boxed_slice(),
        })
    }

    /// Returns a copy-on-write clone of this element with `id` replaced.
    #[must_use]
    pub fn with_id(&self, id: NodeId) -> Arc<OoxmlElement> {
        Arc::new(Self {
            id,
            kind: self.kind,
            prefix_tag: self.prefix_tag,
            namespace: self.namespace.clone(),
            local_name: Arc::clone(&self.local_name),
            meta: self.meta.clone(),
            attributes: self.attributes.clone(),
            children: self.children.clone(),
        })
    }

    /// Returns `true` when `kind` is admitted wherever a `Generic` child is admitted.
    #[must_use]
    pub const fn is_preserved_child(kind: NodeKind) -> bool {
        kind.is_preserved_child()
    }

    /// Returns the authored namespace prefix string, if any.
    #[must_use]
    pub fn prefix(&self) -> Option<&str> {
        match self.prefix_tag {
            PrefixTag::None => None,
            PrefixTag::Custom => self
                .meta
                .as_deref()
                .and_then(|meta| meta.custom_prefix.as_deref()),
            tag => tag.as_str(),
        }
    }

    /// Returns the namespace declarations authored directly on this element.
    #[must_use]
    pub fn namespace_bindings(&self) -> &[NamespaceBinding] {
        self.meta
            .as_deref()
            .map_or(&[], |meta| meta.namespace_bindings.as_ref())
    }

    /// Returns `true` when `self` and `other` declare identical `xmlns` bindings.
    #[must_use]
    pub fn same_namespace_bindings(&self, other: &Self) -> bool {
        match (self.meta.as_deref(), other.meta.as_deref()) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                Arc::ptr_eq(&a.namespace_bindings, &b.namespace_bindings)
                    || a.namespace_bindings.as_ref() == b.namespace_bindings.as_ref()
            }
            (Some(a), None) => a.namespace_bindings.is_empty(),
            (None, Some(b)) => b.namespace_bindings.is_empty(),
        }
    }

    /// Returns `true` when `self` is a WordprocessingML element named `local`.
    #[must_use]
    pub fn is_wml(&self, local: &str) -> bool {
        self.namespace == XmlNamespace::Wml && self.local_name.as_ref() == local
    }

    /// Returns `true` when `self` is a `W14` element named `local`.
    #[must_use]
    pub fn is_w14(&self, local: &str) -> bool {
        self.namespace == XmlNamespace::W14 && self.local_name.as_ref() == local
    }
}

/// Tagged node in an `Arc`-shared canonical OOXML tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OoxmlNode {
    /// Canonical element node.
    Element(Arc<OoxmlElement>),
    /// Character data leaf.
    Text(Arc<OoxmlText>),
}

impl OoxmlNode {
    /// Returns the node's [`NodeId`].
    #[must_use]
    pub fn id(&self) -> NodeId {
        match self {
            Self::Element(elem) => elem.id,
            Self::Text(text) => text.id,
        }
    }

    /// Returns `true` when this node is a text leaf.
    #[must_use]
    pub const fn is_text(&self) -> bool {
        matches!(self, Self::Text(_))
    }

    /// Returns the inner element reference when `self` is [`OoxmlNode::Element`].
    #[must_use]
    pub fn as_element(&self) -> Option<&Arc<OoxmlElement>> {
        match self {
            Self::Element(elem) => Some(elem),
            Self::Text(_) => None,
        }
    }

    /// Returns the inner text reference when `self` is [`OoxmlNode::Text`].
    #[must_use]
    pub fn as_text(&self) -> Option<&Arc<OoxmlText>> {
        match self {
            Self::Element(_) => None,
            Self::Text(text) => Some(text),
        }
    }

    /// Returns the [`NodeKind`] when `self` is an element, or `None` for text leaves.
    #[must_use]
    pub fn kind(&self) -> Option<NodeKind> {
        match self {
            Self::Element(elem) => Some(elem.kind),
            Self::Text(_) => None,
        }
    }
}

/// One parsed XML OPC part in the canonical tree representation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OoxmlPart {
    /// Canonical OPC part identifier (e.g., `word/document.xml`).
    pub part_id: PartId,
    /// Part MIME content type string.
    pub content_type: String,
    /// Root element of the part tree.
    pub root: Arc<OoxmlElement>,
}

/// Monotonic non-zero [`NodeId`] allocator for a single part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeIdAllocator {
    next: u64,
}

impl Default for NodeIdAllocator {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeIdAllocator {
    /// Creates an allocator starting at `NodeId(1)`.
    #[must_use]
    pub const fn new() -> Self {
        Self { next: 1 }
    }

    /// Creates an allocator starting at `next.max(1)`.
    #[must_use]
    pub const fn starting_at(next: u64) -> Self {
        Self {
            next: if next == 0 { 1 } else { next },
        }
    }

    /// Creates an allocator positioned strictly past the maximum [`NodeId`] in `part`.
    #[must_use]
    pub fn from_part(part: &OoxmlPart) -> Self {
        let mut max_id = 0u64;
        collect_max_id(&part.root, &mut max_id);
        Self::starting_at(max_id.saturating_add(1))
    }

    /// Mints the next monotonic non-zero [`NodeId`].
    pub fn alloc(&mut self) -> NodeId {
        let current = self.next;
        self.next = self.next.checked_add(1).expect("NodeId overflow");
        NodeId(current)
    }

    /// Alias for [`NodeIdAllocator::alloc`].
    pub fn next_id(&mut self) -> NodeId {
        self.alloc()
    }

    /// Returns the next [`NodeId`] that will be allocated without advancing state.
    #[must_use]
    pub const fn peek(&self) -> NodeId {
        NodeId(self.next)
    }
}

fn collect_max_id(elem: &OoxmlElement, max_id: &mut u64) {
    *max_id = (*max_id).max(elem.id.0);
    for child in &elem.children {
        match child {
            OoxmlNode::Element(child_elem) => collect_max_id(child_elem, max_id),
            OoxmlNode::Text(text) => {
                *max_id = (*max_id).max(text.id.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::mem::size_of;
    use std::sync::Arc;

    use super::{NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlText};
    use crate::namespaces::{PrefixTag, XmlNamespace};

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn enforces_compact_node_type_sizes_on_64_bit() {
        assert!(
            size_of::<OoxmlNode>() <= 16,
            "OoxmlNode size {} > 16",
            size_of::<OoxmlNode>()
        );
        assert!(
            size_of::<OoxmlText>() <= 24,
            "OoxmlText size {} > 24",
            size_of::<OoxmlText>()
        );
        assert!(
            size_of::<OoxmlAttribute>() <= 64,
            "OoxmlAttribute size {} > 64",
            size_of::<OoxmlAttribute>()
        );
        assert!(
            size_of::<OoxmlElement>() <= 96,
            "OoxmlElement size {} > 96",
            size_of::<OoxmlElement>()
        );
    }

    #[test]
    fn enumerates_all_96_typed_kinds_and_allocator_starts_at_one() {
        let unique: HashSet<NodeKind> = NodeKind::ALL_TYPED.iter().copied().collect();
        assert_eq!(unique.len(), 100);
        assert!(!unique.contains(&NodeKind::Generic));

        let mut alloc = NodeIdAllocator::new();
        assert_eq!(alloc.alloc().0, 1);
        assert_eq!(alloc.next_id().0, 2);

        let attr = OoxmlAttribute::wml("val", "single");
        assert_eq!(attr.namespace, XmlNamespace::Wml);
        assert_eq!(attr.prefix.as_deref(), Some("w"));
        let elem = OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Paragraph,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("p"),
            meta: None,
            attributes: Box::new([attr]),
            children: Box::new([]),
        };
        assert_eq!(elem.wml_attr("val"), Some("single"));
        assert!(OoxmlElement::is_preserved_child(NodeKind::BookmarkStart));
    }
}
