use super::KeyTipEntry;

pub(super) const TABLE_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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

pub(super) const PICTURE_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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

pub(super) const HEADER_FOOTER_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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

pub(super) const EQUATION_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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

pub(super) const SHAPE_SLOT_KEYTIPS: &[KeyTipEntry] = &[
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
