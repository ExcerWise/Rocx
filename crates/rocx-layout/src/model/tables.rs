use super::{
    Arc, BlockBox, BorderBox, NodeId, PartId, RevisionDecoration, ShadingBox, TextDirection,
};

/// Laid-out table fragment (forward-extensible for Task 6).
#[derive(Debug, Clone, PartialEq)]
pub struct TableBox {
    /// Canonical `NodeId` of `<w:tbl>`.
    pub node_id: NodeId,
    /// Owning OPC part.
    pub part_id: PartId,
    /// Table bounding box in page points.
    pub rect: kurbo::Rect,
    /// Laid-out table rows on this page.
    pub rows: Arc<[TableRowBox]>,
    /// Table cell/grid borders.
    pub borders: Arc<[BorderBox]>,
    /// Table cell/row shadings.
    pub shadings: Arc<[ShadingBox]>,
    /// Optional table title/caption (`w:tblPr/w:tblCaption/@w:val`).
    pub caption: Option<Arc<str>>,
    /// Optional table alt-text description (`w:tblPr/w:tblDescription/@w:val`).
    pub description: Option<Arc<str>>,
}

/// Laid-out table row fragment (Task 6).
#[derive(Debug, Clone, PartialEq)]
pub struct TableRowBox {
    /// Canonical `NodeId` of `<w:tr>`.
    pub node_id: NodeId,
    /// Row bounding box in page points.
    pub rect: kurbo::Rect,
    /// True when emitted as a repeated `w:tblHeader` row.
    pub is_repeated_header: bool,
    /// Cells inside this row.
    pub cells: Arc<[TableCellBox]>,
}

/// Laid-out table cell (Task 6).
#[derive(Debug, Clone, PartialEq)]
pub struct TableCellBox {
    /// Canonical `NodeId` of `<w:tc>`.
    pub node_id: NodeId,
    /// Logical column index.
    pub col_index: usize,
    /// Horizontal grid span (`>= 1`).
    pub grid_span: usize,
    /// Vertical merge span (`>= 1`).
    pub row_span: usize,
    /// Cell bounding rectangle in page points.
    pub rect: kurbo::Rect,
    /// Content blocks laid out inside this cell.
    pub blocks: Arc<[BlockBox]>,
    /// Cell text direction (`w:tcPr/w:textDirection`).
    pub text_direction: TextDirection,
    /// Optional structural cell revision overlay (`w:cellIns`, `w:cellDel`, `w:cellMerge`).
    pub revision_decoration: Option<RevisionDecoration>,
}
