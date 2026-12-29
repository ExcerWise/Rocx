use super::{IconName, RibbonItemSpec, RibbonMenuEntry};

pub(super) const HOME_HISTORY_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("edit.undo")],
    bottom: &[RibbonItemSpec::Slot("edit.redo")],
}];

pub(super) const HOME_CLIPBOARD_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("edit.cut"),
        RibbonItemSpec::Slot("edit.copy"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("edit.paste"),
        RibbonItemSpec::Slot("edit.formatPainter"),
    ],
}];

pub(super) const HOME_FONT_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("font.family"),
        RibbonItemSpec::Slot("font.size"),
        RibbonItemSpec::Slot("text.clearFormatting"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("text.bold"),
        RibbonItemSpec::Slot("text.italic"),
        RibbonItemSpec::Slot("text.underline"),
        RibbonItemSpec::Slot("text.strike"),
        RibbonItemSpec::Slot("text.subscript"),
        RibbonItemSpec::Slot("text.superscript"),
        RibbonItemSpec::Slot("text.highlight"),
        RibbonItemSpec::Slot("text.color"),
    ],
}];

pub(super) const HOME_LISTS_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("paragraph.multilevelList"),
    RibbonMenuEntry::Slot("paragraph.chapterNumbering"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("paragraph.restartNumbering"),
    RibbonMenuEntry::Slot("paragraph.continueNumbering"),
];

pub(super) const HOME_PARA_MORE_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("paragraph.contextualSpacing"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("format.tabs"),
    RibbonMenuEntry::Slot("format.bordersAndShading"),
];

pub(super) const HOME_PARAGRAPH_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("paragraph.listBullet"),
        RibbonItemSpec::Slot("paragraph.listOrdered"),
        RibbonItemSpec::CompactDropdown {
            id: "home-lists",
            label_key: "formattingBar.groups.listFormatting",
            icon: IconName::ListTree,
            primary_slot: Some("paragraph.multilevelList"),
            items: HOME_LISTS_DROPDOWN_ITEMS,
        },
        RibbonItemSpec::Slot("paragraph.decreaseIndent"),
        RibbonItemSpec::Slot("paragraph.increaseIndent"),
        RibbonItemSpec::CompactDropdown {
            id: "home-para-more",
            label_key: "dialogs.paragraph.title",
            icon: IconName::SlidersHorizontal,
            primary_slot: Some("format.tabs"),
            items: HOME_PARA_MORE_DROPDOWN_ITEMS,
        },
    ],
    bottom: &[
        RibbonItemSpec::Slot("paragraph.alignLeft"),
        RibbonItemSpec::Slot("paragraph.alignCenter"),
        RibbonItemSpec::Slot("paragraph.alignRight"),
        RibbonItemSpec::Slot("paragraph.alignJustify"),
        RibbonItemSpec::Slot("paragraph.lineSpacing"),
        RibbonItemSpec::Slot("paragraph.shading"),
        RibbonItemSpec::Slot("paragraph.borders"),
    ],
}];

pub(super) const HOME_STYLES_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("styles.new"),
    RibbonMenuEntry::Slot("styles.modify"),
    RibbonMenuEntry::Slot("style.updateFromSelection"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("styles.manage"),
    RibbonMenuEntry::Slot("styles.inspector"),
];

pub(super) const HOME_STYLES_LAYOUT: &[RibbonItemSpec] = &[
    RibbonItemSpec::Slot("styles.gallery"),
    RibbonItemSpec::Dropdown {
        id: "home-styles-actions",
        label_key: "formattingBar.groups.styles",
        icon: IconName::SwatchBook,
        primary_slot: Some("styles.manage"),
        items: HOME_STYLES_DROPDOWN_ITEMS,
    },
];

pub(super) const HOME_EDITING_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("edit.find"),
        RibbonItemSpec::Slot("edit.replace"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("edit.goTo"),
        RibbonItemSpec::Slot("edit.selectAll"),
    ],
}];

