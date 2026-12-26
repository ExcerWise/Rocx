use super::{
    BTreeMap, BTreeSet, BarcodeSpec, BorderEdgeWrite, CaptionPosition, ChartAxisBoundsUpdate,
    ChartLegendPos, ChartPlotKind, ChartSeriesUpdate, CompiledIndexParagraph,
    CompressedImageTarget, ContentControlKind, ContentControlLock, ContentControlValue,
    Deserialize, DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap, DropCapSpec,
    EmbeddedMediaSpec, EmbeddedObjectUpdateSpec, EmphasisMark, EquationInput, FontVariationCoord,
    FormValidationRule, ImageEffectsSpec, IndexEntrySpec, LegacyFormFieldSpec, LineNumberingSpec,
    ListKind, NodeId, OoxmlProperty, OpenTypeFeatureSettings, PageBordersSpec, PageFieldKind,
    PageOrientation, RubySpec, SectionBreakType, SectionColumnsSpec, SectionPageSetupSpec,
    SectionVerticalAlign, Serialize, ShapeInsertSpec, ShapeUpdateSpec, SmartArtSpec, TabStopWrite,
    TableAlignment, TableBorderWrite, TableCellHorizontalAlignment, TableCellMarginsSpec,
    TableCellVerticalAlignment, TableFloatingPositionSpec, TableLookSpec, TableRowHeightRule,
    TableSortSpec, TableWidthUnit, TextTableSeparator, TocEntry, TrackedTableCellPropertiesSpec,
    TrackedTablePropertiesSpec, TrackedTableRowPropertiesSpec,
};
use rocx_contracts::{ZoteroStyledParagraph, ZoteroStyledRun};

mod editing_variants;

