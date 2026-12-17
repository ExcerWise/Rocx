//! Immutable `Arc`-backed document layout geometry and deterministic content hashing.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use rocx_contracts::{
    AuthorColorIndex, DocumentViewMode, EmphasisMark, FontVariationCoord, ImageEffectsSpec,
    MarkupFilter, MarkupViewMode, NodeId, ParagraphComposerMode, PartId, RevisionDecoration,
    RubyAlign, ShapeStrokeDash,
};
use rocx_fonts::{
    FontKey, GlyphSynthesis, TextDirection, VerticalLayoutMode, VerticalRunOrientation,
};
use rocx_proof::ProofSpan;
use serde::{Deserialize, Serialize};

use crate::cascade::{TabStopLeader, UnderlineStyle, VerticalAlign};
use crate::compat::CompatibilityModeClass;
use crate::drawing::CropRectFraction;
use crate::shape_geom::ShapeSubpath;
use crate::smartart::DiagramShapeBox;
use crate::text_effects::{
    EffectHashSink, LegacyTextEffects, ShapeEffectsSpec, TextEffectsSpec, TextOutlineCap,
    TextOutlineCompound, TextOutlineDash, TextOutlineJoin, TextWarpSpec,
};
use crate::theme::RgbColor;

mod fills;
pub use self::fills::{
    GradientStop, PageBackground, ShadingPattern, ShadingPatternSpec, ShapeFill, VmlBackgroundFill,
};

mod document;
pub use self::document::{DocumentLayout, LayoutQueryIndex};

mod pages;
pub use self::pages::{
    CommentBalloonBox, PageCommentAnchor, PageLayout, PositionedCommentHighlight,
    PositionedLineNumber,
};

mod blocks;
pub use self::blocks::{
    BlockBox, LineBox, ListMarkerImage, ParagraphBox, SectionColumnBox, SubDocumentBox,
};

mod runs;
pub use self::runs::{
    AttachmentCardKind, FormattingMarkBox, FormattingMarkKind, GlyphPositionSlot,
    InlineAttachmentCard, InlineSpacerBox, InlineSpacerKind, PositionedRun, PositionedRunExtras,
    PositionedRunKind, TabLeaderBox,
};

mod annotations;
pub use self::annotations::{
    BorderBox, BorderEdgeKind, PositionedLanguageSpan, PositionedProofSpan, SdtControlBox,
    ShadingBox, ShadingKind,
};

mod references;
pub use self::references::{
    AnchorPlacement, BookmarkPageLocation, CollectedCaptionEntry, CollectedIndexEntry,
    CollectedTocEntry,
};

mod tables;
pub use self::tables::{TableBox, TableCellBox, TableRowBox};

mod page_decorations;
pub use self::page_decorations::{HeaderFooterBox, HeaderFooterRole, WatermarkBox};

mod drawings;
pub use self::drawings::{DrawingBox, DrawingStyleExtras, InkStroke};

mod inline_layout;
pub use self::inline_layout::{MathLayoutBox, RubyLayoutBox};

#[derive(Debug, Default)]
struct LayoutQueryIndexData {
    para_pages: BTreeMap<NodeId, Vec<usize>>,
    has_tables: bool,
}

mod hash;
pub use self::hash::shift_drawing_style_extras;
pub(crate) use self::hash::shift_ruby_layout_box;
use self::hash::{
    build_layout_query_index, hash_anchors, hash_bez_path, hash_blocks, hash_borders, hash_column,
    hash_comment_anchors, hash_comment_highlights, hash_header_footers, hash_opt_rgb,
    hash_opt_rgba, hash_page_background, hash_run, hash_shadings, hash_shape_fill, hash_watermarks,
};

mod hash_drawing_style_extras;
#[cfg(test)]
use self::hash_drawing_style_extras::hash_diagram_shape_box;
use self::hash_drawing_style_extras::{hash_drawing_box, hash_spacer_kind};

struct LayoutHasher(u64);

impl LayoutHasher {
    const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    const CANONICAL_F32_NAN_BITS: u32 = 0x7fc0_0000;
    const CANONICAL_F64_NAN_BITS: u64 = 0x7ff8_0000_0000_0000;

    const fn new() -> Self {
        Self(Self::FNV_OFFSET_BASIS)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(Self::FNV_PRIME);
        }
    }

    fn write_u8(&mut self, value: u8) {
        self.write_bytes(&[value]);
    }

    fn write_u16(&mut self, value: u16) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_u32(&mut self, value: u32) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_u64(&mut self, value: u64) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_str(&mut self, value: &str) {
        self.write_u64(value.len() as u64);
        self.write_bytes(value.as_bytes());
    }

    fn write_f32(&mut self, value: f32) {
        let bits = if value == 0.0 {
            0.0_f32.to_bits()
        } else if value.is_nan() {
            Self::CANONICAL_F32_NAN_BITS
        } else {
            value.to_bits()
        };
        self.write_u32(bits);
    }

    fn write_f64(&mut self, value: f64) {
        let bits = if value == 0.0 {
            0.0_f64.to_bits()
        } else if value.is_nan() {
            Self::CANONICAL_F64_NAN_BITS
        } else {
            value.to_bits()
        };
        self.write_u64(bits);
    }

    fn write_rect(&mut self, rect: kurbo::Rect) {
        self.write_f64(rect.x0);
        self.write_f64(rect.y0);
        self.write_f64(rect.x1);
        self.write_f64(rect.y1);
    }

    fn write_rgb(&mut self, color: RgbColor) {
        self.write_bytes(&[color.r, color.g, color.b]);
    }

    const fn finish(self) -> u64 {
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

struct LayoutEffectSink<'a>(&'a mut LayoutHasher);

impl EffectHashSink for LayoutEffectSink<'_> {
    fn put_u8(&mut self, v: u8) {
        self.0.write_u8(v);
    }
    fn put_u32(&mut self, v: u32) {
        self.0.write_bytes(&v.to_le_bytes());
    }
    fn put_u64(&mut self, v: u64) {
        self.0.write_u64(v);
    }
}

#[cfg(test)]
mod tests;
