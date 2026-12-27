use super::{
    Arc, DrawingParentContext, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, PIC_NS,
    SDT_PR_SEQUENCE, SDT_PR_TYPE_LOCAL_NAMES, XmlNamespace, anchor_attributes_valid, count_kind,
    demote_drawing_kinds_in_subtree, drawing_kind_legal_parent, drawing_position_valid,
    effect_extent_attributes_valid, is_wp_effect_extent, non_negative_emu_valid,
    relationship_attribute_value, schema_attribute_value, signed_coordinate_valid,
    unsigned_int_attr_valid, valid_drawing_child_structure, wrap_effect_extent_children_valid,
    wrap_polygon_structure_valid, wrap_text_attributes_valid,
};

// Scrubbing a dropped relationship happens after parsing. Recheck the
// blip and its typed parents bottom-up with the same rules as a reload.
pub(crate) fn revalidate_repaired_picture(elem: Arc<OoxmlElement>) -> Arc<OoxmlElement> {
    if matches!(
        elem.kind,
        NodeKind::PictureBlip | NodeKind::PictureBlipFill | NodeKind::Picture
    ) && !validate_picture_subnode(
        elem.kind,
        &elem.local_name,
        &elem.attributes,
        &elem.children,
    ) {
        let children = demote_drawing_kinds_in_subtree(
            elem.children.to_vec(),
            &elem.namespace,
            &elem.local_name,
        );
        return elem.with_kind_and_children(NodeKind::Generic, children);
    }
    elem
}

pub(super) fn validate_picture_subnode(
    kind: NodeKind,
    local_name: &str,
    attrs: &[OoxmlAttribute],
    children: &[OoxmlNode],
) -> bool {
    match kind {
        NodeKind::Picture => {
            let typed: Vec<NodeKind> = children
                .iter()
                .filter_map(OoxmlNode::kind)
                .filter(|&k| k != NodeKind::Generic)
                .collect();
            local_name == "pic"
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(
                            NodeKind::PictureNvPicPr
                                | NodeKind::PictureBlipFill
                                | NodeKind::PictureShapeProperties
                                | NodeKind::Generic
                        )
                    )
                })
                && typed
                    == [
                        NodeKind::PictureNvPicPr,
                        NodeKind::PictureBlipFill,
                        NodeKind::PictureShapeProperties,
                    ]
        }
        NodeKind::PictureNvPicPr => {
            local_name == "nvPicPr"
                && children.len() == 2
                && children[0].as_element().is_some_and(|e| {
                    e.kind == NodeKind::Generic
                        && e.namespace == XmlNamespace::Pic
                        && e.local_name.as_ref() == "cNvPr"
                        && unsigned_int_attr_valid(&e.attributes, "id")
                        && schema_attribute_value(&e.attributes, "name").is_some()
                })
                && children[1].as_element().is_some_and(|e| {
                    e.kind == NodeKind::Generic
                        && e.namespace == XmlNamespace::Pic
                        && e.local_name.as_ref() == "cNvPicPr"
                })
        }
        NodeKind::PictureBlipFill => {
            local_name == "blipFill"
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(
                            NodeKind::PictureBlip
                                | NodeKind::PictureSrcRect
                                | NodeKind::PictureStretch
                                | NodeKind::PictureTile
                                | NodeKind::Generic
                        )
                    )
                })
                && count_kind(children, NodeKind::PictureBlip) == 1
                && count_kind(children, NodeKind::PictureSrcRect) <= 1
                && count_kind(children, NodeKind::PictureStretch)
                    + count_kind(children, NodeKind::PictureTile)
                    <= 1
        }
        NodeKind::PictureBlip => {
            local_name == "blip"
                && (relationship_attribute_value(attrs, "embed").is_some()
                    || relationship_attribute_value(attrs, "link").is_some())
                && children.iter().all(|c| c.kind() == Some(NodeKind::Generic))
        }
        NodeKind::PictureSrcRect => local_name == "srcRect" && children.is_empty(),
        NodeKind::PictureStretch | NodeKind::PictureTile => {
            let expected = if kind == NodeKind::PictureStretch {
                "stretch"
            } else {
                "tile"
            };
            local_name == expected && children.iter().all(|c| c.kind() == Some(NodeKind::Generic))
        }
        NodeKind::PictureShapeProperties => {
            local_name == "spPr"
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(
                            NodeKind::PictureTransform
                                | NodeKind::PicturePresetGeometry
                                | NodeKind::Generic
                        )
                    )
                })
                && count_kind(children, NodeKind::PictureTransform) <= 1
                && count_kind(children, NodeKind::PicturePresetGeometry) <= 1
        }
        NodeKind::PictureTransform => {
            local_name == "xfrm"
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(
                            NodeKind::PictureTransformOffset
                                | NodeKind::PictureTransformExtent
                                | NodeKind::Generic
                        )
                    )
                })
                && count_kind(children, NodeKind::PictureTransformOffset) <= 1
                && count_kind(children, NodeKind::PictureTransformExtent) <= 1
        }
        NodeKind::PictureTransformOffset => {
            local_name == "off"
                && signed_coordinate_valid(attrs, "x")
                && signed_coordinate_valid(attrs, "y")
                && children.is_empty()
        }
        NodeKind::PictureTransformExtent => {
            local_name == "ext"
                && non_negative_emu_valid(attrs, "cx")
                && non_negative_emu_valid(attrs, "cy")
                && children.is_empty()
        }
        NodeKind::PicturePresetGeometry => {
            local_name == "prstGeom" && children.iter().all(|c| c.kind() == Some(NodeKind::Generic))
        }
        _ => false,
    }
}

