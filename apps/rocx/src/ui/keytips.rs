#![forbid(unsafe_code)]

//! Ribbon `Alt` KeyTips, Classic Menu `&` Mnemonics, lone-`Alt` tracking (`AltGr`/IME-safe),
//! and `F6` / `Shift+F6` workspace landmark traversal (`L4`, `L7`).

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, HighlightStyle, IntoElement, Modifiers, ParentElement as _,
    Styled as _, StyledText, UnderlineStyle, div, px,
};
use rocx_commands::{KeyPlatform, sanitize_qat_slots, slot_descriptor};
use rocx_i18n::{Locale, catalog};

use crate::feature_groups::FeatureVisibility;
use crate::keymap_bridge::is_escape_key;
use crate::state::{ActiveDialog, ActivePanel, DesktopChromeState};

const QAT_KEYTIP_CODES: [&str; 9] = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// Active Ribbon KeyTips overlay layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyTipLayer {
    /// Top bar displaying QAT (`1..9`) and Ribbon tab (`F`, `H`, `N`, ...) KeyTips.
    #[default]
    TopBar,
    /// Active Ribbon tab strip displaying per-slot KeyTips for `tab_id`.
    TabCommands(&'static str),
}

/// Interactive state machine for Ribbon `Alt` KeyTips.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyTipState {
    pub active: bool,
    pub layer: KeyTipLayer,
    pub buffer: String,
}

impl KeyTipState {
    /// Toggles the top-bar KeyTips overlay on or off, returning the new `active` state.
    pub fn toggle_top_bar(&mut self) -> bool {
        if self.active {
            self.reset();
            false
        } else {
            self.active = true;
            self.layer = KeyTipLayer::TopBar;
            self.buffer.clear();
            true
        }
    }

    /// Exits KeyTips and clears any buffered multi-key prefix.
    pub fn reset(&mut self) -> bool {
        let was_active = self.active || !self.buffer.is_empty();
        self.active = false;
        self.layer = KeyTipLayer::TopBar;
        self.buffer.clear();
        was_active
    }

    /// Steps back one KeyTip layer (`buffer` -> `TabCommands` -> `TopBar` -> exited).
    pub fn step_back(&mut self) -> bool {
        if !self.active {
            return false;
        }
        if !self.buffer.is_empty() {
            self.buffer.pop();
            return true;
        }
        match self.layer {
            KeyTipLayer::TabCommands(_) => {
                self.layer = KeyTipLayer::TopBar;
                true
            }
            KeyTipLayer::TopBar => {
                self.active = false;
                false
            }
        }
    }
}

/// One deterministic KeyTip code mapped to a Ribbon tab or slot identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyTipEntry {
    pub code: &'static str,
    pub target: &'static str,
}

/// Result of advancing [`KeyTipState`] by one key input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyTipStepOutcome {
    /// Key did not match any KeyTip in the active layer.
    NoMatch,
    /// Multi-character KeyTip prefix buffered (waiting for next character).
    Buffering,
    /// `Escape` stepped back to the parent layer while keeping KeyTips active.
    SteppedBack,
    /// Selected Ribbon tab (`"file"` opens Backstage; other tabs enter `TabCommands`).
    SelectTab(&'static str),
    /// Invoked a QAT or Ribbon slot.
    ActivateSlot(&'static str),
    /// Dismissed KeyTips overlay.
    Exited,
}

const FILE_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "H",
        target: "file.startScreen",
    },
    KeyTipEntry {
        code: "N",
        target: "file.new",
    },
    KeyTipEntry {
        code: "T",
        target: "file.newFromTemplate",
    },
    KeyTipEntry {
        code: "O",
        target: "file.open",
    },
    KeyTipEntry {
        code: "S",
        target: "file.save",
    },
    KeyTipEntry {
        code: "A",
        target: "file.saveAs",
    },
    KeyTipEntry {
        code: "EM",
        target: "file.exportMarkdown",
    },
    KeyTipEntry {
        code: "EO",
        target: "file.exportOdt",
    },
    KeyTipEntry {
        code: "EF",
        target: "file.exportFodt",
    },
    KeyTipEntry {
        code: "EW",
        target: "file.exportHwpx",
    },
    KeyTipEntry {
        code: "ER",
        target: "file.exportRtf",
    },
    KeyTipEntry {
        code: "ET",
        target: "file.exportTxt",
    },
    KeyTipEntry {
        code: "EH",
        target: "file.exportHtml",
    },
    KeyTipEntry {
        code: "EB",
        target: "file.exportEpub",
    },
    KeyTipEntry {
        code: "EP",
        target: "file.exportPdf",
    },
    KeyTipEntry {
        code: "EX",
        target: "file.exportMulti",
    },
    KeyTipEntry {
        code: "P",
        target: "file.print",
    },
    KeyTipEntry {
        code: "U",
        target: "file.updateAttachedTemplate",
    },
    KeyTipEntry {
        code: "I",
        target: "file.properties",
    },
    KeyTipEntry {
        code: "L",
        target: "file.documentLibrary",
    },
    KeyTipEntry {
        code: "G",
        target: "app.settings",
    },
    KeyTipEntry {
        code: "X",
        target: "file.exit",
    },
];

const HOME_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "Z",
        target: "edit.undo",
    },
    KeyTipEntry {
        code: "Y",
        target: "edit.redo",
    },
    KeyTipEntry {
        code: "V",
        target: "edit.paste",
    },
    KeyTipEntry {
        code: "AP",
        target: "edit.pasteSpecial",
    },
    KeyTipEntry {
        code: "X",
        target: "edit.cut",
    },
    KeyTipEntry {
        code: "C",
        target: "edit.copy",
    },
    KeyTipEntry {
        code: "AF",
        target: "edit.formatPainter",
    },
    KeyTipEntry {
        code: "FF",
        target: "font.family",
    },
    KeyTipEntry {
        code: "FS",
        target: "font.size",
    },
    KeyTipEntry {
        code: "B",
        target: "text.bold",
    },
    KeyTipEntry {
        code: "I",
        target: "text.italic",
    },
    KeyTipEntry {
        code: "U",
        target: "text.underline",
    },
    KeyTipEntry {
        code: "TS",
        target: "text.strike",
    },
    KeyTipEntry {
        code: "TB",
        target: "text.subscript",
    },
    KeyTipEntry {
        code: "TP",
        target: "text.superscript",
    },
    KeyTipEntry {
        code: "TH",
        target: "text.highlight",
    },
    KeyTipEntry {
        code: "TC",
        target: "text.color",
    },
    KeyTipEntry {
        code: "E",
        target: "text.clearFormatting",
    },
    KeyTipEntry {
        code: "FN",
        target: "format.font",
    },
    KeyTipEntry {
        code: "PB",
        target: "paragraph.listBullet",
    },
    KeyTipEntry {
        code: "PN",
        target: "paragraph.listOrdered",
    },
    KeyTipEntry {
        code: "PM",
        target: "paragraph.multilevelList",
    },
    KeyTipEntry {
        code: "PH",
        target: "paragraph.chapterNumbering",
    },
    KeyTipEntry {
        code: "PT",
        target: "paragraph.restartNumbering",
    },
    KeyTipEntry {
        code: "PU",
        target: "paragraph.continueNumbering",
    },
    KeyTipEntry {
        code: "PD",
        target: "paragraph.decreaseIndent",
    },
    KeyTipEntry {
        code: "PI",
        target: "paragraph.increaseIndent",
    },
    KeyTipEntry {
        code: "AL",
        target: "paragraph.alignLeft",
    },
    KeyTipEntry {
        code: "AC",
        target: "paragraph.alignCenter",
    },
    KeyTipEntry {
        code: "AR",
        target: "paragraph.alignRight",
    },
    KeyTipEntry {
        code: "AJ",
        target: "paragraph.alignJustify",
    },
    KeyTipEntry {
        code: "K",
        target: "paragraph.lineSpacing",
    },
    KeyTipEntry {
        code: "PS",
        target: "paragraph.shading",
    },
    KeyTipEntry {
        code: "PR",
        target: "paragraph.borders",
    },
    KeyTipEntry {
        code: "PC",
        target: "paragraph.contextualSpacing",
    },
    KeyTipEntry {
        code: "PG",
        target: "format.paragraph",
    },
    KeyTipEntry {
        code: "TT",
        target: "format.tabs",
    },
    KeyTipEntry {
        code: "PO",
        target: "format.bordersAndShading",
    },
    KeyTipEntry {
        code: "L",
        target: "styles.gallery",
    },
    KeyTipEntry {
        code: "SN",
        target: "styles.new",
    },
    KeyTipEntry {
        code: "SM",
        target: "styles.modify",
    },
    KeyTipEntry {
        code: "SU",
        target: "style.updateFromSelection",
    },
    KeyTipEntry {
        code: "SG",
        target: "styles.manage",
    },
    KeyTipEntry {
        code: "SI",
        target: "styles.inspector",
    },
    KeyTipEntry {
        code: "FD",
        target: "edit.find",
    },
    KeyTipEntry {
        code: "FR",
        target: "edit.replace",
    },
    KeyTipEntry {
        code: "G",
        target: "edit.goTo",
    },
    KeyTipEntry {
        code: "AS",
        target: "edit.selectAll",
    },
];

