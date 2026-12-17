use super::{IconName, RibbonItemSpec, RibbonMenuEntry};

pub(super) const TABLE_ROWS_COLS_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("table.insertRowAbove"),
    RibbonMenuEntry::Slot("table.insertRowBelow"),
    RibbonMenuEntry::Slot("table.deleteRow"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("table.insertColumnLeft"),
    RibbonMenuEntry::Slot("table.insertColumnRight"),
    RibbonMenuEntry::Slot("table.deleteColumn"),
];

pub(super) const TABLE_ROWS_COLUMNS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::Dropdown {
    id: "table-rows-cols",
    label_key: "tableSidebar.rowsAndColumns",
    icon: IconName::Table,
    primary_slot: Some("table.insertRowBelow"),
    items: TABLE_ROWS_COLS_DROPDOWN_ITEMS,
}];

pub(super) const TABLE_MERGE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("table.mergeCells")],
    bottom: &[RibbonItemSpec::Slot("table.splitCell")],
}];

pub(super) const TABLE_STYLE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("table.cellFill"),
        RibbonItemSpec::Slot("table.cellBorders"),
        RibbonItemSpec::Slot("table.cellAlign"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("table.rowHeight"),
        RibbonItemSpec::Slot("table.editTableStyle"),
    ],
}];

pub(super) const TABLE_DATA_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("table.sort"),
        RibbonItemSpec::Slot("table.formula"),
    ],
    bottom: &[RibbonItemSpec::Slot("table.convertTableToText")],
}];

pub(super) const PICTURE_ADJUST_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("image.colorMode")],
    bottom: &[
        RibbonItemSpec::Slot("image.compress"),
        RibbonItemSpec::Slot("image.resetEffects"),
    ],
}];

pub(super) const PICTURE_ROTATE_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("image.rotateClockwise"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("image.flipHorizontal"),
    RibbonMenuEntry::Slot("image.flipVertical"),
];

pub(super) const PICTURE_ARRANGE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("image.wrap")],
    bottom: &[RibbonItemSpec::CompactDropdown {
        id: "picture-rotate",
        label_key: "imageTransform.rotateClockwise",
        icon: IconName::RotateCw,
        primary_slot: Some("image.rotateClockwise"),
        items: PICTURE_ROTATE_DROPDOWN_ITEMS,
    }],
}];

pub(super) const PICTURE_SIZE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("image.crop"),
        RibbonItemSpec::Slot("image.resize"),
    ],
    bottom: &[RibbonItemSpec::Slot("image.delete")],
}];

pub(super) const HF_INSERT_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.header"),
        RibbonItemSpec::Slot("insert.footer"),
        RibbonItemSpec::Slot("insert.pageNumber"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("headerFooter.totalPages"),
        RibbonItemSpec::Slot("headerFooter.insertDate"),
    ],
}];

pub(super) const HF_NAVIGATION_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("headerFooter.goToHeader"),
        RibbonItemSpec::Slot("headerFooter.goToFooter"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("headerFooter.prevSection"),
        RibbonItemSpec::Slot("headerFooter.nextSection"),
    ],
}];

pub(super) const HF_OPTIONS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("headerFooter.differentFirstPage"),
        RibbonItemSpec::Slot("headerFooter.differentOddEven"),
    ],
    bottom: &[RibbonItemSpec::Slot("headerFooter.linkToPrevious")],
}];

pub(super) const HF_POSITION_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("headerFooter.headerDistance")],
    bottom: &[RibbonItemSpec::Slot("headerFooter.footerDistance")],
}];

pub(super) const HF_CLOSE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("headerFooter.removeHeader"),
        RibbonItemSpec::Slot("headerFooter.removeFooter"),
    ],
    bottom: &[RibbonItemSpec::Slot("headerFooter.close")],
}];

pub(super) const EQUATION_TOOLS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("equation.edit"),
        RibbonItemSpec::Slot("equation.fraction"),
        RibbonItemSpec::Slot("equation.sqrt"),
        RibbonItemSpec::Slot("equation.integral"),
        RibbonItemSpec::Slot("equation.sum"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("equation.matrix"),
        RibbonItemSpec::Slot("equation.brackets"),
        RibbonItemSpec::Slot("equation.superscript"),
        RibbonItemSpec::Slot("equation.subscript"),
    ],
}];

pub(super) const EQUATION_SYMBOLS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.symbol")],
    bottom: &[RibbonItemSpec::Slot("equation.remove")],
}];

pub(super) const SHAPE_INSERT_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.shape")],
    bottom: &[RibbonItemSpec::Slot("insert.textBox")],
}];

pub(super) const SHAPE_STYLE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("shape.fillColor"),
        RibbonItemSpec::Slot("shape.outlineColor"),
    ],
    bottom: &[RibbonItemSpec::Slot("shape.outlineDash")],
}];

pub(super) const SHAPE_TEXT_BOX_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("shape.editText")],
    bottom: &[
        RibbonItemSpec::Slot("shape.linkTextBox"),
        RibbonItemSpec::Slot("shape.unlinkTextBox"),
    ],
}];

pub(super) const SHAPE_ROTATE_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("shape.rotateClockwise"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("shape.flipHorizontal"),
    RibbonMenuEntry::Slot("shape.flipVertical"),
];

pub(super) const SHAPE_ARRANGE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("shape.wrap")],
    bottom: &[RibbonItemSpec::CompactDropdown {
        id: "shape-rotate",
        label_key: "imageTransform.rotateClockwise",
        icon: IconName::RotateCw,
        primary_slot: Some("shape.rotateClockwise"),
        items: SHAPE_ROTATE_DROPDOWN_ITEMS,
    }],
}];

pub(super) const SHAPE_SIZE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("shape.resize")],
    bottom: &[RibbonItemSpec::Slot("shape.delete")],
}];