pub(super) fn validate_wrap_subnode(
    kind: NodeKind,
    local_name: &str,
    attrs: &[OoxmlAttribute],
    children: &[OoxmlNode],
) -> bool {
    match kind {
        NodeKind::DrawingWrapNone => {
            local_name == "wrapNone"
                && count_kind(children, NodeKind::DrawingWrapPolygon) == 0
                && !children.iter().any(is_wp_effect_extent)
        }
        NodeKind::DrawingWrapSquare => {
            local_name == "wrapSquare"
                && count_kind(children, NodeKind::DrawingWrapPolygon) == 0
                && wrap_effect_extent_children_valid(children)
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(NodeKind::DrawingEffectExtent | NodeKind::Generic)
                    )
                })
                && wrap_text_attributes_valid(attrs)
        }
        NodeKind::DrawingWrapTopBottom => {
            local_name == "wrapTopAndBottom"
                && count_kind(children, NodeKind::DrawingWrapPolygon) == 0
                && wrap_effect_extent_children_valid(children)
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(NodeKind::DrawingEffectExtent | NodeKind::Generic)
                    )
                })
        }
        NodeKind::DrawingWrapTight | NodeKind::DrawingWrapThrough => {
            let expected = if kind == NodeKind::DrawingWrapTight {
                "wrapTight"
            } else {
                "wrapThrough"
            };
            local_name == expected
                && count_kind(children, NodeKind::DrawingWrapPolygon) == 1
                && wrap_text_attributes_valid(attrs)
                && !children.iter().any(is_wp_effect_extent)
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(NodeKind::DrawingWrapPolygon | NodeKind::Generic)
                    )
                })
                && children
                    .iter()
                    .find(|c| c.kind() == Some(NodeKind::DrawingWrapPolygon))
                    .and_then(OoxmlNode::as_element)
                    .is_some_and(|p| wrap_polygon_structure_valid(&p.children))
        }
        NodeKind::DrawingWrapPolygon => {
            local_name == "wrapPolygon" && wrap_polygon_structure_valid(children)
        }
        NodeKind::DrawingWrapPolygonStart | NodeKind::DrawingWrapPolygonLineTo => {
            let expected = if kind == NodeKind::DrawingWrapPolygonStart {
                "start"
            } else {
                "lineTo"
            };
            local_name == expected
                && signed_coordinate_valid(attrs, "x")
                && signed_coordinate_valid(attrs, "y")
                && children.is_empty()
        }
        _ => false,
    }
}