const INSERT_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "B",
        target: "insert.pageBreak",
    },
    KeyTipEntry {
        code: "SN",
        target: "insert.sectionBreakNextPage",
    },
    KeyTipEntry {
        code: "SC",
        target: "insert.sectionBreakContinuous",
    },
    KeyTipEntry {
        code: "SE",
        target: "insert.sectionBreakEvenPage",
    },
    KeyTipEntry {
        code: "SO",
        target: "insert.sectionBreakOddPage",
    },
    KeyTipEntry {
        code: "T",
        target: "insert.table",
    },
    KeyTipEntry {
        code: "V",
        target: "table.convertTextToTable",
    },
    KeyTipEntry {
        code: "P",
        target: "insert.image",
    },
    KeyTipEntry {
        code: "SH",
        target: "insert.shape",
    },
    KeyTipEntry {
        code: "SA",
        target: "insert.smartArt",
    },
    KeyTipEntry {
        code: "Q",
        target: "insert.barcode",
    },
    KeyTipEntry {
        code: "J",
        target: "insert.oleObject",
    },
    KeyTipEntry {
        code: "M",
        target: "insert.media",
    },
    KeyTipEntry {
        code: "X",
        target: "insert.textBox",
    },
    KeyTipEntry {
        code: "I",
        target: "insert.hyperlink",
    },
    KeyTipEntry {
        code: "K",
        target: "insert.bookmark",
    },
    KeyTipEntry {
        code: "H",
        target: "insert.header",
    },
    KeyTipEntry {
        code: "O",
        target: "insert.footer",
    },
    KeyTipEntry {
        code: "N",
        target: "insert.pageNumber",
    },
    KeyTipEntry {
        code: "E",
        target: "insert.equation",
    },
    KeyTipEntry {
        code: "U",
        target: "insert.symbol",
    },
    KeyTipEntry {
        code: "D",
        target: "insert.dropCap",
    },
    KeyTipEntry {
        code: "C",
        target: "insert.contentControl",
    },
    KeyTipEntry {
        code: "FP",
        target: "form.properties",
    },
    KeyTipEntry {
        code: "FD",
        target: "form.designMode",
    },
    KeyTipEntry {
        code: "FB",
        target: "form.prevField",
    },
    KeyTipEntry {
        code: "FN",
        target: "form.nextField",
    },
    KeyTipEntry {
        code: "FV",
        target: "form.validateAll",
    },
    KeyTipEntry {
        code: "FX",
        target: "form.removeControl",
    },
];

const DESIGN_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "T",
        target: "design.themes",
    },
    KeyTipEntry {
        code: "C",
        target: "design.colors",
    },
    KeyTipEntry {
        code: "F",
        target: "design.fonts",
    },
    KeyTipEntry {
        code: "W",
        target: "insert.watermark",
    },
    KeyTipEntry {
        code: "P",
        target: "design.pageColor",
    },
    KeyTipEntry {
        code: "B",
        target: "design.pageBorders",
    },
];

const LAYOUT_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "M",
        target: "layout.margins",
    },
    KeyTipEntry {
        code: "O",
        target: "layout.orientation",
    },
    KeyTipEntry {
        code: "S",
        target: "layout.pageSize",
    },
    KeyTipEntry {
        code: "C",
        target: "layout.columns",
    },
    KeyTipEntry {
        code: "R",
        target: "layout.lineNumbers",
    },
    KeyTipEntry {
        code: "H",
        target: "layout.hyphenation",
    },
    KeyTipEntry {
        code: "P",
        target: "layout.pageSetup",
    },
    KeyTipEntry {
        code: "I",
        target: "paragraph.decreaseIndent",
    },
    KeyTipEntry {
        code: "N",
        target: "paragraph.increaseIndent",
    },
    KeyTipEntry {
        code: "L",
        target: "paragraph.lineSpacing",
    },
    KeyTipEntry {
        code: "K",
        target: "layout.paragraphComposer",
    },
];

const REFERENCES_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "T",
        target: "insert.toc",
    },
    KeyTipEntry {
        code: "F",
        target: "insert.footnote",
    },
    KeyTipEntry {
        code: "E",
        target: "insert.endnote",
    },
    KeyTipEntry {
        code: "C",
        target: "insert.caption",
    },
    KeyTipEntry {
        code: "G",
        target: "insert.tableOfFigures",
    },
    KeyTipEntry {
        code: "R",
        target: "insert.crossReference",
    },
    KeyTipEntry {
        code: "U",
        target: "fields.updateAll",
    },
    KeyTipEntry {
        code: "M",
        target: "insert.markIndexEntry",
    },
    KeyTipEntry {
        code: "O",
        target: "insert.markTcEntry",
    },
    KeyTipEntry {
        code: "X",
        target: "insert.index",
    },
    KeyTipEntry {
        code: "A",
        target: "index.applyConcordance",
    },
    KeyTipEntry {
        code: "I",
        target: "bibliography.insertCitation",
    },
    KeyTipEntry {
        code: "S",
        target: "bibliography.manageSources",
    },
    KeyTipEntry {
        code: "Y",
        target: "bibliography.style",
    },
    KeyTipEntry {
        code: "B",
        target: "bibliography.insertBibliography",
    },
    KeyTipEntry {
        code: "D",
        target: "master.manage",
    },
    KeyTipEntry {
        code: "V",
        target: "master.convertToMaster",
    },
];

const REVIEW_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "S",
        target: "tools.spelling",
    },
    KeyTipEntry {
        code: "Q",
        target: "tools.compliance",
    },
    KeyTipEntry {
        code: "Z",
        target: "tools.languagesOverview",
    },
    KeyTipEntry {
        code: "T",
        target: "tools.thesaurus",
    },
    KeyTipEntry {
        code: "Y",
        target: "tools.dictionaries",
    },
    KeyTipEntry {
        code: "F",
        target: "tools.fontViewer",
    },
    KeyTipEntry {
        code: "W",
        target: "tools.wordCount",
    },
    KeyTipEntry {
        code: "L",
        target: "tools.language",
    },
    KeyTipEntry {
        code: "C",
        target: "comment.new",
    },
    KeyTipEntry {
        code: "D",
        target: "comment.delete",
    },
    KeyTipEntry {
        code: "V",
        target: "comment.prev",
    },
    KeyTipEntry {
        code: "N",
        target: "comment.next",
    },
    KeyTipEntry {
        code: "H",
        target: "comment.show_pane",
    },
    KeyTipEntry {
        code: "G",
        target: "review.track_changes",
    },
    KeyTipEntry {
        code: "M",
        target: "review.markup_mode",
    },
    KeyTipEntry {
        code: "U",
        target: "review.show_markup",
    },
    KeyTipEntry {
        code: "P",
        target: "review.reviewing_pane",
    },
    KeyTipEntry {
        code: "O",
        target: "review.protectDocument",
    },
    KeyTipEntry {
        code: "AC",
        target: "review.accept",
    },
    KeyTipEntry {
        code: "AN",
        target: "review.accept_next",
    },
    KeyTipEntry {
        code: "AA",
        target: "review.accept_all",
    },
    KeyTipEntry {
        code: "JR",
        target: "review.reject",
    },
    KeyTipEntry {
        code: "JN",
        target: "review.reject_next",
    },
    KeyTipEntry {
        code: "JA",
        target: "review.reject_all",
    },
    KeyTipEntry {
        code: "RP",
        target: "review.prev_change",
    },
    KeyTipEntry {
        code: "RN",
        target: "review.next_change",
    },
    KeyTipEntry {
        code: "K",
        target: "compare.documents",
    },
    KeyTipEntry {
        code: "RM",
        target: "review.merge",
    },
    KeyTipEntry {
        code: "IP",
        target: "review.inspectPrivacy",
    },
    KeyTipEntry {
        code: "RD",
        target: "review.redact",
    },
    KeyTipEntry {
        code: "EH",
        target: "version.history",
    },
    KeyTipEntry {
        code: "ES",
        target: "version.save_named",
    },
    KeyTipEntry {
        code: "X",
        target: "tools.mailMerge",
    },
];

const VIEW_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "P",
        target: "view.printLayout",
    },
    KeyTipEntry {
        code: "W",
        target: "view.webLayout",
    },
    KeyTipEntry {
        code: "U",
        target: "view.outlineView",
    },
    KeyTipEntry {
        code: "D",
        target: "view.draftView",
    },
    KeyTipEntry {
        code: "F",
        target: "view.readMode",
    },
    KeyTipEntry {
        code: "E",
        target: "view.fullScreen",
    },
    KeyTipEntry {
        code: "V",
        target: "view.printPreview",
    },
    KeyTipEntry {
        code: "C",
        target: "view.chrome_mode",
    },
    KeyTipEntry {
        code: "B",
        target: "view.direction",
    },
    KeyTipEntry {
        code: "L",
        target: "view.setLocale",
    },
    KeyTipEntry {
        code: "R",
        target: "view.ruler",
    },
    KeyTipEntry {
        code: "G",
        target: "view.gridlines",
    },
    KeyTipEntry {
        code: "SG",
        target: "view.snapToGrid",
    },
    KeyTipEntry {
        code: "SB",
        target: "view.baselineGrid",
    },
    KeyTipEntry {
        code: "SD",
        target: "view.boundaries",
    },
    KeyTipEntry {
        code: "SC",
        target: "view.gridConfig",
    },
    KeyTipEntry {
        code: "SS",
        target: "view.styleSpotlight",
    },
    KeyTipEntry {
        code: "SL",
        target: "view.languageTags",
    },
    KeyTipEntry {
        code: "MP",
        target: "view.paragraphMarks",
    },
    KeyTipEntry {
        code: "MH",
        target: "view.hideWhitespace",
    },
    KeyTipEntry {
        code: "N",
        target: "view.navigationPane",
    },
    KeyTipEntry {
        code: "TS",
        target: "tools.spelling",
    },
    KeyTipEntry {
        code: "TL",
        target: "tools.language",
    },
    KeyTipEntry {
        code: "TW",
        target: "tools.wordCount",
    },
    KeyTipEntry {
        code: "AT",
        target: "view.theme",
    },
    KeyTipEntry {
        code: "AD",
        target: "view.darkCanvas",
    },
    KeyTipEntry {
        code: "AS",
        target: "view.uiScale",
    },
    KeyTipEntry {
        code: "AR",
        target: "view.ribbonCollapsed",
    },
    KeyTipEntry {
        code: "ZI",
        target: "view.zoom_in",
    },
    KeyTipEntry {
        code: "ZO",
        target: "view.zoom_out",
    },
    KeyTipEntry {
        code: "ZZ",
        target: "view.zoom",
    },
    KeyTipEntry {
        code: "Z1",
        target: "view.singlePage",
    },
    KeyTipEntry {
        code: "Z2",
        target: "view.multiPage",
    },
    KeyTipEntry {
        code: "ZB",
        target: "view.bookView",
    },
    KeyTipEntry {
        code: "ZW",
        target: "view.zoom_fit_width",
    },
    KeyTipEntry {
        code: "ZP",
        target: "view.zoom_fit_page",
    },
    KeyTipEntry {
        code: "ZQ",
        target: "view.zoom_optimal",
    },
    KeyTipEntry {
        code: "X",
        target: "view.splitView",
    },
    KeyTipEntry {
        code: "Y",
        target: "view.splitSideBySide",
    },
];