pub(super) const INSERT_BREAKS_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("insert.pageBreak"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("insert.sectionBreakNextPage"),
    RibbonMenuEntry::Slot("insert.sectionBreakContinuous"),
    RibbonMenuEntry::Slot("insert.sectionBreakEvenPage"),
    RibbonMenuEntry::Slot("insert.sectionBreakOddPage"),
];

pub(super) const INSERT_PAGES_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::Dropdown {
    id: "insert-breaks",
    label_key: "toolbar.break",
    icon: IconName::SeparatorHorizontal,
    primary_slot: Some("insert.pageBreak"),
    items: INSERT_BREAKS_DROPDOWN_ITEMS,
}];

pub(super) const INSERT_TABLES_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.table")],
    bottom: &[RibbonItemSpec::Slot("table.convertTextToTable")],
}];

pub(super) const INSERT_ILLUSTRATIONS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.image"),
        RibbonItemSpec::Slot("insert.shape"),
        RibbonItemSpec::Slot("insert.textBox"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("insert.smartArt"),
        RibbonItemSpec::Slot("insert.barcode"),
    ],
}];

pub(super) const INSERT_LINKS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.hyperlink")],
    bottom: &[RibbonItemSpec::Slot("insert.bookmark")],
}];

pub(super) const INSERT_HF_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("insert.header"),
    RibbonMenuEntry::Slot("insert.footer"),
    RibbonMenuEntry::Slot("insert.pageNumber"),
];

pub(super) const INSERT_HEADER_FOOTER_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::Dropdown {
    id: "insert-hf",
    label_key: "desktop.headerAndFooter",
    icon: IconName::PanelTop,
    primary_slot: Some("insert.header"),
    items: INSERT_HF_DROPDOWN_ITEMS,
}];

pub(super) const INSERT_SYMBOLS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.equation"),
        RibbonItemSpec::Slot("insert.symbol"),
    ],
    bottom: &[RibbonItemSpec::Slot("insert.dropCap")],
}];

pub(super) const INSERT_FORMS_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("insert.contentControl"),
    RibbonMenuEntry::Slot("form.properties"),
    RibbonMenuEntry::Slot("form.designMode"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("form.prevField"),
    RibbonMenuEntry::Slot("form.nextField"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("form.validateAll"),
    RibbonMenuEntry::Slot("form.removeControl"),
];

pub(super) const INSERT_FORMS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::Dropdown {
    id: "insert-forms",
    label_key: "forms.group",
    icon: IconName::SquareDashedText,
    primary_slot: Some("insert.contentControl"),
    items: INSERT_FORMS_DROPDOWN_ITEMS,
}];

pub(super) const INSERT_OBJECTS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.oleObject")],
    bottom: &[RibbonItemSpec::Slot("insert.media")],
}];

pub(super) const DESIGN_FORMATTING_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("design.themes")],
    bottom: &[
        RibbonItemSpec::Slot("design.colors"),
        RibbonItemSpec::Slot("design.fonts"),
    ],
}];

pub(super) const DESIGN_BACKGROUND_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.watermark"),
        RibbonItemSpec::Slot("design.pageColor"),
    ],
    bottom: &[RibbonItemSpec::Slot("design.pageBorders")],
}];

pub(super) const LAYOUT_PAGE_SETUP_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("layout.margins"),
        RibbonItemSpec::Slot("layout.orientation"),
        RibbonItemSpec::Slot("layout.pageSize"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("layout.columns"),
        RibbonItemSpec::Slot("layout.lineNumbers"),
        RibbonItemSpec::Slot("layout.hyphenation"),
    ],
}];

pub(super) const LAYOUT_PARAGRAPH_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("paragraph.decreaseIndent"),
        RibbonItemSpec::Slot("paragraph.increaseIndent"),
        RibbonItemSpec::Slot("paragraph.lineSpacing"),
    ],
    bottom: &[RibbonItemSpec::Slot("layout.paragraphComposer")],
}];

pub(super) const REFERENCES_TOC_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::Slot("insert.toc")];

pub(super) const REFERENCES_FOOTNOTES_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.footnote")],
    bottom: &[RibbonItemSpec::Slot("insert.endnote")],
}];