pub(crate) fn validate_drawing_node(
    kind: NodeKind,
    local_name: &str,
    attrs: &[OoxmlAttribute],
    children: &[OoxmlNode],
    parent: Option<&DrawingParentContext>,
) -> bool {
    if !kind.is_drawing_kind() {
        return true;
    }
    if !drawing_kind_legal_parent(kind, parent) || !valid_drawing_child_structure(kind, children) {
        return false;
    }
    match kind {
        NodeKind::Drawing => {
            let anchor_elements = children
                .iter()
                .filter(|c| {
                    matches!(
                        c.kind(),
                        Some(NodeKind::InlineDrawing | NodeKind::AnchoredDrawing)
                    ) || c.as_element().is_some_and(|e| {
                        e.kind == NodeKind::Generic
                            && e.namespace == XmlNamespace::Wp
                            && matches!(e.local_name.as_ref(), "inline" | "anchor")
                    })
                })
                .count();
            local_name == "drawing" && anchor_elements == 1
        }
        NodeKind::InlineDrawing => local_name == "inline",
        NodeKind::AnchoredDrawing => local_name == "anchor" && anchor_attributes_valid(attrs),
        NodeKind::DrawingExtent => {
            local_name == "extent"
                && non_negative_emu_valid(attrs, "cx")
                && non_negative_emu_valid(attrs, "cy")
                && children.is_empty()
        }
        NodeKind::DrawingEffectExtent => {
            local_name == "effectExtent"
                && effect_extent_attributes_valid(attrs)
                && children.is_empty()
        }
        NodeKind::DrawingGraphicFramePr => {
            if local_name != "cNvGraphicFramePr" {
                return false;
            }
            let mut lock_count = 0usize;
            for child in children {
                let Some(elem) = child.as_element() else {
                    return false;
                };
                if elem.kind != NodeKind::Generic || elem.namespace != XmlNamespace::DrawingMl {
                    return false;
                }
                match elem.local_name.as_ref() {
                    "graphicFrameLocks" => lock_count += 1,
                    "extLst" => {}
                    _ => return false,
                }
            }
            lock_count <= 1
        }
        NodeKind::DrawingDocPr => {
            local_name == "docPr"
                && children.iter().all(|c| {
                    c.as_element().is_some_and(|e| {
                        e.kind == NodeKind::Generic
                            && e.namespace == XmlNamespace::DrawingMl
                            && matches!(
                                e.local_name.as_ref(),
                                "hlinkClick" | "hlinkHover" | "extLst"
                            )
                    })
                })
        }
        NodeKind::DrawingGraphic => {
            local_name == "graphic"
                && count_kind(children, NodeKind::DrawingGraphicData) <= 1
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(NodeKind::DrawingGraphicData | NodeKind::Generic)
                    )
                })
        }
        NodeKind::DrawingGraphicData => {
            local_name == "graphicData"
                && schema_attribute_value(attrs, "uri") == Some(PIC_NS)
                && count_kind(children, NodeKind::Picture) <= 1
                && children
                    .iter()
                    .all(|c| matches!(c.kind(), Some(NodeKind::Picture | NodeKind::Generic)))
        }
        NodeKind::DrawingSimplePos => {
            local_name == "simplePos"
                && signed_coordinate_valid(attrs, "x")
                && signed_coordinate_valid(attrs, "y")
                && children.is_empty()
        }
        NodeKind::DrawingPositionH | NodeKind::DrawingPositionV => {
            drawing_position_valid(kind, local_name, attrs, children)
        }
        NodeKind::DrawingPositionAlign | NodeKind::DrawingPositionOffset => {
            let expected = if kind == NodeKind::DrawingPositionAlign {
                "align"
            } else {
                "posOffset"
            };
            local_name == expected
                && children
                    .iter()
                    .all(|c| c.is_text() || c.kind() == Some(NodeKind::Generic))
        }
        NodeKind::DrawingWrapNone
        | NodeKind::DrawingWrapSquare
        | NodeKind::DrawingWrapTight
        | NodeKind::DrawingWrapThrough
        | NodeKind::DrawingWrapTopBottom
        | NodeKind::DrawingWrapPolygon
        | NodeKind::DrawingWrapPolygonStart
        | NodeKind::DrawingWrapPolygonLineTo => {
            validate_wrap_subnode(kind, local_name, attrs, children)
        }
        _ => validate_picture_subnode(kind, local_name, attrs, children),
    }
}

pub(super) fn valid_sdt_children(children: &[OoxmlNode]) -> bool {
    let mut stage = 0u8;
    let mut seen_pr = false;
    let mut seen_end = false;
    let mut seen_content = false;
    for child in children {
        match child.kind() {
            Some(NodeKind::ContentControlProperties) => {
                if stage > 0 || seen_pr {
                    return false;
                }
                seen_pr = true;
                stage = 1;
            }
            Some(NodeKind::ContentControlEndProperties) => {
                if stage > 1 || seen_end {
                    return false;
                }
                seen_end = true;
                stage = 2;
            }
            Some(NodeKind::ContentControlContent) => {
                if stage > 2 || seen_content {
                    return false;
                }
                seen_content = true;
                stage = 3;
            }
            None => return false,
            Some(NodeKind::Generic | NodeKind::BookmarkStart | NodeKind::BookmarkEnd) => {}
            _ => return false,
        }
    }
    true
}