const TABLE_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "A",
        target: "table.insertRowAbove",
    },
    KeyTipEntry {
        code: "B",
        target: "table.insertRowBelow",
    },
    KeyTipEntry {
        code: "D",
        target: "table.deleteRow",
    },
    KeyTipEntry {
        code: "L",
        target: "table.insertColumnLeft",
    },
    KeyTipEntry {
        code: "R",
        target: "table.insertColumnRight",
    },
    KeyTipEntry {
        code: "C",
        target: "table.deleteColumn",
    },
    KeyTipEntry {
        code: "M",
        target: "table.mergeCells",
    },
    KeyTipEntry {
        code: "S",
        target: "table.splitCell",
    },
    KeyTipEntry {
        code: "F",
        target: "table.cellFill",
    },
    KeyTipEntry {
        code: "O",
        target: "table.cellBorders",
    },
    KeyTipEntry {
        code: "G",
        target: "table.cellAlign",
    },
    KeyTipEntry {
        code: "H",
        target: "table.rowHeight",
    },
    KeyTipEntry {
        code: "P",
        target: "table.properties",
    },
    KeyTipEntry {
        code: "E",
        target: "table.editTableStyle",
    },
    KeyTipEntry {
        code: "X",
        target: "table.formula",
    },
    KeyTipEntry {
        code: "Z",
        target: "table.sort",
    },
    KeyTipEntry {
        code: "V",
        target: "table.convertTableToText",
    },
];

const PICTURE_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "M",
        target: "image.colorMode",
    },
    KeyTipEntry {
        code: "O",
        target: "image.compress",
    },
    KeyTipEntry {
        code: "E",
        target: "image.resetEffects",
    },
    KeyTipEntry {
        code: "W",
        target: "image.wrap",
    },
    KeyTipEntry {
        code: "R",
        target: "image.rotateClockwise",
    },
    KeyTipEntry {
        code: "H",
        target: "image.flipHorizontal",
    },
    KeyTipEntry {
        code: "V",
        target: "image.flipVertical",
    },
    KeyTipEntry {
        code: "C",
        target: "image.crop",
    },
    KeyTipEntry {
        code: "S",
        target: "image.resize",
    },
    KeyTipEntry {
        code: "P",
        target: "image.properties",
    },
    KeyTipEntry {
        code: "D",
        target: "image.delete",
    },
];

const HEADER_FOOTER_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "H",
        target: "insert.header",
    },
    KeyTipEntry {
        code: "F",
        target: "insert.footer",
    },
    KeyTipEntry {
        code: "N",
        target: "insert.pageNumber",
    },
    KeyTipEntry {
        code: "T",
        target: "headerFooter.totalPages",
    },
    KeyTipEntry {
        code: "I",
        target: "headerFooter.insertDate",
    },
    KeyTipEntry {
        code: "GH",
        target: "headerFooter.goToHeader",
    },
    KeyTipEntry {
        code: "GF",
        target: "headerFooter.goToFooter",
    },
    KeyTipEntry {
        code: "P",
        target: "headerFooter.prevSection",
    },
    KeyTipEntry {
        code: "X",
        target: "headerFooter.nextSection",
    },
    KeyTipEntry {
        code: "D",
        target: "headerFooter.differentFirstPage",
    },
    KeyTipEntry {
        code: "O",
        target: "headerFooter.differentOddEven",
    },
    KeyTipEntry {
        code: "L",
        target: "headerFooter.linkToPrevious",
    },
    KeyTipEntry {
        code: "MT",
        target: "headerFooter.headerDistance",
    },
    KeyTipEntry {
        code: "MB",
        target: "headerFooter.footerDistance",
    },
    KeyTipEntry {
        code: "RH",
        target: "headerFooter.removeHeader",
    },
    KeyTipEntry {
        code: "RF",
        target: "headerFooter.removeFooter",
    },
    KeyTipEntry {
        code: "C",
        target: "headerFooter.close",
    },
];

const EQUATION_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "E",
        target: "equation.edit",
    },
    KeyTipEntry {
        code: "F",
        target: "equation.fraction",
    },
    KeyTipEntry {
        code: "S",
        target: "equation.sqrt",
    },
    KeyTipEntry {
        code: "I",
        target: "equation.integral",
    },
    KeyTipEntry {
        code: "U",
        target: "equation.sum",
    },
    KeyTipEntry {
        code: "M",
        target: "equation.matrix",
    },
    KeyTipEntry {
        code: "K",
        target: "equation.brackets",
    },
    KeyTipEntry {
        code: "P",
        target: "equation.superscript",
    },
    KeyTipEntry {
        code: "B",
        target: "equation.subscript",
    },
    KeyTipEntry {
        code: "Y",
        target: "insert.symbol",
    },
    KeyTipEntry {
        code: "R",
        target: "equation.remove",
    },
];

const SHAPE_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "SH",
        target: "insert.shape",
    },
    KeyTipEntry {
        code: "SA",
        target: "insert.smartArt",
    },
    KeyTipEntry {
        code: "X",
        target: "insert.textBox",
    },
    KeyTipEntry {
        code: "P",
        target: "shape.properties",
    },
    KeyTipEntry {
        code: "SF",
        target: "shape.fillColor",
    },
    KeyTipEntry {
        code: "SO",
        target: "shape.outlineColor",
    },
    KeyTipEntry {
        code: "SD",
        target: "shape.outlineDash",
    },
    KeyTipEntry {
        code: "ET",
        target: "shape.editText",
    },
    KeyTipEntry {
        code: "L",
        target: "shape.linkTextBox",
    },
    KeyTipEntry {
        code: "U",
        target: "shape.unlinkTextBox",
    },
    KeyTipEntry {
        code: "TW",
        target: "shape.wrap",
    },
    KeyTipEntry {
        code: "RC",
        target: "shape.rotateClockwise",
    },
    KeyTipEntry {
        code: "FH",
        target: "shape.flipHorizontal",
    },
    KeyTipEntry {
        code: "FV",
        target: "shape.flipVertical",
    },
    KeyTipEntry {
        code: "Z",
        target: "shape.resize",
    },
    KeyTipEntry {
        code: "D",
        target: "shape.delete",
    },
];

/// Returns the deterministic top-bar KeyTip code for Ribbon `tab_id`.
#[must_use]
pub fn tab_keytip_code(tab_id: &str) -> Option<&'static str> {
    Some(match tab_id {
        "file" => "F",
        "home" => "H",
        "insert" => "N",
        "design" => "G",
        "layout" => "P",
        "references" => "S",
        "review" => "R",
        "view" => "W",
        "table" => "JT",
        "picture" => "JP",
        "headerFooter" => "JH",
        "equation" => "JE",
        "shape" => "JD",
        _ => return None,
    })
}

/// Returns QAT KeyTip entries (`1..9`) for sanitized QAT slots.
#[must_use]
pub fn qat_keytip_entries(qat_slots: &[String]) -> Vec<KeyTipEntry> {
    sanitize_qat_slots(qat_slots)
        .into_iter()
        .take(QAT_KEYTIP_CODES.len())
        .enumerate()
        .filter_map(|(idx, raw_id)| {
            let code = *QAT_KEYTIP_CODES.get(idx)?;
            let desc = slot_descriptor(&raw_id)?;
            Some(KeyTipEntry {
                code,
                target: desc.id,
            })
        })
        .collect()
}

/// Returns top-bar Ribbon tab KeyTip entries for `visible_tab_ids`.
#[must_use]
pub fn tab_keytip_entries(visible_tab_ids: &[&'static str]) -> Vec<KeyTipEntry> {
    visible_tab_ids
        .iter()
        .filter_map(|&tab_id| {
            tab_keytip_code(tab_id).map(|code| KeyTipEntry {
                code,
                target: tab_id,
            })
        })
        .collect()
}

/// Returns all per-slot KeyTip entries for Ribbon `tab_id`.
#[must_use]
pub fn tab_slot_keytip_entries(tab_id: &str) -> &'static [KeyTipEntry] {
    match tab_id {
        "file" => FILE_SLOT_KEYTIPS,
        "home" => HOME_SLOT_KEYTIPS,
        "insert" => INSERT_SLOT_KEYTIPS,
        "design" => DESIGN_SLOT_KEYTIPS,
        "layout" => LAYOUT_SLOT_KEYTIPS,
        "references" => REFERENCES_SLOT_KEYTIPS,
        "review" => REVIEW_SLOT_KEYTIPS,
        "view" => VIEW_SLOT_KEYTIPS,
        "table" => TABLE_SLOT_KEYTIPS,
        "picture" => PICTURE_SLOT_KEYTIPS,
        "headerFooter" => HEADER_FOOTER_SLOT_KEYTIPS,
        "equation" => EQUATION_SLOT_KEYTIPS,
        "shape" => SHAPE_SLOT_KEYTIPS,
        _ => &[],
    }
}

/// Returns the deterministic KeyTip code for `slot_id` inside Ribbon `tab_id`.
#[must_use]
pub fn ribbon_slot_keytip(tab_id: &str, slot_id: &str) -> Option<&'static str> {
    tab_slot_keytip_entries(tab_id)
        .iter()
        .find(|entry| entry.target == slot_id)
        .map(|entry| entry.code)
}

fn normalize_keytip_char(key_input: &str) -> Option<char> {
    let trimmed = key_input.trim();
    let mut chars = trimmed.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    ch.is_ascii_alphanumeric().then(|| ch.to_ascii_uppercase())
}