pub(super) const REFERENCES_CAPTIONS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.caption"),
        RibbonItemSpec::Slot("insert.tableOfFigures"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("insert.crossReference"),
        RibbonItemSpec::Slot("fields.updateAll"),
    ],
}];

pub(super) const REFERENCES_CITATIONS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("bibliography.insertCitation"),
        RibbonItemSpec::Slot("bibliography.manageSources"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("bibliography.style"),
        RibbonItemSpec::Slot("bibliography.insertBibliography"),
    ],
}];

pub(super) const REFERENCES_ZOTERO_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("zotero.addEditCitation"),
        RibbonItemSpec::Slot("zotero.insertBibliography"),
        RibbonItemSpec::Slot("zotero.refresh"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("zotero.documentPrefs"),
        RibbonItemSpec::Slot("zotero.unlinkCitations"),
        RibbonItemSpec::Slot("zotero.togglePane"),
    ],
}];

pub(super) const REFERENCES_INDEX_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.markIndexEntry"),
        RibbonItemSpec::Slot("insert.markTcEntry"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("insert.index"),
        RibbonItemSpec::Slot("index.applyConcordance"),
    ],
}];

pub(super) const REFERENCES_MASTER_LAYOUT: &[RibbonItemSpec] = &[
    RibbonItemSpec::Slot("master.manage"),
    RibbonItemSpec::Slot("master.convertToMaster"),
];

pub(super) const REVIEW_COMMENTS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("comment.new"),
        RibbonItemSpec::Slot("comment.delete"),
        RibbonItemSpec::Slot("comment.show_pane"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("comment.prev"),
        RibbonItemSpec::Slot("comment.next"),
    ],
}];

pub(super) const REVIEW_PROTECT_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("review.protectDocument"),
    RibbonMenuEntry::Slot("review.inspectPrivacy"),
];

pub(super) const REVIEW_REDACTION_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("review.redactSelection"),
        RibbonItemSpec::Slot("review.redactArea"),
        RibbonItemSpec::Slot("review.redact"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("review.redactPreview"),
        RibbonItemSpec::Slot("review.redactExportPdf"),
    ],
}];

pub(super) const REVIEW_TRACKING_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("review.track_changes"),
        RibbonItemSpec::Slot("review.markup_mode"),
        RibbonItemSpec::Slot("review.show_markup"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("review.reviewing_pane"),
        RibbonItemSpec::CompactDropdown {
            id: "review-protect",
            label_key: "protectDocument.slotLabel",
            icon: IconName::ShieldCheck,
            primary_slot: Some("review.protectDocument"),
            items: REVIEW_PROTECT_DROPDOWN_ITEMS,
        },
    ],
}];

pub(super) const REVIEW_ACCEPT_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("review.accept"),
    RibbonMenuEntry::Slot("review.accept_next"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("review.accept_all"),
];

pub(super) const REVIEW_REJECT_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("review.reject"),
    RibbonMenuEntry::Slot("review.reject_next"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("review.reject_all"),
];

pub(super) const REVIEW_CHANGES_LAYOUT: &[RibbonItemSpec] = &[
    RibbonItemSpec::Dropdown {
        id: "review-accept",
        label_key: "review.accept",
        icon: IconName::Check,
        primary_slot: Some("review.accept"),
        items: REVIEW_ACCEPT_DROPDOWN_ITEMS,
    },
    RibbonItemSpec::Dropdown {
        id: "review-reject",
        label_key: "review.reject",
        icon: IconName::X,
        primary_slot: Some("review.reject"),
        items: REVIEW_REJECT_DROPDOWN_ITEMS,
    },
    RibbonItemSpec::TwoRows {
        top: &[RibbonItemSpec::Slot("review.prev_change")],
        bottom: &[RibbonItemSpec::Slot("review.next_change")],
    },
];

pub(super) const REVIEW_COMPARE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("compare.documents")],
    bottom: &[RibbonItemSpec::Slot("review.merge")],
}];

pub(super) const REVIEW_HISTORY_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("version.history")],
    bottom: &[RibbonItemSpec::Slot("version.save_named")],
}];