pub(super) fn valid_sdt_properties_children(children: &[OoxmlNode]) -> bool {
    let mut last_seq: Option<usize> = None;
    let mut seen_type = false;
    let mut seen_seq = [false; 11];
    for child in children {
        let Some(elem) = child.as_element() else {
            return false;
        };
        match elem.kind {
            NodeKind::RunProperties => {
                if seen_seq[0] || seen_type || last_seq.is_some_and(|prev| prev > 0) {
                    return false;
                }
                seen_seq[0] = true;
                last_seq = Some(0);
            }
            NodeKind::ContentControlDropDownList
            | NodeKind::ContentControlComboBox
            | NodeKind::ContentControlDate
            | NodeKind::ContentControlText
            | NodeKind::ContentControlPicture => {
                if seen_type {
                    return false;
                }
                seen_type = true;
            }
            NodeKind::ContentControlDataBinding => {
                let idx = 8usize;
                if seen_seq[idx] || seen_type || last_seq.is_some_and(|prev| prev > idx) {
                    return false;
                }
                seen_seq[idx] = true;
                last_seq = Some(idx);
            }
            NodeKind::ContentControlCheckbox => {}
            NodeKind::Generic => {
                if elem.namespace != XmlNamespace::Wml {
                    continue;
                }
                if let Some(idx) = SDT_PR_SEQUENCE
                    .iter()
                    .position(|&name| name == elem.local_name.as_ref())
                {
                    if seen_seq[idx] || seen_type || last_seq.is_some_and(|prev| prev > idx) {
                        return false;
                    }
                    seen_seq[idx] = true;
                    last_seq = Some(idx);
                } else if SDT_PR_TYPE_LOCAL_NAMES.contains(&elem.local_name.as_ref()) {
                    if seen_type {
                        return false;
                    }
                    seen_type = true;
                }
            }
            _ => return false,
        }
    }
    true
}

pub(super) fn valid_sdt_kind(kind: NodeKind, children: &[OoxmlNode]) -> bool {
    match kind {
        NodeKind::ContentControl => valid_sdt_children(children),
        NodeKind::ContentControlProperties => valid_sdt_properties_children(children),
        NodeKind::ContentControlEndProperties => {
            children
                .iter()
                .all(|c| matches!(c.kind(), Some(NodeKind::RunProperties | NodeKind::Generic)))
                && count_kind(children, NodeKind::RunProperties) <= 1
        }
        NodeKind::ContentControlContent => children.iter().all(|c| {
            matches!(
                c.kind(),
                Some(
                    NodeKind::Paragraph
                        | NodeKind::Table
                        | NodeKind::Run
                        | NodeKind::TableRow
                        | NodeKind::TableCell
                        | NodeKind::ContentControl
                        | NodeKind::Hyperlink
                        | NodeKind::BookmarkStart
                        | NodeKind::BookmarkEnd
                        | NodeKind::CommentRangeStart
                        | NodeKind::CommentRangeEnd
                        | NodeKind::RevisionInsert
                        | NodeKind::RevisionDelete
                        | NodeKind::RevisionMoveFrom
                        | NodeKind::RevisionMoveTo
                        | NodeKind::Generic
                )
            )
        }),
        NodeKind::ContentControlDropDownList | NodeKind::ContentControlComboBox => {
            children.iter().all(|c| {
                matches!(
                    c.kind(),
                    Some(NodeKind::ContentControlListItem | NodeKind::Generic)
                )
            })
        }
        NodeKind::ContentControlDate => {
            children.iter().all(|c| {
                matches!(
                    c.kind(),
                    Some(
                        NodeKind::ContentControlDateFormat
                            | NodeKind::ContentControlLid
                            | NodeKind::ContentControlStoreMappedDataAs
                            | NodeKind::ContentControlCalendar
                            | NodeKind::Generic
                    )
                )
            }) && count_kind(children, NodeKind::ContentControlDateFormat) <= 1
                && count_kind(children, NodeKind::ContentControlLid) <= 1
                && count_kind(children, NodeKind::ContentControlStoreMappedDataAs) <= 1
                && count_kind(children, NodeKind::ContentControlCalendar) <= 1
        }
        NodeKind::ContentControlCheckbox => {
            children.iter().all(|c| {
                matches!(
                    c.kind(),
                    Some(
                        NodeKind::ContentControlChecked
                            | NodeKind::ContentControlCheckedState
                            | NodeKind::ContentControlUncheckedState
                            | NodeKind::Generic
                    )
                )
            }) && count_kind(children, NodeKind::ContentControlChecked) <= 1
                && count_kind(children, NodeKind::ContentControlCheckedState) <= 1
                && count_kind(children, NodeKind::ContentControlUncheckedState) <= 1
        }
        NodeKind::ContentControlListItem
        | NodeKind::ContentControlDateFormat
        | NodeKind::ContentControlLid
        | NodeKind::ContentControlStoreMappedDataAs
        | NodeKind::ContentControlCalendar
        | NodeKind::ContentControlText
        | NodeKind::ContentControlPicture
        | NodeKind::ContentControlDataBinding
        | NodeKind::ContentControlChecked
        | NodeKind::ContentControlCheckedState
        | NodeKind::ContentControlUncheckedState => children.is_empty(),
        _ => false,
    }
}