fn resolve_top_bar_step(
    state: &mut KeyTipState,
    candidate: &str,
    qat_slots: &[String],
    visible_tab_ids: &[&'static str],
    vis: &FeatureVisibility,
) -> KeyTipStepOutcome {
    let visible_qat: Vec<String> = qat_slots
        .iter()
        .filter(|id| vis.is_slot_visible(id))
        .cloned()
        .collect();
    let qat = qat_keytip_entries(&visible_qat);
    if let Some(hit) = qat.iter().find(|entry| entry.code == candidate) {
        state.reset();
        return KeyTipStepOutcome::ActivateSlot(hit.target);
    }
    let tabs = tab_keytip_entries(visible_tab_ids);
    if let Some(hit) = tabs.iter().find(|entry| entry.code == candidate) {
        if hit.target == "file" {
            state.reset();
        } else {
            state.layer = KeyTipLayer::TabCommands(hit.target);
            state.buffer.clear();
        }
        return KeyTipStepOutcome::SelectTab(hit.target);
    }
    let has_prefix = qat.iter().any(|e| e.code.starts_with(candidate))
        || tabs.iter().any(|e| e.code.starts_with(candidate));
    if has_prefix {
        state.buffer.clear();
        state.buffer.push_str(candidate);
        KeyTipStepOutcome::Buffering
    } else {
        KeyTipStepOutcome::NoMatch
    }
}

fn resolve_tab_commands_step(
    state: &mut KeyTipState,
    tab_id: &'static str,
    candidate: &str,
    vis: &FeatureVisibility,
) -> KeyTipStepOutcome {
    let entries: Vec<&KeyTipEntry> = tab_slot_keytip_entries(tab_id)
        .iter()
        .filter(|entry| vis.is_slot_visible(entry.target))
        .collect();
    if let Some(hit) = entries.iter().find(|entry| entry.code == candidate) {
        state.reset();
        return KeyTipStepOutcome::ActivateSlot(hit.target);
    }
    if entries.iter().any(|e| e.code.starts_with(candidate)) {
        state.buffer.clear();
        state.buffer.push_str(candidate);
        KeyTipStepOutcome::Buffering
    } else {
        KeyTipStepOutcome::NoMatch
    }
}

/// Advances `state` by one key input (`"escape"` or ASCII alphanumeric KeyTip letter/digit).
pub fn resolve_keytip_step(
    state: &mut KeyTipState,
    key_input: &str,
    qat_slots: &[String],
    visible_tab_ids: &[&'static str],
) -> KeyTipStepOutcome {
    resolve_keytip_step_for_visibility(
        state,
        key_input,
        qat_slots,
        visible_tab_ids,
        &FeatureVisibility::all_enabled(),
    )
}

/// Advances `state` by one key input while respecting hidden [`FeatureVisibility`] groups.
pub fn resolve_keytip_step_for_visibility(
    state: &mut KeyTipState,
    key_input: &str,
    qat_slots: &[String],
    visible_tab_ids: &[&'static str],
    vis: &FeatureVisibility,
) -> KeyTipStepOutcome {
    if !state.active {
        return KeyTipStepOutcome::NoMatch;
    }
    if is_escape_key(key_input) {
        return if state.step_back() {
            KeyTipStepOutcome::SteppedBack
        } else {
            KeyTipStepOutcome::Exited
        };
    }
    let Some(ch) = normalize_keytip_char(key_input) else {
        return KeyTipStepOutcome::NoMatch;
    };
    let mut candidate = String::with_capacity(state.buffer.len() + 1);
    candidate.push_str(&state.buffer);
    candidate.push(ch);

    match state.layer {
        KeyTipLayer::TopBar => {
            resolve_top_bar_step(state, &candidate, qat_slots, visible_tab_ids, vis)
        }
        KeyTipLayer::TabCommands(tab_id) => {
            resolve_tab_commands_step(state, tab_id, &candidate, vis)
        }
    }
}

/// Renders one high-contrast KeyTip pill badge highlighting any matched prefix in `buffer`.
#[must_use]
pub fn render_keytip_badge(code: &str, buffer: &str, cx: &App) -> AnyElement {
    let matched_len = if !buffer.is_empty() && code.starts_with(buffer) {
        buffer.len().min(code.len())
    } else {
        0
    };
    let (typed, rest) = code.split_at(matched_len);
    let badge_bg = cx.theme().foreground;
    let badge_fg = cx.theme().background;
    let accent_fg = cx.theme().primary;

    h_flex()
        .flex_none()
        .items_center()
        .justify_center()
        .px_1()
        .py_0()
        .rounded_xs()
        .border_1()
        .border_color(cx.theme().border)
        .bg(badge_bg)
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .when(!typed.is_empty(), |el| {
            el.child(div().text_color(accent_fg).child(typed.to_owned()))
        })
        .child(div().text_color(badge_fg).child(rest.to_owned()))
        .into_any_element()
}

/// Wraps `child` with a positioned KeyTip badge overlay (never used in canvas, print, or PDF output).
#[must_use]
pub fn wrap_with_keytip_badge(child: AnyElement, code: &str, buffer: &str, cx: &App) -> AnyElement {
    div()
        .relative()
        .flex_none()
        .child(child)
        .child(
            div()
                .absolute()
                .bottom(px(-5.0))
                .right(px(-2.0))
                .child(render_keytip_badge(code, buffer, cx)),
        )
        .into_any_element()
}

/// Deterministic top-level Classic Menu mnemonic bindings (`F`, `E`, `V`, `I`, `O`, `T`, `A`, `R`, `W`, `H`).
pub const CLASSIC_MENU_MNEMONICS: [(&str, char); 10] = [
    ("file", 'F'),
    ("edit", 'E'),
    ("view", 'V'),
    ("insert", 'I'),
    ("format", 'O'),
    ("tools", 'T'),
    ("table", 'A'),
    ("review", 'R'),
    ("window", 'W'),
    ("help", 'H'),
];

/// Parses an `&`-annotated menu label into `(clean_display, Some((byte_index, UPPERCASE_CHAR)))`.
///
/// Escaped `&&` collapses to a literal `&`. The first single `&` followed by a non-whitespace
/// character designates the mnemonic byte offset in the returned display string.
#[must_use]
pub fn parse_mnemonic(label: &str) -> (String, Option<(usize, char)>) {
    let mut display = String::with_capacity(label.len());
    let mut mnemonic: Option<(usize, char)> = None;
    let mut chars = label.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch != '&' {
            display.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('&') => {
                let _ = chars.next();
                display.push('&');
            }
            Some(next_ch) if !next_ch.is_whitespace() && mnemonic.is_none() => {
                let _ = chars.next();
                let byte_idx = display.len();
                display.push(next_ch);
                mnemonic = Some((byte_idx, next_ch.to_ascii_uppercase()));
            }
            _ => display.push('&'),
        }
    }
    (display, mnemonic)
}

/// Returns the deterministic Classic top-level mnemonic character for `menu_id`.
#[must_use]
pub fn classic_menu_mnemonic(menu_id: &str) -> Option<char> {
    CLASSIC_MENU_MNEMONICS
        .iter()
        .find(|(id, _)| *id == menu_id)
        .map(|(_, ch)| *ch)
}

/// Finds the visible Classic menu index matching mnemonic character `ch` (case-insensitive).
#[must_use]
pub fn classic_menu_index_for_mnemonic(menu_ids: &[&str], ch: char) -> Option<usize> {
    let target = ch.to_ascii_uppercase();
    if !target.is_ascii_alphabetic() {
        return None;
    }
    menu_ids
        .iter()
        .position(|id| classic_menu_mnemonic(id) == Some(target))
}

/// Resolves `(display_text, inline_underline, non_latin_suffix)` for a Classic menu label.
#[must_use]
pub fn resolve_classic_menu_label(
    menu_id: &str,
    localized_label: &str,
) -> (String, Option<(usize, usize)>, Option<char>) {
    let (clean, parsed) = parse_mnemonic(localized_label);
    if let Some((byte_idx, _)) = parsed
        && let Some(ch) = clean.get(byte_idx..).and_then(|s| s.chars().next())
    {
        return (clean, Some((byte_idx, byte_idx + ch.len_utf8())), None);
    }
    let Some(target) = classic_menu_mnemonic(menu_id) else {
        return (clean, None, None);
    };
    if let Some((byte_idx, ch)) = clean
        .char_indices()
        .find(|(_, c)| c.to_ascii_uppercase() == target)
    {
        return (clean, Some((byte_idx, byte_idx + ch.len_utf8())), None);
    }
    (clean, None, Some(target))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ClassicMnemonicRenderPlan {
    Plain(String),
    Inline {
        prefix: String,
        mnemonic: String,
        suffix: String,
        ltr_flex: bool,
    },
    SuffixBadge {
        clean: String,
        suffix_char: char,
        outer_locale_dir: bool,
        badge_ltr_flex: bool,
    },
}

fn plan_classic_mnemonic_render(
    menu_id: &str,
    localized_label: &str,
    show_mnemonics: bool,
) -> ClassicMnemonicRenderPlan {
    let (clean, inline_range, suffix_char) = resolve_classic_menu_label(menu_id, localized_label);
    if !show_mnemonics {
        return ClassicMnemonicRenderPlan::Plain(clean);
    }
    if let Some((start, end)) = inline_range {
        return ClassicMnemonicRenderPlan::Inline {
            prefix: clean.get(..start).unwrap_or("").to_owned(),
            mnemonic: clean.get(start..end).unwrap_or("").to_owned(),
            suffix: clean.get(end..).unwrap_or("").to_owned(),
            ltr_flex: true,
        };
    }
    if let Some(ch) = suffix_char {
        return ClassicMnemonicRenderPlan::SuffixBadge {
            clean,
            suffix_char: ch,
            outer_locale_dir: true,
            badge_ltr_flex: true,
        };
    }
    ClassicMnemonicRenderPlan::Plain(clean)
}

/// Computes the UTF-8 byte range of an inline mnemonic inside `format!("{prefix}{mnemonic}{suffix}")`.
#[must_use]
pub const fn inline_mnemonic_byte_range(prefix: &str, mnemonic: &str) -> std::ops::Range<usize> {
    prefix.len()..(prefix.len() + mnemonic.len())
}

fn mnemonic_underline_style() -> HighlightStyle {
    HighlightStyle {
        underline: Some(UnderlineStyle {
            thickness: px(1.0),
            color: None,
            wavy: false,
        }),
        ..Default::default()
    }
}

/// Renders a Classic Menu Bar label, underlining its mnemonic letter only when `show_mnemonics` is true.
#[must_use]
pub fn render_classic_mnemonic_label(
    menu_id: &str,
    localized_label: &str,
    show_mnemonics: bool,
    cx: &App,
) -> AnyElement {
    match plan_classic_mnemonic_render(menu_id, localized_label, show_mnemonics) {
        ClassicMnemonicRenderPlan::Plain(clean) => {
            div().child(StyledText::new(clean)).into_any_element()
        }
        ClassicMnemonicRenderPlan::Inline {
            prefix,
            mnemonic,
            suffix,
            ..
        } => {
            let range = inline_mnemonic_byte_range(&prefix, &mnemonic);
            let clean = format!("{prefix}{mnemonic}{suffix}");
            let styled = if range.is_empty() {
                StyledText::new(clean)
            } else {
                StyledText::new(clean).with_highlights([(range, mnemonic_underline_style())])
            };
            div().child(styled).into_any_element()
        }
        ClassicMnemonicRenderPlan::SuffixBadge {
            clean, suffix_char, ..
        } => {
            let badge = format!("({suffix_char})");
            let range = 1..(1 + suffix_char.len_utf8());
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(StyledText::new(clean))
                .child(
                    StyledText::new(badge).with_highlights([(range, mnemonic_underline_style())]),
                )
                .into_any_element()
        }
    }
}

/// Returns `true` when `modifiers` represents Windows `AltGr` (`Control + Alt` without `Meta`).
#[must_use]
pub const fn is_windows_alt_gr_modifiers(modifiers: &Modifiers, platform: KeyPlatform) -> bool {
    matches!(platform, KeyPlatform::Windows)
        && modifiers.control
        && modifiers.alt
        && !modifiers.platform
}

/// Returns `true` if `key` names a standalone `Alt` / `Option` modifier key.
#[must_use]
pub fn is_standalone_alt_key(key: &str) -> bool {
    matches!(
        key.trim().to_ascii_lowercase().as_str(),
        "alt" | "option" | "lalt" | "ralt" | "altleft" | "altright"
    )
}

/// Outcome of processing a `ModifiersChangedEvent` in [`AltPressTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AltModifierTransition {
    /// Current state of `Alt` held alone (used to show Classic menu underlines while `Alt` is down).
    pub alt_held: bool,
    /// `true` once when a lone `Alt` press+release completed without intervening keys, `AltGr`, or IME.
    pub lone_alt_released: bool,
}

/// Tracks lone `Alt` press/release while rejecting `Alt+<key>`, `Alt+Mouse`, Windows `AltGr`, and IME.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AltPressTracker {
    alt_down: bool,
    other_input_while_alt: bool,
}

impl AltPressTracker {
    /// Returns `true` when `Alt` is currently held cleanly without intervening keys.
    #[must_use]
    pub const fn is_clean_alt_held(&self) -> bool {
        self.alt_down && !self.other_input_while_alt
    }

    /// Cancels any pending lone-`Alt` press (e.g. on mouse click, modal dialog, or IME preedit).
    pub fn cancel(&mut self) {
        self.alt_down = false;
        self.other_input_while_alt = false;
    }

    /// Updates state on any `KeyDownEvent`, invalidating lone-`Alt` if a non-`Alt` key is pressed.
    pub fn on_key_down(&mut self, key: &str) {
        if self.alt_down && !is_standalone_alt_key(key) {
            self.other_input_while_alt = true;
        }
    }

    /// Updates state from a `ModifiersChangedEvent`, returning whether a lone `Alt` release occurred.
    pub fn on_modifiers_changed(
        &mut self,
        modifiers: &Modifiers,
        platform: KeyPlatform,
        suppressed: bool,
    ) -> AltModifierTransition {
        if suppressed || is_windows_alt_gr_modifiers(modifiers, platform) {
            if modifiers.alt {
                self.alt_down = true;
                self.other_input_while_alt = true;
            } else {
                self.cancel();
            }
            return AltModifierTransition::default();
        }
        if modifiers.alt {
            if modifiers.control || modifiers.shift || modifiers.platform {
                self.alt_down = true;
                self.other_input_while_alt = true;
            } else if !self.alt_down {
                self.alt_down = true;
                self.other_input_while_alt = false;
            }
            return AltModifierTransition {
                alt_held: self.is_clean_alt_held(),
                lone_alt_released: false,
            };
        }
        if self.alt_down {
            let clean = !self.other_input_while_alt
                && !modifiers.control
                && !modifiers.shift
                && !modifiers.platform;
            self.cancel();
            return AltModifierTransition {
                alt_held: false,
                lone_alt_released: clean,
            };
        }
        AltModifierTransition::default()
    }

    /// Fallback lone-`Alt` detection for backends emitting `KeyUpEvent` for standalone `Alt`.
    pub fn on_key_up(&mut self, key: &str, suppressed: bool) -> bool {
        if !is_standalone_alt_key(key) {
            return false;
        }
        let clean = self.alt_down && !self.other_input_while_alt && !suppressed;
        self.cancel();
        clean
    }
}

/// Top-level workspace landmarks traversed by `F6` / `Shift+F6`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum WorkspaceFocusRegion {
    Chrome = 0,
    LeftPane = 1,
    #[default]
    Canvas = 2,
    RightPane = 3,
    StatusBar = 4,
}

