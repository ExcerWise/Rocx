/// Default 5 core Quick Access Toolbar slot identifiers.
pub const DEFAULT_QAT_SLOTS: &[&str] = &[
    "file.save",
    "edit.undo",
    "edit.redo",
    "file.print",
    "view.chrome_mode",
];

/// Allow-list of valid non-contextual `SlotId`s available for Quick Access Toolbar customization.
pub const QAT_CUSTOMIZABLE_SLOTS: &[&str] = &[
    "file.new",
    "file.startScreen",
    "file.documentLibrary",
    "file.open",
    "file.save",
    "file.saveAs",
    "file.print",
    "file.exportPdf",
    "edit.undo",
    "edit.redo",
    "edit.cut",
    "edit.copy",
    "edit.paste",
    "edit.find",
    "text.bold",
    "text.italic",
    "text.underline",
    "text.clearFormatting",
    "insert.table",
    "comment.new",
    "view.printPreview",
    "view.navigationPane",
    "view.paragraphMarks",
    "view.ribbonCollapsed",
    "view.chrome_mode",
];