pub(super) const TOOLS_PROOFING_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("tools.spelling"),
        RibbonItemSpec::Slot("tools.compliance"),
        RibbonItemSpec::Slot("tools.thesaurus"),
        RibbonItemSpec::Slot("tools.wordCount"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("tools.language"),
        RibbonItemSpec::Slot("tools.languagesOverview"),
        RibbonItemSpec::Slot("tools.dictionaries"),
    ],
}];

pub(super) const TOOLS_UTILITIES_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("tools.fontViewer"),
        RibbonItemSpec::Slot("tools.mailMerge"),
        RibbonItemSpec::Slot("layout.hyphenation"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("fields.updateAll"),
        RibbonItemSpec::Slot("bibliography.manageSources"),
    ],
}];

pub(super) const TOOLS_MASTER_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("master.manage")],
    bottom: &[RibbonItemSpec::Slot("master.convertToMaster")],
}];

pub(super) const TOOLS_SETTINGS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("file.updateAttachedTemplate")],
    bottom: &[RibbonItemSpec::Slot("app.settings")],
}];

pub(super) const VIEW_VIEWS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("view.printLayout"),
        RibbonItemSpec::Slot("view.webLayout"),
        RibbonItemSpec::Slot("view.outlineView"),
        RibbonItemSpec::Slot("view.draftView"),
        RibbonItemSpec::Slot("view.readMode"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("view.fullScreen"),
        RibbonItemSpec::Slot("view.printPreview"),
        RibbonItemSpec::Slot("view.chrome_mode"),
        RibbonItemSpec::Slot("view.direction"),
        RibbonItemSpec::Slot("view.setLocale"),
    ],
}];

pub(super) const VIEW_GRID_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("view.gridlines"),
    RibbonMenuEntry::Slot("view.snapToGrid"),
    RibbonMenuEntry::Slot("view.baselineGrid"),
    RibbonMenuEntry::Slot("view.boundaries"),
];

pub(super) const VIEW_SHOW_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("view.ruler"),
        RibbonItemSpec::Slot("view.navigationPane"),
        RibbonItemSpec::Slot("view.paragraphMarks"),
        RibbonItemSpec::CompactDropdown {
            id: "view-grid",
            label_key: "view.gridlines",
            icon: IconName::Grid3x3,
            primary_slot: Some("view.gridlines"),
            items: VIEW_GRID_DROPDOWN_ITEMS,
        },
        RibbonItemSpec::Slot("view.gridConfig"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("view.styleSpotlight"),
        RibbonItemSpec::Slot("view.languageTags"),
        RibbonItemSpec::Slot("view.hideWhitespace"),
    ],
}];

pub(super) const VIEW_APPEARANCE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("view.theme"),
        RibbonItemSpec::Slot("view.darkCanvas"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("view.uiScale"),
        RibbonItemSpec::Slot("view.ribbonCollapsed"),
    ],
}];

pub(super) const VIEW_ZOOM_FIT_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("view.zoom_fit_width"),
    RibbonMenuEntry::Slot("view.zoom_fit_page"),
    RibbonMenuEntry::Slot("view.zoom_optimal"),
];

pub(super) const VIEW_ZOOM_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("view.zoom_out"),
        RibbonItemSpec::Slot("view.zoom"),
        RibbonItemSpec::Slot("view.zoom_in"),
        RibbonItemSpec::CompactDropdown {
            id: "view-zoom-fit",
            label_key: "zoom.fitWidth",
            icon: IconName::Maximize2,
            primary_slot: Some("view.zoom_fit_width"),
            items: VIEW_ZOOM_FIT_DROPDOWN_ITEMS,
        },
    ],
    bottom: &[
        RibbonItemSpec::Slot("view.singlePage"),
        RibbonItemSpec::Slot("view.multiPage"),
        RibbonItemSpec::Slot("view.bookView"),
    ],
}];

pub(super) const VIEW_WINDOW_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("view.splitView")],
    bottom: &[RibbonItemSpec::Slot("view.splitSideBySide")],
}];