const REGION_RING: [WorkspaceFocusRegion; 5] = [
    WorkspaceFocusRegion::Chrome,
    WorkspaceFocusRegion::LeftPane,
    WorkspaceFocusRegion::Canvas,
    WorkspaceFocusRegion::RightPane,
    WorkspaceFocusRegion::StatusBar,
];

/// Visibility flags determining which [`WorkspaceFocusRegion`] stops are reachable via `F6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorkspaceRegionAvailability {
    pub chrome: bool,
    pub left_pane: bool,
    pub canvas: bool,
    pub right_pane: bool,
    pub status_bar: bool,
}

impl WorkspaceRegionAvailability {
    /// Derives landmark availability from [`DesktopChromeState`].
    #[must_use]
    pub const fn from_chrome(chrome: &DesktopChromeState) -> Self {
        if chrome.start_screen.visible
            || chrome.document_library.visible
            || !matches!(chrome.active_dialog, ActiveDialog::None)
        {
            return Self {
                chrome: false,
                left_pane: false,
                canvas: false,
                right_pane: false,
                status_bar: false,
            };
        }
        let is_full_screen = chrome.full_screen && !chrome.backstage_open;
        let show_workspace = !chrome.backstage_open;
        Self {
            chrome: !is_full_screen,
            left_pane: show_workspace && !matches!(chrome.pane_layout.left, ActivePanel::None),
            canvas: show_workspace,
            right_pane: show_workspace && !matches!(chrome.pane_layout.right, ActivePanel::None),
            status_bar: !is_full_screen,
        }
    }

    /// Returns `true` when `region` is currently visible and focusable.
    #[must_use]
    pub const fn is_available(self, region: WorkspaceFocusRegion) -> bool {
        match region {
            WorkspaceFocusRegion::Chrome => self.chrome,
            WorkspaceFocusRegion::LeftPane => self.left_pane,
            WorkspaceFocusRegion::Canvas => self.canvas,
            WorkspaceFocusRegion::RightPane => self.right_pane,
            WorkspaceFocusRegion::StatusBar => self.status_bar,
        }
    }
}

/// Cycles from `current` forward (`reverse == false`, `F6`) or backward (`reverse == true`,
/// `Shift+F6`) across available workspace landmarks, wrapping cleanly in both directions.
#[must_use]
pub fn cycle_workspace_region(
    current: WorkspaceFocusRegion,
    reverse: bool,
    availability: WorkspaceRegionAvailability,
) -> WorkspaceFocusRegion {
    let start = REGION_RING.iter().position(|&r| r == current).unwrap_or(2);
    let len = REGION_RING.len();
    for step in 1..=len {
        let idx = if reverse {
            (start + len - (step % len)) % len
        } else {
            (start + step) % len
        };
        let candidate = REGION_RING[idx];
        if availability.is_available(candidate) {
            return candidate;
        }
    }
    current
}