pub(super) fn valid_ruby_children(children: &[OoxmlNode]) -> bool {
    let mut seen_pr = false;
    let mut seen_rt = false;
    let mut seen_base = false;
    for child in children {
        match child.kind() {
            Some(NodeKind::RubyProperties) => {
                if seen_pr || seen_rt || seen_base {
                    return false;
                }
                seen_pr = true;
            }
            Some(NodeKind::RubyText) => {
                if seen_rt || seen_base {
                    return false;
                }
                seen_rt = true;
            }
            Some(NodeKind::RubyBase) => {
                if seen_base {
                    return false;
                }
                seen_base = true;
            }
            Some(NodeKind::Generic) => {}
            _ => return false,
        }
    }
    true
}

pub(crate) fn valid_known_kind(kind: NodeKind, children: &[OoxmlNode]) -> bool {
    if kind.is_drawing_kind() {
        return valid_drawing_child_structure(kind, children);
    }
    match kind {
        NodeKind::Document => {
            children.iter().all(|c| {
                c.kind() == Some(NodeKind::Body)
                    || c.kind().is_some_and(NodeKind::is_preserved_child)
            }) && count_kind(children, NodeKind::Body) == 1
        }
        NodeKind::Body => children.iter().all(|c| {
            c.kind().is_some_and(|k| {
                matches!(k, NodeKind::Paragraph | NodeKind::Table | NodeKind::SubDoc)
                    || k.is_preserved_child()
            })
        }),
        NodeKind::Comment | NodeKind::Note | NodeKind::TableCell => children.iter().all(|c| {
            c.kind().is_some_and(|k| {
                matches!(k, NodeKind::Paragraph | NodeKind::Table) || k.is_preserved_child()
            })
        }),
        NodeKind::Paragraph => {
            let p_pr_idx = children
                .iter()
                .position(|c| c.kind() == Some(NodeKind::ParagraphProperties));
            children.iter().all(|c| {
                c.kind().is_some_and(|k| {
                    matches!(
                        k,
                        NodeKind::ParagraphProperties
                            | NodeKind::Run
                            | NodeKind::FldSimple
                            | NodeKind::SubDoc
                    ) || k.is_content_revision_kind()
                        || k.is_preserved_child()
                })
            }) && p_pr_idx.is_none_or(|i| i == 0)
                && count_kind(children, NodeKind::ParagraphProperties) <= 1
        }
        NodeKind::Hyperlink
        | NodeKind::RevisionInsert
        | NodeKind::RevisionDelete
        | NodeKind::RevisionMoveFrom
        | NodeKind::RevisionMoveTo => children.iter().all(|c| {
            c.kind().is_some_and(|k| {
                matches!(k, NodeKind::Run | NodeKind::Drawing | NodeKind::FldSimple)
                    || k.is_content_revision_kind()
                    || k.is_preserved_child()
            })
        }),
        NodeKind::Run => {
            let r_pr_idx = children
                .iter()
                .position(|c| c.kind() == Some(NodeKind::RunProperties));
            children.iter().all(|c| {
                matches!(
                    c.kind(),
                    Some(
                        NodeKind::RunProperties
                            | NodeKind::Text
                            | NodeKind::DeletedText
                            | NodeKind::Tab
                            | NodeKind::HardBreak
                            | NodeKind::BookmarkStart
                            | NodeKind::BookmarkEnd
                            | NodeKind::CommentReference
                            | NodeKind::FldChar
                            | NodeKind::InstrText
                            | NodeKind::NoteReference
                            | NodeKind::NoteRef
                            | NodeKind::Separator
                            | NodeKind::ContinuationSeparator
                            | NodeKind::Drawing
                            | NodeKind::EmbeddedObject
                            | NodeKind::Ruby
                            | NodeKind::Generic
                    )
                )
            }) && r_pr_idx.is_none_or(|i| i == 0)
                && count_kind(children, NodeKind::RunProperties) <= 1
                && !children.iter().any(|c| {
                    c.kind() == Some(NodeKind::Generic)
                        && c.as_element().is_some_and(|e| e.is_wml("rPr"))
                })
        }
        NodeKind::Ruby => valid_ruby_children(children),
        NodeKind::RubyText | NodeKind::RubyBase => children.iter().all(|c| {
            c.kind().is_some_and(|k| {
                matches!(k, NodeKind::Run | NodeKind::FldSimple)
                    || k.is_content_revision_kind()
                    || k.is_preserved_child()
            })
        }),
        NodeKind::RunProperties
        | NodeKind::RubyProperties
        | NodeKind::FldChar
        | NodeKind::TableGrid
        | NodeKind::TableProperties
        | NodeKind::EmbeddedObject => children.iter().all(|c| c.kind() == Some(NodeKind::Generic)),
        NodeKind::ParagraphProperties => {
            let r_pr_idx = children
                .iter()
                .position(|c| c.kind() == Some(NodeKind::RunProperties));
            children
                .iter()
                .all(|c| matches!(c.kind(), Some(NodeKind::RunProperties | NodeKind::Generic)))
                && count_kind(children, NodeKind::RunProperties) <= 1
                && r_pr_idx.is_none_or(|idx| {
                    children[idx + 1..].iter().all(|after| {
                        after.as_element().is_some_and(|e| {
                            e.kind == NodeKind::Generic
                                && e.namespace == XmlNamespace::Wml
                                && matches!(e.local_name.as_ref(), "sectPr" | "pPrChange")
                        })
                    })
                })
        }
        NodeKind::Text | NodeKind::DeletedText | NodeKind::InstrText => {
            children.iter().all(OoxmlNode::is_text)
        }
        NodeKind::Tab
        | NodeKind::HardBreak
        | NodeKind::BookmarkStart
        | NodeKind::BookmarkEnd
        | NodeKind::MoveFromRangeStart
        | NodeKind::MoveFromRangeEnd
        | NodeKind::MoveToRangeStart
        | NodeKind::MoveToRangeEnd
        | NodeKind::CommentRangeStart
        | NodeKind::CommentRangeEnd
        | NodeKind::CommentReference
        | NodeKind::NoteReference
        | NodeKind::NoteRef
        | NodeKind::Separator
        | NodeKind::ContinuationSeparator
        | NodeKind::SubDoc => children.is_empty(),
        NodeKind::FldSimple => children.iter().all(|c| {
            c.kind().is_some_and(|k| {
                k == NodeKind::Run || k.is_content_revision_kind() || k.is_preserved_child()
            })
        }),
        NodeKind::Comments => children.iter().all(|c| {
            c.kind()
                .is_some_and(|k| k == NodeKind::Comment || k.is_preserved_child())
        }),
        NodeKind::Footnotes | NodeKind::Endnotes => children
            .iter()
            .all(|c| matches!(c.kind(), Some(NodeKind::Note | NodeKind::Generic))),
        NodeKind::Table => {
            children.iter().all(|c| {
                c.kind().is_some_and(|k| {
                    matches!(
                        k,
                        NodeKind::TableRow | NodeKind::TableProperties | NodeKind::TableGrid
                    ) || k.is_preserved_child()
                })
            }) && count_kind(children, NodeKind::TableProperties) <= 1
                && count_kind(children, NodeKind::TableGrid) <= 1
        }
        NodeKind::TableRow => children.iter().all(|c| {
            c.kind()
                .is_some_and(|k| k == NodeKind::TableCell || k.is_preserved_child())
        }),
        NodeKind::Generic => false,
        _ => valid_sdt_kind(kind, children),
    }
}