// Append form, drawing and review operations in their original wire order.
editing_variants::define_tree_doc_op! {
    /// Toggles a legacy Word form checkbox inside `<w:fldChar>/<w:ffData>/<w:checkBox>`.
    SetLegacyCheckbox {
        /// `NodeId` of `<w:fldChar w:fldCharType="begin"/>` (or its `w:ffData`/`w:checkBox`).
        fld_char_id: NodeId,
        /// Target checked state (`<w:checked w:val="0"|"1"/>`).
        checked: bool,
    },
    /// Selects `selected_index` on a legacy dropdown inside `<w:fldChar>/<w:ffData>/<w:ddList>`.
    SetLegacyDropdown {
        /// `NodeId` of `<w:fldChar w:fldCharType="begin"/>` (or its `w:ffData`/`w:ddList`).
        fld_char_id: NodeId,
        /// Zero-based index into `<w:listEntry>` items.
        selected_index: usize,
    },
    /// Updates `<w:default>` and visible result on a legacy text form field (`<w:textInput>`).
    SetTextFormFieldDefault {
        /// `NodeId` of `<w:fldChar w:fldCharType="begin"/>` (or its `w:ffData`/`w:textInput`).
        fld_char_id: NodeId,
        /// New default value text (checked against `<w:maxLength>` when present).
        default_text: String,
    },
    /// Inserts a legacy Word form field (`FORMTEXT`, `FORMCHECKBOX`, `FORMDROPDOWN`) at `offset` in `paragraph_id`.
    InsertLegacyFormField {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Validated legacy form field specification (`entryMacro`/`exitMacro` strictly inert/omitted).
        spec: LegacyFormFieldSpec,
    },
    /// Inserts a new `<w15:repeatingSectionItem/>` SDT into `<w15:repeatingSection>` (syncing `customXml` if bound).
    InsertRepeatingSectionItem {
        /// Target `<w:sdt>` with `<w15:repeatingSection>` [`NodeId`].
        repeating_section_id: NodeId,
        /// Optional zero-based insertion index (`None` appends at end).
        index: Option<usize>,
    },
    /// Duplicates an existing `<w15:repeatingSectionItem/>` SDT before or after itself (syncing `customXml` if bound).
    DuplicateRepeatingSectionItem {
        /// Target `<w:sdt>` with `<w15:repeatingSectionItem/>` [`NodeId`].
        item_sdt_id: NodeId,
        /// Insert after `item_sdt_id` when `true`, before when `false`.
        insert_after: bool,
    },
    /// Removes an existing `<w15:repeatingSectionItem/>` SDT (syncing `customXml` if bound).
    RemoveRepeatingSectionItem {
        /// Target `<w:sdt>` with `<w15:repeatingSectionItem/>` [`NodeId`].
        item_sdt_id: NodeId,
    },
    /// Reorders an existing `<w15:repeatingSectionItem/>` SDT to `target_index` (syncing `customXml` if bound).
    ReorderRepeatingSectionItem {
        /// Target `<w:sdt>` with `<w15:repeatingSectionItem/>` [`NodeId`].
        item_sdt_id: NodeId,
        /// Zero-based destination index among sibling `<w15:repeatingSectionItem/>` entries.
        target_index: usize,
    },
    /// Inserts, updates, or removes a `<w:docVar>` document variable in `word/settings.xml`.
    SetDocVariable {
        /// Variable name (`w:docVar/@w:name`).
        name: String,
        /// Variable value (`Some(val)` sets/updates; `None` deletes).
        value: Option<String>,
    },
    /// Inserts a Word-compatible `ADDIN ZOTERO_ITEM CSL_CITATION` complex field with rich runs.
    InsertZoteroCitation {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Validated `ADDIN ZOTERO_ITEM CSL_CITATION {...}` instruction string.
        instruction: String,
        /// Formatted rich-text runs emitted as the cached field result.
        runs: Vec<ZoteroStyledRun>,
    },
    /// Updates an existing `ADDIN ZOTERO_ITEM` citation instruction and/or rich-run result.
    UpdateZoteroCitation {
        /// Opening `<w:fldChar w:fldCharType="begin"/>` [`NodeId`].
        begin_fld_char_id: NodeId,
        /// Optional replacement instruction string (`None` preserves existing instruction).
        instruction: Option<String>,
        /// Replacement rich-text result runs.
        runs: Vec<ZoteroStyledRun>,
    },
    /// Inserts a bare multi-paragraph `ADDIN ZOTERO_BIBL ... CSL_BIBLIOGRAPHY` field.
    InsertZoteroBibliography {
        /// Optional block [`NodeId`] after which to insert (`None` appends at body end).
        insert_after_paragraph_id: Option<NodeId>,
        /// Validated `ADDIN ZOTERO_BIBL {...} CSL_BIBLIOGRAPHY` instruction string.
        instruction: String,
        /// Formatted bibliography entry paragraphs.
        paragraphs: Vec<ZoteroStyledParagraph>,
    },
    /// Replaces an existing `ADDIN ZOTERO_BIBL` field span (bare or SDT-wrapped).
    ReplaceZoteroBibliography {
        /// Opening `<w:fldChar w:fldCharType="begin"/>` [`NodeId`].
        begin_fld_char_id: NodeId,
        /// Optional replacement instruction string (`None` preserves existing options).
        instruction: Option<String>,
        /// Replacement bibliography entry paragraphs.
        paragraphs: Vec<ZoteroStyledParagraph>,
    },
    /// Converts all `ADDIN ZOTERO_ITEM` and `ADDIN ZOTERO_BIBL` fields in the target part to plain rich text.
    UnlinkZoteroFields,
    /// Inserts an inline or block content control (`w:sdt`).
    InsertContentControl {
        /// Target paragraph (inline mode when `range.is_some()`) or block anchor (`range.is_none()`).
        anchor_id: NodeId,
        /// `Some((start, end))` for inline wrapping/point insertion in a paragraph; `None` for block placement.
        range: Option<(usize, usize)>,
        /// Control type (`PlainText`, `RichText`, `Checkbox`, `Dropdown`, `Date`, `Picture`).
        kind: ContentControlKind,
        /// Optional friendly display title (`<w:alias w:val="..."/>`).
        alias: Option<String>,
        /// Optional programmatic tag (`<w:tag w:val="..."/>`).
        tag: Option<String>,
        /// Optional initial lock policy (`<w:lock w:val="..."/>`).
        lock: Option<ContentControlLock>,
        /// For block mode (`range.is_none()`), insert after `anchor_id` when `true` or before when `false`.
        insert_after: bool,
        /// Optional placeholder prompt (`<w:placeholder>` + `<w:showingPlcHdr/>`).
        placeholder: Option<String>,
        /// Optional explicit keyboard tab navigation order (`<w:tabIndex w:val="..."/>`).
        tab_index: Option<u32>,
        /// Marks the form control as required under `<rocx:formValidation>`.
        required: bool,
        /// Optional client-side validation rule stored under `<rocx:formValidation>`.
        validation: Option<FormValidationRule>,
    },
    /// Updates the displayed value and control-specific metadata of `sdt_id`.
    SetContentControlValue {
        /// Target `<w:sdt>` [`NodeId`].
        sdt_id: NodeId,
        /// New typed control value.
        value: ContentControlValue,
    },
    /// Updates `alias`, `tag`, `lock`, `placeholder`, `tab_index`, `required`, `validation`, and/or `kind` on `<w:sdtPr>` in schema order.
    SetContentControlProperties {
        /// Target `<w:sdt>` [`NodeId`].
        sdt_id: NodeId,
        /// `None` preserves existing `w:alias`; `Some(None)` clears; `Some(Some(v))` sets `w:alias`.
        alias: Option<Option<String>>,
        /// `None` preserves existing `w:tag`; `Some(None)` clears; `Some(Some(v))` sets `w:tag`.
        tag: Option<Option<String>>,
        /// `Some(lock)` replaces `<w:lock>` (`Unlocked` clears it); `None` preserves existing lock.
        lock: Option<ContentControlLock>,
        /// `None` preserves existing placeholder; `Some(None)` clears; `Some(Some(v))` sets `<w:placeholder>`.
        placeholder: Option<Option<String>>,
        /// `None` preserves existing `<w:tabIndex>`; `Some(None)` clears; `Some(Some(v))` sets `<w:tabIndex>`.
        tab_index: Option<Option<u32>>,
        /// `Some(req)` updates the `required` flag in `<rocx:formValidation>`; `None` preserves existing.
        required: Option<bool>,
        /// `None` preserves existing validation rule; `Some(None)` clears; `Some(Some(r))` sets rule.
        validation: Option<Option<FormValidationRule>>,
        /// `Some(kind)` replaces the SDT kind element (`<w:text/>`, `<w14:checkbox>`, `<w:dropDownList>`, etc.).
        kind: Option<ContentControlKind>,
    },
    /// Deletes or unwraps content control `sdt_id`.
    RemoveContentControl {
        /// Target `<w:sdt>` [`NodeId`].
        sdt_id: NodeId,
        /// When `true`, preserves `<w:sdtContent>` children inside the parent; when `false`, deletes the control subtree.
        keep_content: bool,
    },
    /// Inserts an inline or anchored picture drawing (`<w:drawing>`) and registers media/rels parts.
    InsertDrawing {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Width in EMUs (`1..=27_273_042_316_900`).
        width_emu: i64,
        /// Height in EMUs (`1..=27_273_042_316_900`).
        height_emu: i64,
        /// Allowlisted MIME type (for example `"image/png"`, `"image/jpeg"`, `"image/svg+xml"`).
        content_type: String,
        /// Raw image bytes stored in `word/media/*`.
        bytes: Vec<u8>,
        /// Drawing non-visual name (`docPr/@name` and `pic:cNvPr/@name`).
        name: String,
        /// Optional alternative description (`docPr/@descr`).
        alt_text: Option<String>,
        /// `None` creates `<wp:inline>`; `Some(spec)` creates `<wp:anchor>`.
        anchor: Option<DrawingAnchorSpec>,
    },
    /// Swaps the underlying image media resource of `drawing_id` and garbage-collects unreferenced old media/rels.
    ReplaceDrawingResource {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// New allowlisted image MIME type.
        content_type: String,
        /// Replacement image bytes.
        bytes: Vec<u8>,
    },
    /// Removes `<w:drawing>` (`drawing_id`) and garbage-collects orphaned image media, `.rels`, and hyperlink rels.
    DeleteDrawing {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
    },
    /// Updates both `<wp:extent>` and `<a:xfrm>/<a:ext>` dimensions on `drawing_id`.
    ResizeDrawing {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Width in EMUs (`1..=27_273_042_316_900`).
        width_emu: i64,
        /// Height in EMUs (`1..=27_273_042_316_900`).
        height_emu: i64,
    },
    /// Sets or clears `<a:srcRect>` picture crop edges (1/1000ths of a percent).
    CropDrawing {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Crop edge percentages (`0..=100_000`, `left + right < 100_000`, `top + bottom < 100_000`).
        crop: DrawingCrop,
    },
    /// Updates `<wp:positionH>` and `<wp:positionV>` on `drawing_id` (promoting inline drawings to anchored).
    PositionDrawing {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Target horizontal/vertical relative frames and alignments or EMU offsets.
        position: DrawingPositionSpec,
    },
    /// Switches drawing layout mode and wrapping (`Inline`, `None`, `Square`, `Tight`, `Through`, `TopAndBottom`).
    SetDrawingWrap {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Desired layout/wrap configuration.
        wrap: DrawingWrap,
    },
    /// Updates drawing metadata (`name`, `descr`, `title`, `<a:hlinkClick>`, and `<adec:decorative>`).
    SetDrawingMetadata {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Optional replacement name.
        name: Option<String>,
        /// `None` keeps existing `descr`; `Some(None)` clears; `Some(Some(v))` sets `descr`.
        alt_text: Option<Option<String>>,
        /// `None` keeps existing `title`; `Some(None)` clears; `Some(Some(v))` sets `title`.
        title: Option<Option<String>>,
        /// `None` keeps existing `<a:hlinkClick>`; `Some(None)` removes it; `Some(Some(url))` sanitizes & binds rel.
        hyperlink: Option<Option<String>>,
        /// `None` keeps existing `<adec:decorative>`; `Some(true)` writes `val="1"`; `Some(false)` removes it.
        decorative: Option<bool>,
    },
    /// Sets rotation (`rot` in 60,000ths of a degree) and/or flips (`flipH`, `flipV`) on `<a:xfrm>`.
    TransformDrawing {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Optional rotation in 1/60,000ths of a degree (`ST_Angle`).
        rotation_60k: Option<i32>,
        /// Optional horizontal flip (`flipH`).
        flip_h: Option<bool>,
        /// Optional vertical flip (`flipV`).
        flip_v: Option<bool>,
    },
    /// Sets or removes `<a:alphaModFix amt="..."/>` on `<a:blip>` (`0..=100_000`; `100_000` omits).
    SetDrawingOpacity {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Opacity percentage scaled by 1,000 (`0` = transparent, `100_000` = 100% opaque).
        opacity_pct_1000: i32,
    },
    /// Updates `behindDoc="1"|"0"` on an anchored drawing (`<wp:anchor>`).
    SetDrawingBehindDoc {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Whether the drawing sits behind document text.
        behind_doc: bool,
    },
    /// Sets or clears DrawingML pixel/color effects inside `<a:blip>` on `drawing_id`.
    SetDrawingEffects {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Non-destructive tone, color-mode, gamma, and RGB offset adjustments.
        effects: ImageEffectsSpec,
    },
    /// Atomically compresses and replaces raster media payloads across one or more drawings.
    CompressDrawingImages {
        /// Per-drawing replacement media bytes and optional crop-baking resets.
        targets: Vec<CompressedImageTarget>,
    },
    /// Inserts a DrawingML vector shape or text box (`<wps:wsp>`) inside `<w:drawing>`.
    InsertShape {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Shape or text box geometry, styling, and content specification.
        spec: ShapeInsertSpec,
        /// `None` creates `<wp:inline>`; `Some(spec)` creates `<wp:anchor>`.
        anchor: Option<DrawingAnchorSpec>,
    },
    /// Updates preset geometry, fill, stroke, dash, vertical anchor, insets, or text on a `<wps:wsp>` drawing.
    UpdateShapeStyle {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Partial shape style/content update payload.
        update: ShapeUpdateSpec,
    },
    /// Links `target_drawing_id` as the next sequential overflow box of `source_drawing_id`'s text box chain.
    LinkTextBoxes {
        /// Existing head or member `<w:drawing>` [`NodeId`] in the source chain.
        source_drawing_id: NodeId,
        /// Standalone target `<w:drawing>` [`NodeId`] to append as follower (`seq = K`).
        target_drawing_id: NodeId,
    },
    /// Unlinks `drawing_id` from any `wps:txbx`/`wps:linkedTxbx` chain, renumbering remaining followers cleanly.
    UnlinkTextBox {
        /// Target `<w:drawing>` [`NodeId`] to unlink.
        drawing_id: NodeId,
    },
    /// Inserts an OOXML DrawingML SmartArt diagram (`dgm:relIds` + `word/diagrams/{data,layout,colors,quickStyle}N.xml`).
    InsertSmartArt {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// SmartArt diagram layout, palette, dimensions, and hierarchical nodes.
        spec: SmartArtSpec,
        /// `None` creates `<wp:inline>`; `Some(spec)` creates `<wp:anchor>`.
        anchor: Option<DrawingAnchorSpec>,
    },
    /// Updates an existing SmartArt diagram's layout, palette, dimensions, and nodes in place.
    UpdateSmartArt {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Updated SmartArt diagram specification.
        spec: SmartArtSpec,
    },
    /// Inserts an offline vector barcode / QR Code SVG drawing with `<a:ext uri="{ROCX_BARCODE_EXT_URI}">` metadata.
    InsertBarcode {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Symbology, payload, colors, and EMU dimensions.
        spec: BarcodeSpec,
        /// `None` creates `<wp:inline>`; `Some(spec)` creates `<wp:anchor>`.
        anchor: Option<DrawingAnchorSpec>,
    },
    /// Updates an existing barcode / QR Code drawing's SVG media part and extension metadata in place.
    UpdateBarcode {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Updated barcode specification.
        spec: BarcodeSpec,
    },
    /// Updates cached values, categories, X/bubble series arrays, and/or name on a chart series,
    /// detaching `<c:externalData>` cleanly so edited data is not overwritten by stale links.
    UpdateChartSeries {
        /// Target chart `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Series data/name update payload.
        update: ChartSeriesUpdate,
    },
    /// Updates or removes `<c:chart>/<c:title>` on a DrawingML chart drawing.
    SetChartTitle {
        /// Target chart `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// `Some(title)` sets chart title text; `None` deletes the title (`autoTitleDeleted="1"`).
        title: Option<String>,
    },
    /// Converts the primary plot of a DrawingML chart cleanly to `kind`.
    SetChartType {
        /// Target chart `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Target chart plot kind.
        kind: ChartPlotKind,
    },
    /// Shows, hides, or repositions `<c:chart>/<c:legend>`.
    SetChartLegend {
        /// Target chart `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Whether the legend is displayed.
        visible: bool,
        /// Optional legend placement (`"b"`, `"t"`, `"l"`, `"r"`, `"tr"`).
        pos: Option<ChartLegendPos>,
    },
    /// Updates scaling bounds, orientation, log base, or title on a chart axis.
    SetChartAxisBounds {
        /// Target chart `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Axis scaling and title update payload.
        update: ChartAxisBoundsUpdate,
    },
    /// Inserts a security-hardened inert OLE binary attachment (`<w:object>`) at `offset` in `paragraph_id`.
    InsertOleObject {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Allowlisted leaf filename (e.g., `"report.pdf"`, `"budget.xlsx"`).
        filename: String,
        /// Raw inert payload bytes (`<= 16 MiB`, never auto-executed).
        bytes: Vec<u8>,
        /// Optional OLE `ProgID` (`None` picks extension default).
        prog_id: Option<String>,
        /// Whether `DrawAspect="Icon"` (`true`) or `DrawAspect="Content"` (`false`) is set.
        display_as_icon: bool,
    },
    /// Inserts an embedded audio/video poster card (`<a:videoFile>` / `<a:audioFile>`) or sanitized online media card.
    InsertEmbeddedMedia {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Local media payload + optional poster or sanitized `https://`/`http://` online media specification.
        spec: EmbeddedMediaSpec,
    },
    /// Updates an existing embedded `<w:object>` or media card (`displayAsIcon`, label, poster, or URL) in place.
    UpdateEmbeddedObject {
        /// Target `<w:object>` or media `<w:drawing>` [`NodeId`].
        node_id: NodeId,
        /// In-place metadata or poster update specification.
        spec: EmbeddedObjectUpdateSpec,
    },
    /// Deletes an embedded `<w:object>` or media `<w:drawing>` and garbage-collects unreferenced parts/relationships.
    DeleteEmbeddedObject {
        /// Target `<w:object>` or `<w:drawing>` [`NodeId`].
        node_id: NodeId,
    },
    /// Enables or disables `<w:trackRevisions/>` in `word/settings.xml`.
    SetTrackRevisions {
        /// Whether change tracking is enabled.
        enabled: bool,
    },
    /// Inserts tracked text wrapped in `<w:ins>` at `offset` within `paragraph_id`.
    InsertTrackedText {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 code-unit insertion offset within projected final paragraph text.
        offset: usize,
        /// Plain text to insert.
        text: String,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Deletes UTF-16 range `[start, end)` under change tracking (`<w:del>` or shrinking same-author `<w:ins>`).
    DeleteTrackedRange {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Start offset in UTF-16 code units.
        start: usize,
        /// End offset in UTF-16 code units.
        end: usize,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Splits `paragraph_id` at `offset` and marks the first paragraph break as tracked `<w:ins/>`.
    SplitParagraphTracked {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Split offset in UTF-16 code units.
        offset: usize,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Marks the paragraph break on `first_paragraph_id` as tracked `<w:del/>` relative to sibling `second_paragraph_id`.
    JoinParagraphsTracked {
        /// First adjacent sibling paragraph [`NodeId`].
        first_paragraph_id: NodeId,
        /// Second adjacent sibling paragraph [`NodeId`].
        second_paragraph_id: NodeId,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Applies run formatting over `[start, end)` and records the prior `<w:rPr>` in `<w:rPrChange>`.
    SetRunPropertiesTracked {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Start offset in UTF-16 code units.
        start: usize,
        /// End offset in UTF-16 code units.
        end: usize,
        /// Direct `<w:rPr>` child properties to apply.
        properties: Vec<OoxmlProperty>,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Applies paragraph formatting and records the prior `<w:pPr>` in `<w:pPrChange>`.
    SetParagraphPropertiesTracked {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Direct `<w:pPr>` child properties to apply.
        properties: Vec<OoxmlProperty>,
        /// Optional update to `<w:suppressLineNumbers/>` (`None` preserves existing).
        suppress_line_numbers: Option<bool>,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Moves `[source_start, source_end)` from `source_paragraph_id` to `target_offset` in
    /// `target_paragraph_id`, emitting paired `moveFromRangeStart`/`moveFrom`/`moveFromRangeEnd` and
    /// `moveToRangeStart`/`moveTo`/`moveToRangeEnd` markers sharing `move_name`.
    MoveTrackedRange {
        /// Source paragraph [`NodeId`].
        source_paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset in `source_paragraph_id`.
        source_start: usize,
        /// Exclusive UTF-16 end offset in `source_paragraph_id`.
        source_end: usize,
        /// Destination paragraph [`NodeId`] (may equal `source_paragraph_id`).
        target_paragraph_id: NodeId,
        /// Destination UTF-16 offset in `target_paragraph_id`.
        target_offset: usize,
        /// Shared `w:name` move identifier (e.g., `"move1"`).
        move_name: String,
        /// Base revision `w:id` (allocates sequential IDs starting here).
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Inserts a tracked table row (`<w:trPr><w:ins/>`) into `table_id` at `row_index`.
    InsertTableRowTracked {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Zero-based insertion row index (`0..=row_count`).
        row_index: usize,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Marks `row_id` as tracked-deleted (`<w:trPr><w:del/>` plus inner deleted runs).
    DeleteTableRowTracked {
        /// Target table row [`NodeId`].
        row_id: NodeId,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Inserts a tracked table cell (`<w:tcPr><w:cellIns/>`) into `row_id` at `cell_index`.
    InsertTableCellTracked {
        /// Target table row [`NodeId`].
        row_id: NodeId,
        /// Zero-based insertion cell index (`0..=cell_count`).
        cell_index: usize,
        /// Optional width in twips.
        width_twips: Option<i32>,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Marks `cell_id` as tracked-deleted (`<w:tcPr><w:cellDel/>` plus inner deleted runs).
    DeleteTableCellTracked {
        /// Target table cell [`NodeId`].
        cell_id: NodeId,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Merges rectangular `cell_ids` in `table_id` while recording `<w:cellMerge>` / `<w:tcPrChange>` / `<w:cellDel>`.
    MergeTableCellsTracked {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Selected cell [`NodeId`]s forming a contiguous grid rectangle.
        cell_ids: Vec<NodeId>,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Updates `<w:tblPr>` and leading header rows with `<w:tblPrChange>` (and `<w:trPrChange>`).
    SetTablePropertiesTracked {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Table property updates.
        spec: TrackedTablePropertiesSpec,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Updates `<w:trPr>` across `row_ids` with `<w:trPrChange>`.
    SetTableRowPropertiesTracked {
        /// Target `<w:tr>` [`NodeId`]s.
        row_ids: Vec<NodeId>,
        /// Table row property updates.
        spec: TrackedTableRowPropertiesSpec,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Updates `<w:tcPr>` across `cell_ids` with `<w:tcPrChange>`.
    SetTableCellPropertiesTracked {
        /// Target `<w:tc>` [`NodeId`]s.
        cell_ids: Vec<NodeId>,
        /// Table cell property updates.
        spec: TrackedTableCellPropertiesSpec,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Updates `w:tblGrid` and cell `w:tcW` with `<w:tblGridChange>` (and `<w:tcPrChange>`).
    SetTableColumnWidthsTracked {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Exact replacement column widths in twips (`len == col_count`).
        widths_twips: Vec<i32>,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Accepts all tracked revisions across the package whose `w:id` belongs to `revision_ids`.
    AcceptRevisionIds {
        /// Revision `w:id` attribute strings to accept.
        revision_ids: BTreeSet<String>,
    },
    /// Rejects all tracked revisions across the package whose `w:id` belongs to `revision_ids`.
    RejectRevisionIds {
        /// Revision `w:id` attribute strings to reject.
        revision_ids: BTreeSet<String>,
    },
    /// Creates a new root comment in `word/comments.xml` and anchors it on `[start, end)` of `anchor_paragraph_id`.
    CreateComment {
        /// Comment `w:id` string.
        comment_id: String,
        /// Comment paragraph `w14:paraId` (8-char uppercase hex).
        para_id: String,
        /// Comment author (`w:author`).
        author: String,
        /// Comment initials (`w:initials`).
        initials: String,
        /// Comment timestamp (`w:date`).
        date: String,
        /// Comment body text.
        text: String,
        /// Anchor paragraph [`NodeId`] in the target story part.
        anchor_paragraph_id: NodeId,
        /// Anchor start offset in UTF-16 code units.
        start: usize,
        /// Anchor end offset in UTF-16 code units.
        end: usize,
    },
    /// Appends a reply comment linked via `parent_para_id` in `word/commentsExtended.xml`.
    ReplyToComment {
        /// Reply comment `w:id` string.
        comment_id: String,
        /// Reply comment paragraph `w14:paraId` (8-char uppercase hex).
        para_id: String,
        /// Parent comment `w14:paraId` / `w15:paraIdParent`.
        parent_para_id: String,
        /// Reply author (`w:author`).
        author: String,
        /// Reply initials (`w:initials`).
        initials: String,
        /// Reply timestamp (`w:date`).
        date: String,
        /// Reply body text.
        text: String,
    },
    /// Updates the body text of an existing comment while preserving its `w14:paraId`.
    EditCommentText {
        /// Target comment `w:id` string.
        comment_id: String,
        /// Replacement comment text.
        text: String,
    },
    /// Updates the `w15:done` flag for `para_id` in `word/commentsExtended.xml`.
    SetCommentDone {
        /// Target comment `w14:paraId` / `w15:paraId`.
        para_id: String,
        /// Resolved state (`true` -> `"1"`, `false` -> `"0"`).
        done: bool,
    },
    /// Deletes all comments and story range/reference markers whose `w:id` belongs to `comment_ids`.
    DeleteCommentThread {
        /// Comment `w:id` values to delete.
        comment_ids: BTreeSet<String>,
    },
    /// Creates a new rich multi-paragraph comment in `word/comments.xml` and anchors it on `[start, end)` of `anchor_paragraph_id`.
    CreateRichComment {
        /// Comment `w:id` string.
        comment_id: String,
        /// Comment paragraph `w14:paraId` (8-char uppercase hex).
        para_id: String,
        /// Comment author (`w:author`).
        author: String,
        /// Comment initials (`w:initials`).
        initials: String,
        /// Comment timestamp (`w:date`).
        date: String,
        /// Structured rich paragraphs.
        paragraphs: Vec<crate::revision_view::CommentRichParagraph>,
        /// Structured `@mention` spans/metadata.
        mentions: Vec<crate::revision_view::CommentMention>,
        /// Optional Word comment task metadata (`w16cex`).
        task: Option<crate::revision_view::CommentTaskState>,
        /// Anchor paragraph [`NodeId`] in the target story part.
        anchor_paragraph_id: NodeId,
        /// Anchor start offset in UTF-16 code units.
        start: usize,
        /// Anchor end offset in UTF-16 code units.
        end: usize,
    },
    /// Appends a rich multi-paragraph reply comment linked via `parent_para_id` in `word/commentsExtended.xml`.
    ReplyToRichComment {
        /// Reply comment `w:id` string.
        comment_id: String,
        /// Reply comment paragraph `w14:paraId` (8-char uppercase hex).
        para_id: String,
        /// Parent comment `w14:paraId` / `w15:paraIdParent`.
        parent_para_id: String,
        /// Reply author (`w:author`).
        author: String,
        /// Reply initials (`w:initials`).
        initials: String,
        /// Reply timestamp (`w:date`).
        date: String,
        /// Structured rich paragraphs.
        paragraphs: Vec<crate::revision_view::CommentRichParagraph>,
        /// Structured `@mention` spans/metadata.
        mentions: Vec<crate::revision_view::CommentMention>,
        /// Optional Word comment task metadata (`w16cex`).
        task: Option<crate::revision_view::CommentTaskState>,
    },
    /// Updates the rich formatted body of an existing comment while preserving its `w14:paraId`.
    EditRichComment {
        /// Target comment `w:id` string.
        comment_id: String,
        /// Replacement structured rich paragraphs.
        paragraphs: Vec<crate::revision_view::CommentRichParagraph>,
        /// Replacement `@mention` spans/metadata.
        mentions: Vec<crate::revision_view::CommentMention>,
    },
    /// Sets or clears task metadata (`w16cex`) for `para_id` in `word/commentsExtensible.xml`.
    SetCommentTask {
        /// Target comment `w14:paraId`.
        para_id: String,
        /// Task state (`None` clears task metadata).
        task: Option<crate::revision_view::CommentTaskState>,
    },
    /// Adds or updates a reaction (`w16cex`) on `para_id` in `word/commentsExtensible.xml`.
    AddCommentReaction {
        /// Target comment `w14:paraId`.
        para_id: String,
        /// Reaction entry to add or update.
        reaction: crate::revision_view::CommentReaction,
    },
    /// Removes a reaction matching `(reaction_type, author)` from `para_id` in `word/commentsExtensible.xml`.
    RemoveCommentReaction {
        /// Target comment `w14:paraId`.
        para_id: String,
        /// Reaction emoji/type token.
        reaction_type: String,
        /// Reaction author display name.
        author: String,
    },
}

impl TreeDocOp {
    /// Returns `true` when this operation is one of the Phase 2 tracked-changes or comment ops.
    #[must_use]
    pub(crate) const fn is_phase2_review_or_comment_op(&self) -> bool {
        self.is_tracked_authoring_op()
            || self.is_comment_op()
            || matches!(
                self,
                Self::SetTrackRevisions { .. }
                    | Self::AcceptRevisionIds { .. }
                    | Self::RejectRevisionIds { .. }
            )
    }

    /// Returns `true` when this operation creates or edits tracked changes inline.
    #[must_use]
    pub(crate) const fn is_tracked_authoring_op(&self) -> bool {
        matches!(
            self,
            Self::InsertTrackedText { .. }
                | Self::DeleteTrackedRange { .. }
                | Self::SplitParagraphTracked { .. }
                | Self::JoinParagraphsTracked { .. }
                | Self::SetRunPropertiesTracked { .. }
                | Self::SetParagraphPropertiesTracked { .. }
                | Self::MoveTrackedRange { .. }
                | Self::InsertTableRowTracked { .. }
                | Self::DeleteTableRowTracked { .. }
                | Self::InsertTableCellTracked { .. }
                | Self::DeleteTableCellTracked { .. }
                | Self::MergeTableCellsTracked { .. }
                | Self::SetTablePropertiesTracked { .. }
                | Self::SetTableRowPropertiesTracked { .. }
                | Self::SetTableCellPropertiesTracked { .. }
                | Self::SetTableColumnWidthsTracked { .. }
        )
    }

    /// Returns `true` when this operation creates, modifies, or deletes comments.
    #[must_use]
    pub(crate) const fn is_comment_op(&self) -> bool {
        matches!(
            self,
            Self::CreateComment { .. }
                | Self::ReplyToComment { .. }
                | Self::EditCommentText { .. }
                | Self::SetCommentDone { .. }
                | Self::DeleteCommentThread { .. }
                | Self::CreateRichComment { .. }
                | Self::ReplyToRichComment { .. }
                | Self::EditRichComment { .. }
                | Self::SetCommentTask { .. }
                | Self::AddCommentReaction { .. }
                | Self::RemoveCommentReaction { .. }
        )
    }

    /// Returns `true` when this operation mutates package-wide state across parts and should undo atomically at package level.
    #[must_use]
    pub(crate) const fn is_package_wide_review_or_comment(&self) -> bool {
        self.is_comment_op()
            || matches!(
                self,
                Self::SetTrackRevisions { .. }
                    | Self::AcceptRevisionIds { .. }
                    | Self::RejectRevisionIds { .. }
            )
    }
}