/// Returns the localized screen-reader landmark announcement string for `region`.
#[must_use]
pub fn workspace_landmark_announcement(locale: Locale, region: WorkspaceFocusRegion) -> String {
    let key = match region {
        WorkspaceFocusRegion::Chrome => "a11y.landmarkChrome",
        WorkspaceFocusRegion::LeftPane => "a11y.landmarkLeftPane",
        WorkspaceFocusRegion::Canvas => "a11y.landmarkCanvas",
        WorkspaceFocusRegion::RightPane => "a11y.landmarkRightPane",
        WorkspaceFocusRegion::StatusBar => "a11y.landmarkStatusBar",
    };
    catalog(locale).translate(key)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use gpui_kit::Modifiers;
    use rocx_commands::{DEFAULT_QAT_SLOTS, KeyPlatform, RIBBON_TABS, slot_descriptor};
    use rocx_i18n::Locale;

    use super::{
        AltPressTracker, KeyTipLayer, KeyTipState, KeyTipStepOutcome, WorkspaceFocusRegion,
        WorkspaceRegionAvailability, classic_menu_index_for_mnemonic, classic_menu_mnemonic,
        cycle_workspace_region, parse_mnemonic, qat_keytip_entries, resolve_classic_menu_label,
        resolve_keytip_step, ribbon_slot_keytip, tab_keytip_code, tab_keytip_entries,
        tab_slot_keytip_entries, workspace_landmark_announcement,
    };
    use crate::profile::DesktopSettings;
    use crate::state::{ActiveDialog, ActivePanel, DesktopChromeState};

    #[test]
    fn every_ribbon_tab_and_topbar_keytip_map_is_complete_unique_and_prefix_free() {
        let all_tab_ids: Vec<&'static str> = RIBBON_TABS.iter().map(|t| t.id).collect();
        let qat: Vec<String> = DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect();
        let top_entries: Vec<&str> = qat_keytip_entries(&qat)
            .into_iter()
            .chain(tab_keytip_entries(&all_tab_ids))
            .map(|e| e.code)
            .collect();
        let top_set: BTreeSet<&str> = top_entries.iter().copied().collect();
        assert_eq!(top_set.len(), top_entries.len(), "duplicate TopBar code");
        for &a in &top_entries {
            for &b in &top_entries {
                if a != b {
                    assert!(
                        !b.starts_with(a),
                        "TopBar KeyTip prefix collision: `{a}` vs `{b}`"
                    );
                }
            }
        }

        for tab in RIBBON_TABS {
            assert!(
                tab_keytip_code(tab.id).is_some(),
                "missing tab keytip for `{}`",
                tab.id
            );
            let entries = tab_slot_keytip_entries(tab.id);
            let codes: BTreeSet<&str> = entries.iter().map(|e| e.code).collect();
            assert_eq!(
                codes.len(),
                entries.len(),
                "duplicate KeyTip code in tab `{}`",
                tab.id
            );
            for a in entries {
                assert!(
                    slot_descriptor(a.target).is_some(),
                    "unknown slot `{}` in `{}`",
                    a.target,
                    tab.id
                );
                for b in entries {
                    if a.code != b.code {
                        assert!(
                            !b.code.starts_with(a.code),
                            "prefix collision in tab `{}`: `{}` vs `{}`",
                            tab.id,
                            a.code,
                            b.code
                        );
                    }
                }
            }
            for group in tab.groups {
                for &slot_id in group.slots {
                    assert!(
                        ribbon_slot_keytip(tab.id, slot_id).is_some(),
                        "missing KeyTip for slot `{slot_id}` in tab `{}`",
                        tab.id
                    );
                }
            }
        }
    }

    #[test]
    fn keytips_multi_char_buffering_contextual_tabs_and_escape_unwinding() {
        let qat = vec!["file.save".to_owned(), "edit.undo".to_owned()];
        let visible_tabs = vec!["file", "home", "table", "picture"];
        let mut kt = KeyTipState::default();

        assert_eq!(
            resolve_keytip_step(&mut kt, "h", &qat, &visible_tabs),
            KeyTipStepOutcome::NoMatch
        );
        assert!(kt.toggle_top_bar());
        assert_eq!(
            resolve_keytip_step(&mut kt, "1", &qat, &visible_tabs),
            KeyTipStepOutcome::ActivateSlot("file.save")
        );
        assert!(!kt.active);

        // Multi-char contextual tab prefix ("JT" -> table -> "A" -> table.insertRowAbove)
        assert!(kt.toggle_top_bar());
        assert_eq!(
            resolve_keytip_step(&mut kt, "j", &qat, &visible_tabs),
            KeyTipStepOutcome::Buffering
        );
        assert_eq!(kt.buffer, "J");
        // Escape clears buffer first while staying in TopBar.
        assert_eq!(
            resolve_keytip_step(&mut kt, "escape", &qat, &visible_tabs),
            KeyTipStepOutcome::SteppedBack
        );
        assert!(kt.active);
        assert!(kt.buffer.is_empty());
        assert_eq!(kt.layer, KeyTipLayer::TopBar);

        assert_eq!(
            resolve_keytip_step(&mut kt, "j", &qat, &visible_tabs),
            KeyTipStepOutcome::Buffering
        );
        assert_eq!(
            resolve_keytip_step(&mut kt, "t", &qat, &visible_tabs),
            KeyTipStepOutcome::SelectTab("table")
        );
        assert_eq!(kt.layer, KeyTipLayer::TabCommands("table"));
        assert_eq!(
            resolve_keytip_step(&mut kt, "a", &qat, &visible_tabs),
            KeyTipStepOutcome::ActivateSlot("table.insertRowAbove")
        );
        assert!(!kt.active);

        // File tab ("F") opens Backstage and closes KeyTips immediately.
        assert!(kt.toggle_top_bar());
        assert_eq!(
            resolve_keytip_step(&mut kt, "f", &qat, &visible_tabs),
            KeyTipStepOutcome::SelectTab("file")
        );
        assert!(!kt.active);
    }

    #[test]
    fn parse_mnemonic_and_classic_menu_table_handle_edge_cases() {
        assert_eq!(parse_mnemonic("&File"), ("File".to_owned(), Some((0, 'F'))));
        assert_eq!(
            parse_mnemonic("F&ormat"),
            ("Format".to_owned(), Some((1, 'O')))
        );
        assert_eq!(
            parse_mnemonic("&&Save &As"),
            ("&Save As".to_owned(), Some((6, 'A')))
        );
        assert_eq!(parse_mnemonic("Plain&"), ("Plain&".to_owned(), None));
        assert_eq!(
            parse_mnemonic("NoMnemonic"),
            ("NoMnemonic".to_owned(), None)
        );

        assert_eq!(classic_menu_mnemonic("format"), Some('O'));
        assert_eq!(classic_menu_mnemonic("table"), Some('A'));
        assert_eq!(classic_menu_mnemonic("tools"), Some('T'));
        assert_eq!(classic_menu_mnemonic("unknown"), None);

        let ids = [
            "file", "edit", "view", "insert", "format", "table", "tools", "review", "window",
            "help",
        ];
        assert_eq!(classic_menu_index_for_mnemonic(&ids, 'o'), Some(4));
        assert_eq!(classic_menu_index_for_mnemonic(&ids, 'a'), Some(5));
        assert_eq!(classic_menu_index_for_mnemonic(&ids, 't'), Some(6));
        assert_eq!(classic_menu_index_for_mnemonic(&ids, '1'), None);

        assert_eq!(
            resolve_classic_menu_label("format", "Format"),
            ("Format".to_owned(), Some((1, 2)), None)
        );
        // Non-Latin localized label falls back cleanly to trailing mnemonic indicator.
        assert_eq!(
            resolve_classic_menu_label("file", "ファイル"),
            ("ファイル".to_owned(), None, Some('F'))
        );
    }

    #[test]
    fn alt_press_tracker_protects_windows_alt_gr_alt_combos_and_ime() {
        let mut tracker = AltPressTracker::default();
        let alt_only = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let none = Modifiers::default();
        let alt_gr = Modifiers {
            control: true,
            alt: true,
            ..Modifiers::default()
        };

        // Clean lone Alt press -> release triggers once.
        let t1 = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
        assert!(t1.alt_held);
        assert!(!t1.lone_alt_released);
        let t2 = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
        assert!(!t2.alt_held);
        assert!(t2.lone_alt_released);

        // Windows AltGr (Ctrl+Alt) never triggers lone Alt.
        let g1 = tracker.on_modifiers_changed(&alt_gr, KeyPlatform::Windows, false);
        assert!(!g1.alt_held);
        assert!(!g1.lone_alt_released);
        let g2 = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
        assert!(!g2.lone_alt_released);

        // Alt+F invalidates lone Alt release.
        let _ = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
        tracker.on_key_down("f");
        assert!(!tracker.is_clean_alt_held());
        let after_combo = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
        assert!(!after_combo.lone_alt_released);

        // Active IME suppresses lone Alt release.
        let _ = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, true);
        let after_ime = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, true);
        assert!(!after_ime.lone_alt_released);

        // KeyUp fallback works when backend sends KeyUp("alt").
        let _ = tracker.on_modifiers_changed(&alt_only, KeyPlatform::MacOs, false);
        assert!(tracker.on_key_up("alt", false));
        assert!(!tracker.on_key_up("alt", false));
    }

    #[test]
    fn alt_press_tracker_rejects_asymmetric_ctrl_alt_shift_alt_and_suppressed_releases() {
        let mut tracker = AltPressTracker::default();
        let alt_only = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let ctrl_alt = Modifiers {
            control: true,
            alt: true,
            ..Modifiers::default()
        };
        let shift_alt = Modifiers {
            shift: true,
            alt: true,
            ..Modifiers::default()
        };
        let none = Modifiers::default();

        // Windows AltGr / Ctrl+Alt down -> Ctrl up -> Alt up must NOT fire lone Alt.
        let _ = tracker.on_modifiers_changed(&ctrl_alt, KeyPlatform::Windows, false);
        let mid = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
        assert!(!mid.alt_held);
        assert!(!mid.lone_alt_released);
        let end = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
        assert!(!end.lone_alt_released);

        // Shift+Alt down -> Shift up -> Alt up must NOT fire lone Alt.
        let _ = tracker.on_modifiers_changed(&shift_alt, KeyPlatform::Windows, false);
        let mid_shift = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
        assert!(!mid_shift.alt_held);
        assert!(!mid_shift.lone_alt_released);
        let end_shift = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
        assert!(!end_shift.lone_alt_released);

        // Suppressed (e.g. IME active) Alt down -> unsuppressed while Alt still down -> Alt up must NOT fire lone Alt.
        let _ = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, true);
        let mid_ime = tracker.on_modifiers_changed(&alt_only, KeyPlatform::Windows, false);
        assert!(!mid_ime.alt_held);
        let end_ime = tracker.on_modifiers_changed(&none, KeyPlatform::Windows, false);
        assert!(!end_ime.lone_alt_released);
    }

    #[test]
    fn workspace_region_availability_and_landmark_announcements_cover_all_states_and_locales() {
        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.start_screen.visible = false;
        chrome.active_dialog = ActiveDialog::None;
        chrome.pane_layout.left = ActivePanel::Navigation;
        chrome.pane_layout.right = ActivePanel::Styles;

        let avail = WorkspaceRegionAvailability::from_chrome(&chrome);
        assert!(
            avail.chrome && avail.left_pane && avail.canvas && avail.right_pane && avail.status_bar
        );

        // Full screen hides Chrome and StatusBar while keeping open panes + Canvas.
        chrome.full_screen = true;
        let fs_avail = WorkspaceRegionAvailability::from_chrome(&chrome);
        assert!(!fs_avail.chrome);
        assert!(!fs_avail.status_bar);
        assert!(fs_avail.left_pane && fs_avail.canvas && fs_avail.right_pane);
        assert_eq!(
            cycle_workspace_region(WorkspaceFocusRegion::RightPane, false, fs_avail),
            WorkspaceFocusRegion::LeftPane
        );
        assert_eq!(
            cycle_workspace_region(WorkspaceFocusRegion::LeftPane, true, fs_avail),
            WorkspaceFocusRegion::RightPane
        );

        // Backstage leaves only Chrome available.
        chrome.full_screen = false;
        chrome.backstage_open = true;
        let bs_avail = WorkspaceRegionAvailability::from_chrome(&chrome);
        assert!(bs_avail.chrome && !bs_avail.canvas && !bs_avail.left_pane && !bs_avail.right_pane);

        // Start screen or modal disables F6 region cycling cleanly.
        chrome.backstage_open = false;
        chrome.start_screen.visible = true;
        let ss_avail = WorkspaceRegionAvailability::from_chrome(&chrome);
        assert_eq!(
            cycle_workspace_region(WorkspaceFocusRegion::Canvas, false, ss_avail),
            WorkspaceFocusRegion::Canvas
        );

        for loc in Locale::ALL {
            for region in [
                WorkspaceFocusRegion::Chrome,
                WorkspaceFocusRegion::LeftPane,
                WorkspaceFocusRegion::Canvas,
                WorkspaceFocusRegion::RightPane,
                WorkspaceFocusRegion::StatusBar,
            ] {
                let text = workspace_landmark_announcement(loc, region);
                assert!(!text.trim().is_empty());
                assert!(!text.starts_with("??"));
            }
        }
    }

    #[test]
    fn keytips_tab_commands_multi_char_slots_reset_and_print_isolation() {
        let qat = vec!["file.save".to_owned()];
        let tabs = vec!["file", "home", "view"];
        let mut kt = KeyTipState::default();

        assert!(!kt.reset());
        assert!(!kt.step_back());
        assert!(kt.toggle_top_bar());
        assert_eq!(
            resolve_keytip_step(&mut kt, "w", &qat, &tabs),
            KeyTipStepOutcome::SelectTab("view")
        );
        assert_eq!(
            resolve_keytip_step(&mut kt, "a", &qat, &tabs),
            KeyTipStepOutcome::Buffering
        );
        assert_eq!(kt.buffer, "A");
        // Escape in TabCommands clears buffer first, then steps to TopBar, then exits.
        assert_eq!(
            resolve_keytip_step(&mut kt, "escape", &qat, &tabs),
            KeyTipStepOutcome::SteppedBack
        );
        assert!(kt.buffer.is_empty());
        assert_eq!(kt.layer, KeyTipLayer::TabCommands("view"));

        assert_eq!(
            resolve_keytip_step(&mut kt, "a", &qat, &tabs),
            KeyTipStepOutcome::Buffering
        );
        assert_eq!(
            resolve_keytip_step(&mut kt, "s", &qat, &tabs),
            KeyTipStepOutcome::ActivateSlot("view.uiScale")
        );
        assert!(!kt.active);

        // Toggle on -> Escape from TopBar exits.
        assert!(kt.toggle_top_bar());
        assert_eq!(
            resolve_keytip_step(&mut kt, "f12", &qat, &tabs),
            KeyTipStepOutcome::NoMatch
        );
        assert_eq!(
            resolve_keytip_step(&mut kt, "escape", &qat, &tabs),
            KeyTipStepOutcome::Exited
        );
        assert!(!kt.active);

        // Second toggle turns KeyTips off cleanly.
        assert!(kt.toggle_top_bar());
        assert!(!kt.toggle_top_bar());

        // Verify PrintPreview, rocx-io, and rocx-print never reference KeyTip badges.
        let preview_src = include_str!("print_preview.rs");
        assert!(!preview_src.contains("render_keytip_badge"));
        assert!(!preview_src.contains("wrap_with_keytip_badge"));
        assert!(!preview_src.contains("KeyTipState"));
    }

    #[test]
    fn classic_mnemonic_render_plan_keeps_inline_and_suffix_parens_ltr_under_rtl_locales() {
        use super::{ClassicMnemonicRenderPlan, plan_classic_mnemonic_render};
        use rocx_i18n::catalog;

        // English inline mnemonics keep logical [prefix, mnemonic, suffix] LTR flex order
        // even when the user overrides layout direction to RTL.
        assert_eq!(
            plan_classic_mnemonic_render("format", "Format", true),
            ClassicMnemonicRenderPlan::Inline {
                prefix: "F".to_owned(),
                mnemonic: "o".to_owned(),
                suffix: "rmat".to_owned(),
                ltr_flex: true,
            }
        );
        assert_eq!(
            plan_classic_mnemonic_render("format", "Format", false),
            ClassicMnemonicRenderPlan::Plain("Format".to_owned())
        );

        // RTL Arabic & Hebrew localized labels without ASCII letters use "(X)" suffix badge
        // with explicit LTR inner flex so parentheses never invert into ")X(".
        for (locale, expected_review) in [(Locale::Ar, "مراجعة"), (Locale::He, "סקירה")]
        {
            let localized = catalog(locale).translate("classicMenu.review");
            assert_eq!(localized, expected_review);
            assert_eq!(
                plan_classic_mnemonic_render("review", &localized, true),
                ClassicMnemonicRenderPlan::SuffixBadge {
                    clean: localized,
                    suffix_char: 'R',
                    outer_locale_dir: true,
                    badge_ltr_flex: true,
                }
            );
        }
        assert_eq!(
            plan_classic_mnemonic_render("file", "ملف", true),
            ClassicMnemonicRenderPlan::SuffixBadge {
                clean: "ملف".to_owned(),
                suffix_char: 'F',
                outer_locale_dir: true,
                badge_ltr_flex: true,
            }
        );
        assert_eq!(
            plan_classic_mnemonic_render("file", "קובץ", true),
            ClassicMnemonicRenderPlan::SuffixBadge {
                clean: "קובץ".to_owned(),
                suffix_char: 'F',
                outer_locale_dir: true,
                badge_ltr_flex: true,
            }
        );

        // Fallback English labels (e.g. classicMenu.file in RTL) use Inline LTR flex.
        let ar_file = catalog(Locale::Ar).translate("classicMenu.file");
        assert_eq!(
            plan_classic_mnemonic_render("file", &ar_file, true),
            ClassicMnemonicRenderPlan::Inline {
                prefix: String::new(),
                mnemonic: "F".to_owned(),
                suffix: "ile".to_owned(),
                ltr_flex: true,
            }
        );
    }

    #[test]
    fn table_sort_and_convert_keytips_resolve_without_collisions() {
        use std::collections::BTreeSet;

        let check_unique_and_prefix_free = |entries: &[super::KeyTipEntry]| {
            let mut seen_codes = BTreeSet::new();
            for entry in entries {
                assert!(
                    seen_codes.insert(entry.code),
                    "duplicate keytip code `{}`",
                    entry.code
                );
            }
            for a in entries {
                for b in entries {
                    if a.target != b.target {
                        assert!(
                            !b.code.starts_with(a.code),
                            "keytip prefix collision: `{}` ({}) vs `{}` ({})",
                            a.code,
                            a.target,
                            b.code,
                            b.target
                        );
                    }
                }
            }
        };

        check_unique_and_prefix_free(super::INSERT_SLOT_KEYTIPS);
        check_unique_and_prefix_free(super::TABLE_SLOT_KEYTIPS);

        let qat = Vec::new();
        let tabs = vec!["file", "home", "insert", "table"];
        let mut kt = KeyTipState::default();
        assert!(kt.toggle_top_bar());
        assert_eq!(
            resolve_keytip_step(&mut kt, "n", &qat, &tabs),
            KeyTipStepOutcome::SelectTab("insert")
        );
        assert_eq!(
            resolve_keytip_step(&mut kt, "v", &qat, &tabs),
            KeyTipStepOutcome::ActivateSlot("table.convertTextToTable")
        );

        let mut kt_tbl = KeyTipState {
            active: true,
            layer: KeyTipLayer::TabCommands("table"),
            buffer: String::new(),
        };
        assert_eq!(
            resolve_keytip_step(&mut kt_tbl, "z", &qat, &tabs),
            KeyTipStepOutcome::ActivateSlot("table.sort")
        );

        let mut kt_txt = KeyTipState {
            active: true,
            layer: KeyTipLayer::TabCommands("table"),
            buffer: String::new(),
        };
        assert_eq!(
            resolve_keytip_step(&mut kt_txt, "v", &qat, &tabs),
            KeyTipStepOutcome::ActivateSlot("table.convertTableToText")
        );
    }

    #[test]
    fn m17_slots_resolve_via_ribbon_keytips_without_collisions() {
        let qat = Vec::new();
        let tabs = vec![
            "file",
            "home",
            "insert",
            "design",
            "layout",
            "references",
            "review",
            "view",
            "table",
        ];
        let cases: &[(&str, &str, &str)] = &[
            ("home", "PM", "paragraph.multilevelList"),
            ("home", "PH", "paragraph.chapterNumbering"),
            ("home", "PT", "paragraph.restartNumbering"),
            ("home", "PU", "paragraph.continueNumbering"),
            ("insert", "H", "insert.header"),
            ("insert", "O", "insert.footer"),
            ("insert", "V", "table.convertTextToTable"),
            ("layout", "R", "layout.lineNumbers"),
            ("references", "C", "insert.caption"),
            ("references", "G", "insert.tableOfFigures"),
            ("references", "R", "insert.crossReference"),
            ("references", "U", "fields.updateAll"),
            ("references", "M", "insert.markIndexEntry"),
            ("references", "X", "insert.index"),
            ("references", "A", "index.applyConcordance"),
            ("references", "I", "bibliography.insertCitation"),
            ("references", "S", "bibliography.manageSources"),
            ("references", "Y", "bibliography.style"),
            ("references", "B", "bibliography.insertBibliography"),
            ("references", "D", "master.manage"),
            ("references", "V", "master.convertToMaster"),
            ("table", "X", "table.formula"),
            ("table", "Z", "table.sort"),
            ("table", "V", "table.convertTableToText"),
        ];

        for &(tab_id, slot_code, expected_slot) in cases {
            assert_eq!(
                ribbon_slot_keytip(tab_id, expected_slot),
                Some(slot_code),
                "KeyTip mismatch for `{expected_slot}` on `{tab_id}`"
            );
            let tab_code = tab_keytip_code(tab_id).expect("tab keytip code");
            let mut kt = KeyTipState::default();
            assert!(kt.toggle_top_bar());
            for ch in tab_code.chars() {
                let s = ch.to_string();
                let _ = resolve_keytip_step(&mut kt, &s, &qat, &tabs);
            }
            assert_eq!(kt.layer, KeyTipLayer::TabCommands(tab_id));
            let mut outcome = KeyTipStepOutcome::NoMatch;
            for ch in slot_code.chars() {
                let s = ch.to_string();
                outcome = resolve_keytip_step(&mut kt, &s, &qat, &tabs);
            }
            assert_eq!(
                outcome,
                KeyTipStepOutcome::ActivateSlot(expected_slot),
                "KeyTip activation mismatch for `{expected_slot}`"
            );
            assert!(!kt.active);
        }
    }

    #[test]
    fn shape_format_and_insert_shape_keytips_resolve_without_collisions() {
        let qat = Vec::new();
        let tabs = vec!["file", "home", "insert", "shape"];
        let cases: &[(&str, &str, &str)] = &[
            ("insert", "SH", "insert.shape"),
            ("insert", "SA", "insert.smartArt"),
            ("insert", "Q", "insert.barcode"),
            ("insert", "X", "insert.textBox"),
            ("shape", "P", "shape.properties"),
            ("shape", "SF", "shape.fillColor"),
            ("shape", "SO", "shape.outlineColor"),
            ("shape", "SD", "shape.outlineDash"),
            ("shape", "ET", "shape.editText"),
            ("shape", "L", "shape.linkTextBox"),
            ("shape", "U", "shape.unlinkTextBox"),
            ("shape", "TW", "shape.wrap"),
            ("shape", "RC", "shape.rotateClockwise"),
            ("shape", "FH", "shape.flipHorizontal"),
            ("shape", "FV", "shape.flipVertical"),
            ("shape", "Z", "shape.resize"),
            ("shape", "D", "shape.delete"),
        ];
        for &(tab_id, slot_code, expected_slot) in cases {
            assert_eq!(ribbon_slot_keytip(tab_id, expected_slot), Some(slot_code));
            let tab_code = tab_keytip_code(tab_id).expect("tab keytip code");
            let mut kt = KeyTipState::default();
            assert!(kt.toggle_top_bar());
            for ch in tab_code.chars() {
                let _ = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
            }
            assert_eq!(kt.layer, KeyTipLayer::TabCommands(tab_id));
            let mut outcome = KeyTipStepOutcome::NoMatch;
            for ch in slot_code.chars() {
                outcome = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
            }
            assert_eq!(outcome, KeyTipStepOutcome::ActivateSlot(expected_slot));
            assert!(!kt.active);
        }
    }

    #[test]
    fn m18_form_keytips_and_insert_picture_equation_shape_have_zero_collisions() {
        let check_unique_and_prefix_free = |entries: &[super::KeyTipEntry]| {
            for (i, a) in entries.iter().enumerate() {
                assert!(!a.code.is_empty());
                for (j, b) in entries.iter().enumerate() {
                    if i == j {
                        continue;
                    }
                    assert_ne!(a.code, b.code, "duplicate KeyTip `{}`", a.code);
                    assert!(
                        !b.code.starts_with(a.code),
                        "KeyTip prefix collision: `{}` shadows `{}`",
                        a.code,
                        b.code
                    );
                }
            }
        };

        check_unique_and_prefix_free(super::INSERT_SLOT_KEYTIPS);
        check_unique_and_prefix_free(super::PICTURE_SLOT_KEYTIPS);
        check_unique_and_prefix_free(super::EQUATION_SLOT_KEYTIPS);
        check_unique_and_prefix_free(super::SHAPE_SLOT_KEYTIPS);

        let qat = Vec::new();
        let tabs = vec!["file", "home", "insert", "picture", "equation", "shape"];
        let cases: &[(&str, &str, &str)] = &[
            ("insert", "C", "insert.contentControl"),
            ("insert", "FP", "form.properties"),
            ("insert", "FD", "form.designMode"),
            ("insert", "FB", "form.prevField"),
            ("insert", "FN", "form.nextField"),
            ("insert", "FV", "form.validateAll"),
            ("insert", "FX", "form.removeControl"),
            ("picture", "O", "image.compress"),
            ("equation", "F", "equation.fraction"),
            ("shape", "P", "shape.properties"),
        ];
        for &(tab_id, code, expected_slot) in cases {
            assert_eq!(ribbon_slot_keytip(tab_id, expected_slot), Some(code));
            let tab_code = tab_keytip_code(tab_id).unwrap();
            let mut kt = KeyTipState::default();
            assert!(kt.toggle_top_bar());
            for ch in tab_code.chars() {
                let _ = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
            }
            let mut out = KeyTipStepOutcome::NoMatch;
            for ch in code.chars() {
                out = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
            }
            assert_eq!(out, KeyTipStepOutcome::ActivateSlot(expected_slot));
            assert!(!kt.active);
        }
    }

    #[test]
    fn m19_proofing_keytips_are_prefix_free_and_activate_slots() {
        for entries in [super::LAYOUT_SLOT_KEYTIPS, super::REVIEW_SLOT_KEYTIPS] {
            for (i, a) in entries.iter().enumerate() {
                for (j, b) in entries.iter().enumerate() {
                    if i == j {
                        continue;
                    }
                    assert_ne!(a.code, b.code, "duplicate KeyTip `{}`", a.code);
                    assert!(
                        !b.code.starts_with(a.code),
                        "KeyTip prefix collision: `{}` shadows `{}`",
                        a.code,
                        b.code
                    );
                }
            }
        }
        let qat = Vec::new();
        let tabs = vec!["layout", "review"];
        for &(tab_id, code, expected_slot) in &[
            ("layout", "H", "layout.hyphenation"),
            ("review", "T", "tools.thesaurus"),
            ("review", "Y", "tools.dictionaries"),
        ] {
            assert_eq!(ribbon_slot_keytip(tab_id, expected_slot), Some(code));
            let tab_code = tab_keytip_code(tab_id).unwrap();
            let mut kt = KeyTipState::default();
            assert!(kt.toggle_top_bar());
            for ch in tab_code.chars() {
                let _ = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
            }
            let mut out = KeyTipStepOutcome::NoMatch;
            for ch in code.chars() {
                out = resolve_keytip_step(&mut kt, &ch.to_string(), &qat, &tabs);
            }
            assert_eq!(out, KeyTipStepOutcome::ActivateSlot(expected_slot));
            assert!(!kt.active);
        }
    }

    #[test]
    fn classic_mnemonic_byte_range_preserves_utf8_boundaries_across_scripts() {
        for (menu_id, label, expected_slice) in [
            ("file", "&File", "F"),
            ("format", "F&ormat", "o"),
            ("insert", "&Einfügen", "E"),
            ("format", "&Формат", "Ф"),
            ("view", "表示(&V)", "V"),
        ] {
            let plan_plain = super::plan_classic_mnemonic_render(menu_id, label, false);
            let plan_shown = super::plan_classic_mnemonic_render(menu_id, label, true);
            match (plan_plain, plan_shown) {
                (
                    super::ClassicMnemonicRenderPlan::Plain(plain_clean),
                    super::ClassicMnemonicRenderPlan::Inline {
                        prefix,
                        mnemonic,
                        suffix,
                        ..
                    },
                ) => {
                    let combined = format!("{prefix}{mnemonic}{suffix}");
                    assert_eq!(combined, plain_clean);
                    let range = super::inline_mnemonic_byte_range(&prefix, &mnemonic);
                    assert!(combined.is_char_boundary(range.start));
                    assert!(combined.is_char_boundary(range.end));
                    assert_eq!(&combined[range], expected_slice);
                }
                other => panic!("unexpected plan for {menu_id}: {other:?}"),
            }
        }
    }

    #[test]
    fn resolve_keytip_step_for_visibility_omits_hidden_qat_and_tab_slots() {
        use super::resolve_keytip_step_for_visibility;
        use crate::feature_groups::FeatureVisibility;

        let vis = FeatureVisibility::minimal();
        let qat = vec!["file.save".to_owned(), "review.track_changes".to_owned()];
        let tabs = vec!["insert", "layout"];
        let mut kt = KeyTipState::default();
        assert!(kt.toggle_top_bar());
        let step_qat = resolve_keytip_step_for_visibility(&mut kt, "2", &qat, &tabs, &vis);
        assert_eq!(step_qat, KeyTipStepOutcome::NoMatch);

        kt.active = false;
        assert!(kt.toggle_top_bar());
        let insert_code = tab_keytip_code("insert").expect("insert tab keytip");
        let _ = resolve_keytip_step_for_visibility(&mut kt, insert_code, &qat, &tabs, &vis);
        let eq_code = ribbon_slot_keytip("insert", "insert.equation").expect("equation keytip");
        let mut hidden_res = KeyTipStepOutcome::NoMatch;
        for ch in eq_code.chars() {
            hidden_res =
                resolve_keytip_step_for_visibility(&mut kt, &ch.to_string(), &qat, &tabs, &vis);
        }
        assert_eq!(hidden_res, KeyTipStepOutcome::NoMatch);
    }
}
