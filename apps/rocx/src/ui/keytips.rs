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

mod classic_mnemonic_label;
#[cfg(test)]
use self::classic_mnemonic_label::plan_classic_mnemonic_render;
pub use self::classic_mnemonic_label::{
    classic_menu_index_for_mnemonic, classic_menu_mnemonic, cycle_workspace_region,
    inline_mnemonic_byte_range, is_standalone_alt_key, is_windows_alt_gr_modifiers, parse_mnemonic,
    qat_keytip_entries, render_classic_mnemonic_label, render_keytip_badge,
    resolve_classic_menu_label, resolve_keytip_step, resolve_keytip_step_for_visibility,
    ribbon_slot_keytip, tab_keytip_code, tab_keytip_entries, tab_slot_keytip_entries,
    workspace_landmark_announcement, wrap_with_keytip_badge,
};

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

#[cfg(test)]
mod tests;
