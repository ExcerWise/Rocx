use super::KeyTipEntry;

pub(super) const DESIGN_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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

pub(super) const LAYOUT_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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

pub(super) const REFERENCES_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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
        code: "ZC",
        target: "zotero.addEditCitation",
    },
    KeyTipEntry {
        code: "ZB",
        target: "zotero.insertBibliography",
    },
    KeyTipEntry {
        code: "ZR",
        target: "zotero.refresh",
    },
    KeyTipEntry {
        code: "ZP",
        target: "zotero.documentPrefs",
    },
    KeyTipEntry {
        code: "ZU",
        target: "zotero.unlinkCitations",
    },
    KeyTipEntry {
        code: "ZL",
        target: "zotero.togglePane",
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

pub(super) const REVIEW_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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
        code: "RS",
        target: "review.redactSelection",
    },
    KeyTipEntry {
        code: "RA",
        target: "review.redactArea",
    },
    KeyTipEntry {
        code: "RD",
        target: "review.redact",
    },
    KeyTipEntry {
        code: "RW",
        target: "review.redactPreview",
    },
    KeyTipEntry {
        code: "RX",
        target: "review.redactExportPdf",
    },
    KeyTipEntry {
        code: "EH",
        target: "version.history",
    },
    KeyTipEntry {
        code: "ES",
        target: "version.save_named",
    },
];

pub(super) const TOOLS_SLOT_KEYTIPS: &[KeyTipEntry] = &[
    KeyTipEntry {
        code: "S",
        target: "tools.spelling",
    },
    KeyTipEntry {
        code: "Q",
        target: "tools.compliance",
    },
    KeyTipEntry {
        code: "T",
        target: "tools.thesaurus",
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
        code: "Z",
        target: "tools.languagesOverview",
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
        code: "X",
        target: "tools.mailMerge",
    },
    KeyTipEntry {
        code: "H",
        target: "layout.hyphenation",
    },
    KeyTipEntry {
        code: "U",
        target: "fields.updateAll",
    },
    KeyTipEntry {
        code: "B",
        target: "bibliography.manageSources",
    },
    KeyTipEntry {
        code: "M",
        target: "master.manage",
    },
    KeyTipEntry {
        code: "C",
        target: "master.convertToMaster",
    },
    KeyTipEntry {
        code: "A",
        target: "file.updateAttachedTemplate",
    },
    KeyTipEntry {
        code: "G",
        target: "app.settings",
    },
];

pub(super) const VIEW_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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
