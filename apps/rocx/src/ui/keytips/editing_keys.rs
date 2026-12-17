use super::KeyTipEntry;

pub(super) const FILE_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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

pub(super) const HOME_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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

pub(super) const INSERT_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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
