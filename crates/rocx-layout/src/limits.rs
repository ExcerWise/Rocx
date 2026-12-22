//! Resource caps and safety ceilings for `rocx-layout`.

/// Maximum number of laid-out pages permitted for a single document.
pub const MAX_LAYOUT_PAGES: usize = 10_000;

/// Maximum number of lines permitted inside a single paragraph.
pub const MAX_PARAGRAPH_LINES: usize = 50_000;

/// Maximum nested table depth resolved by table layout.
pub const MAX_TABLE_DEPTH: usize = 8;

/// Maximum number of columns permitted in a single section (`ST_DecimalNumber` Word limit).
pub const MAX_SECTION_COLUMNS: usize = 45;

/// Maximum custom tab stops resolved per paragraph/line.
pub const MAX_TABS_PER_LINE: usize = 64;

/// Maximum nested field expansion depth.
pub const MAX_FIELD_EXPANSION_DEPTH: usize = 16;

/// Maximum UTF-8 byte length stored per bookmark text payload in [`crate::BookmarkPageLocation`].
pub const MAX_BOOKMARK_TEXT_BYTES: usize = 4_096;

/// Maximum cumulative UTF-8 byte length emitted by `REF` field expansions within a single paragraph.
pub const MAX_PARAGRAPH_REF_OUTPUT_BYTES: usize = 16_384;

/// Maximum polygon/shape vertices admitted per shape geometry.
pub const MAX_SHAPE_POINTS: usize = 16_384;

/// Soft ceiling on `<w:style>` definitions parsed from `word/styles.xml`.
pub const MAX_STYLE_DEFINITIONS: usize = 4_096;

/// Soft ceiling on `<w:abstractNum>` / `<w:num>` entries parsed from `word/numbering.xml`.
pub const MAX_NUMBERING_DEFINITIONS: usize = 512;

/// Maximum `<w:lvlOverride>` entries per `<w:num>` (`ilvl` 0..=8).
pub const MAX_LVL_OVERRIDES: usize = 9;

/// Maximum length of an expanded list marker string in Unicode scalar values.
pub const MAX_MARKER_TEXT_LENGTH: usize = 64;

/// Maximum length of an authored `w:lvlText` template string in Unicode scalar values.
pub const MAX_LVL_TEXT_LENGTH: usize = 64;

/// Maximum counter magnitude formatted into a list marker.
pub const MAX_LIST_VALUE: u32 = 999_999;

/// Maximum `w:numStyleLink` delegation hops before cycle termination.
pub const MAX_NUM_STYLE_LINK_HOPS: usize = 8;

/// Maximum style identifier / link length admitted by layout lookup.
pub const MAX_STYLE_ID_LEN: usize = 128;

/// Maximum paragraph spacing / indent magnitude in points (`31_680` twips = 22 inches).
pub const MAX_PARAGRAPH_SPACING_PT: f64 = 31_680.0 / 20.0;

/// Maximum border thickness in points (`96` eighths = 12 pt).
pub const MAX_BORDER_WIDTH_PT: f64 = 12.0;

/// Maximum border-to-text gap (`w:space`) in points.
pub const MAX_BORDER_SPACE_PT: f64 = 3_168.0;

/// Maximum numbering level indent magnitude in points (`31_680` twips = 22 inches).
pub const MAX_LEVEL_INDENT_PT: f64 = 31_680.0 / 20.0;

/// Maximum DrawingML tree nodes scanned when locating theme schemes.
pub const MAX_THEME_SEARCH_NODES: usize = 4_096;

/// Maximum section slices admitted per document layout pass.
pub const MAX_DOCUMENT_SECTIONS: usize = 4_096;

/// Maximum header/footer part definitions parsed per document.
pub const MAX_HEADER_FOOTER_PARTS: usize = 1_024;

/// Maximum footnote/endnote entries parsed per note part.
pub const MAX_NOTES_COUNT: usize = 65_536;

/// Maximum binary-search refinement iterations when balancing continuous columns.
pub const MAX_COLUMN_BALANCE_STEPS: usize = 20;

/// Maximum bottom-reserve negotiation iterations for footnotes.
pub const MAX_NOTE_REFLOW_ATTEMPTS: usize = 32;

/// Maximum consecutive overflow drain pages permitted per footnote/endnote flush.
pub const MAX_NOTE_OVERFLOW_PAGES: usize = 256;

/// Maximum recursive OMML AST nesting depth before degrading to a leaf placeholder.
pub const MAX_MATH_DEPTH: usize = 64;

/// Maximum total OMML XML nodes visited in a single equation tree.
pub const MAX_MATH_NODES: usize = 16_384;

/// Maximum nested DrawingML textbox recursion depth (`wps:txbx`).
pub const MAX_SHAPE_TEXTBOX_DEPTH: usize = 4;

/// Maximum number of linked DrawingML text boxes in a single overflow chain (`wps:txbx`/`wps:linkedTxbx`).
pub const MAX_LINKED_TEXTBOX_CHAIN: usize = 32;

/// Maximum DrawingML extent or coordinate magnitude in points (`220` inches).
pub const MAX_DRAWING_EXTENT_PT: f64 = 15_840.0;

/// Maximum embedded SVG payload size in bytes parsed for layout sizing.
pub const MAX_SVG_BYTES: usize = 8 * 1024 * 1024;

/// Maximum XML nodes admitted when parsing an embedded SVG via `roxmltree`.
pub const MAX_SVG_XML_NODES: u32 = 50_000;

/// Maximum embedded raster image payload size in bytes probed for header dimensions.
pub const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;

/// Maximum raster/SVG pixel width or height admitted during layout probing.
pub const MAX_IMAGE_DIMENSION_PX: u32 = 16_384;

/// Maximum hypothetical decoded bitmap allocation permitted by `image::Limits` (`544 MiB` = `512 MiB` RGBA8 + `32 MiB` headroom).
pub const MAX_IMAGE_ALLOC_BYTES: u64 = 544 * 1024 * 1024;

/// Maximum total decoded raster pixels permitted (`134_217_728` px = `128 MiPx` = `512 MiB` at `RGBA8`).
pub const MAX_RASTER_PIXELS: u64 = 134_217_728;

/// Maximum number of `<inkml:trace>` strokes parsed per embedded InkML graphic.
pub const MAX_INK_STROKES: usize = 4_096;

/// Maximum cumulative point samples parsed across all strokes in one InkML graphic.
pub const MAX_INK_POINTS: usize = 65_536;

/// Maximum embedded InkML XML payload size in bytes.
pub const MAX_INK_XML_BYTES: usize = 8 * 1024 * 1024;

/// Maximum XML nodes admitted when parsing an embedded InkML part via `roxmltree`.
pub const MAX_INK_XML_NODES: u32 = 50_000;
