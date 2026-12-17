use super::{
    BTreeMap, BorderEdgeName, BorderEdgeWrite, CommandError, EditorSession, ListKind,
    MAX_PAGE_SIZE_TWIPS, MAX_TWIPS_SIGNED, NodeId, NodeKind, OoxmlElement, OoxmlNode, StoryScope,
    Value, collect_story_paragraphs, find_element_in_part, opt_f64, opt_i32, opt_str,
};

pub(super) fn collect_abstract_bullet_kinds(
    num_part: &rocx_store::OoxmlPart,
) -> BTreeMap<String, bool> {
    let mut abs_kinds: BTreeMap<String, bool> = BTreeMap::new();
    for child in &num_part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.is_wml("abstractNum")
            && let Some(abs_id) = elem.wml_attr("abstractNumId")
        {
            let is_bullet = elem.children.iter().any(|c| {
                c.as_element().is_some_and(|lvl| {
                    lvl.is_wml("lvl")
                        && lvl.children.iter().any(|lc| {
                            lc.as_element().is_some_and(|nf| {
                                nf.is_wml("numFmt") && nf.wml_attr("val") == Some("bullet")
                            })
                        })
                })
            });
            abs_kinds.insert(abs_id.to_owned(), is_bullet);
        }
    }
    abs_kinds
}

pub(crate) fn num_id_list_kind(session: &EditorSession, num_id: &str) -> Option<ListKind> {
    let num_part_id = rocx_contracts::PartId::new("word/numbering.xml").ok()?;
    let num_part = session.package().part(&num_part_id)?;
    let abs_ref = num_part.root.children.iter().find_map(|child| {
        let elem = child.as_element()?;
        if !elem.is_wml("num") || elem.wml_attr("numId") != Some(num_id) {
            return None;
        }
        elem.children.iter().find_map(|c| {
            c.as_element()
                .filter(|e| e.is_wml("abstractNumId"))
                .and_then(|e| e.wml_attr("val"))
        })
    })?;
    let is_bullet = num_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|elem| elem.is_wml("abstractNum") && elem.wml_attr("abstractNumId") == Some(abs_ref))
        .is_some_and(|elem| {
            elem.children.iter().any(|c| {
                c.as_element().is_some_and(|lvl| {
                    lvl.is_wml("lvl")
                        && lvl.children.iter().any(|lc| {
                            lc.as_element().is_some_and(|nf| {
                                nf.is_wml("numFmt") && nf.wml_attr("val") == Some("bullet")
                            })
                        })
                })
            })
        });
    Some(if is_bullet {
        ListKind::Bullet
    } else {
        ListKind::Ordered
    })
}

pub(super) fn choose_num_id_for_kind(session: &EditorSession, kind: ListKind) -> String {
    let Ok(num_part_id) = rocx_contracts::PartId::new("word/numbering.xml") else {
        return "1".to_owned();
    };
    let Some(num_part) = session.package().part(&num_part_id) else {
        return "1".to_owned();
    };
    let mut max_id = 0u32;
    let abs_kinds = collect_abstract_bullet_kinds(num_part);
    for child in &num_part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.is_wml("num")
            && let Some(nid_str) = elem.wml_attr("numId")
        {
            if let Ok(n) = nid_str.parse::<u32>() {
                max_id = max_id.max(n);
            }
            let abs_ref = elem.children.iter().find_map(|c| {
                c.as_element()
                    .filter(|e| e.is_wml("abstractNumId"))
                    .and_then(|e| e.wml_attr("val"))
            });
            if let Some(abs_id) = abs_ref
                && let Some(&is_bullet) = abs_kinds.get(abs_id)
                && is_bullet == matches!(kind, ListKind::Bullet)
            {
                return nid_str.to_owned();
            }
        }
    }
    (max_id + 1).to_string()
}

pub(in super::super) fn body_anchor_paragraph(session: &EditorSession) -> Option<NodeId> {
    matches!(session.selection().story(), StoryScope::Body)
        .then_some(session.ordered_selection().start.paragraph_id)
}

pub(super) fn current_body_page_dims(session: &EditorSession) -> (i32, i32) {
    let body = &session.package().main_part().root;
    let body_elem = body
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("body")));
    let sect = body_elem.and_then(|b| {
        b.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("sectPr")))
    });
    let pg_sz = sect.and_then(|s| {
        s.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pgSz")))
    });
    let w = pg_sz
        .and_then(|e| e.wml_attr("w"))
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(12_240);
    let h = pg_sz
        .and_then(|e| e.wml_attr("h"))
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(15_840);
    (w, h)
}

pub(in super::super) fn paragraph_has_sect_pr(para: &OoxmlElement) -> bool {
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .is_some_and(|ppr| {
            ppr.children
                .iter()
                .any(|c| c.as_element().is_some_and(|e| e.is_wml("sectPr")))
        })
}

pub(in super::super) fn find_new_tail_paragraph_in_part(
    part: &rocx_store::OoxmlPart,
    created: &[NodeId],
    head_id: NodeId,
) -> NodeId {
    for &cid in created {
        if let Some(elem) = find_element_in_part(part, cid)
            && elem.kind == NodeKind::Paragraph
        {
            return cid;
        }
    }
    let paras = collect_story_paragraphs(part);
    if let Some(pos) = paras.iter().position(|&id| id == head_id)
        && let Some(&next) = paras.get(pos + 1)
    {
        return next;
    }
    head_id
}

pub(super) fn find_new_tail_paragraph(
    session: &EditorSession,
    created: &[NodeId],
    head_id: NodeId,
) -> NodeId {
    find_new_tail_paragraph_in_part(session.package().main_part(), created, head_id)
}

pub(super) fn parse_opt_twips(
    map: &serde_json::Map<String, Value>,
    twips_key: &str,
    pt_key: &str,
) -> Result<Option<i32>, CommandError> {
    if let Some(t) = opt_i32(map, twips_key)? {
        if !(0..=MAX_TWIPS_SIGNED).contains(&t) {
            return Err(CommandError::BadRequest(format!(
                "`{twips_key}` must be 0..={MAX_TWIPS_SIGNED}"
            )));
        }
        return Ok(Some(t));
    }
    if let Some(pt) = opt_f64(map, pt_key)? {
        if !pt.is_finite() || pt < 0.0 || pt > (MAX_TWIPS_SIGNED as f64) / 20.0 {
            return Err(CommandError::BadRequest(format!("invalid `{pt_key}`")));
        }
        return Ok(Some((pt * 20.0).round() as i32));
    }
    Ok(None)
}

pub(super) fn parse_opt_signed_twips(
    map: &serde_json::Map<String, Value>,
    twips_key: &str,
    pt_key: &str,
) -> Result<Option<i32>, CommandError> {
    if let Some(t) = opt_i32(map, twips_key)? {
        if !(-MAX_TWIPS_SIGNED..=MAX_TWIPS_SIGNED).contains(&t) {
            return Err(CommandError::BadRequest(format!(
                "`{twips_key}` out of twips range"
            )));
        }
        return Ok(Some(t));
    }
    if let Some(pt) = opt_f64(map, pt_key)? {
        let twips = (pt * 20.0).round();
        if !pt.is_finite() || !(-MAX_TWIPS_SIGNED as f64..=MAX_TWIPS_SIGNED as f64).contains(&twips)
        {
            return Err(CommandError::BadRequest(format!("invalid `{pt_key}`")));
        }
        return Ok(Some(twips as i32));
    }
    Ok(None)
}

pub(super) fn parse_opt_page_twips(
    map: &serde_json::Map<String, Value>,
    twips_key: &str,
    pt_key: &str,
) -> Result<Option<i32>, CommandError> {
    if let Some(t) = opt_i32(map, twips_key)? {
        if !(1..=MAX_PAGE_SIZE_TWIPS).contains(&t) {
            return Err(CommandError::BadRequest(format!(
                "`{twips_key}` must be 1..={MAX_PAGE_SIZE_TWIPS}"
            )));
        }
        return Ok(Some(t));
    }
    if let Some(pt) = opt_f64(map, pt_key)? {
        if !pt.is_finite() || pt <= 0.0 || pt > (MAX_PAGE_SIZE_TWIPS as f64) / 20.0 {
            return Err(CommandError::BadRequest(format!("invalid `{pt_key}`")));
        }
        return Ok(Some(((pt * 20.0).round() as i32).max(1)));
    }
    Ok(None)
}

pub(super) fn parse_paragraph_border_edges(
    map: &serde_json::Map<String, Value>,
) -> Result<Vec<BorderEdgeWrite>, CommandError> {
    parse_border_edges(map, true)
}

pub(super) fn parse_border_edge_name(
    raw: &str,
    allow_between_bar: bool,
) -> Result<BorderEdgeName, CommandError> {
    match raw {
        "top" => Ok(BorderEdgeName::Top),
        "left" => Ok(BorderEdgeName::Left),
        "bottom" => Ok(BorderEdgeName::Bottom),
        "right" => Ok(BorderEdgeName::Right),
        "between" if allow_between_bar => Ok(BorderEdgeName::Between),
        "bar" if allow_between_bar => Ok(BorderEdgeName::Bar),
        other => Err(CommandError::BadRequest(format!(
            "unsupported border edge `{other}`"
        ))),
    }
}

pub(super) fn parse_border_edges(
    map: &serde_json::Map<String, Value>,
    allow_between_bar: bool,
) -> Result<Vec<BorderEdgeWrite>, CommandError> {
    let Some(raw) = map.get("edges") else {
        return Ok(Vec::new());
    };
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`edges` must be an array".to_owned()))?;
    parse_border_edges_array(arr, allow_between_bar)
}

pub(in super::super) fn parse_border_edges_array(
    arr: &[Value],
    allow_between_bar: bool,
) -> Result<Vec<BorderEdgeWrite>, CommandError> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item
            .as_object()
            .ok_or_else(|| CommandError::BadRequest("border edge must be object".to_owned()))?;
        let edge = parse_border_edge_name(super::super::req_str(obj, "edge")?, allow_between_bar)?;
        let val = super::super::req_str(obj, "val")?;
        let size_eighths_pt = super::super::opt_u32(obj, "sizeEighthsPt")?;
        if size_eighths_pt.is_some_and(|sz| sz > 255) {
            return Err(CommandError::BadRequest(
                "`sizeEighthsPt` must be <= 255".to_owned(),
            ));
        }
        let space_pt = super::super::opt_u32(obj, "spacePt")?;
        if space_pt.is_some_and(|sp| sp > 31) {
            return Err(CommandError::BadRequest(
                "`spacePt` must be <= 31".to_owned(),
            ));
        }
        let mut bw = BorderEdgeWrite::new(edge, val);
        bw.size_eighths_pt = size_eighths_pt;
        bw.space_pt = space_pt;
        bw.color = opt_str(obj, "color")?
            .map(validate_hex_or_auto)
            .transpose()?;
        out.push(bw);
    }
    Ok(out)
}

pub(super) fn validate_underline_val(raw: &str) -> Result<String, CommandError> {
    match raw {
        "single" | "words" | "double" | "thick" | "dotted" | "dottedHeavy" | "dash"
        | "dashedHeavy" | "dashLong" | "dashLongHeavy" | "dotDash" | "dashDotHeavy"
        | "dotDotDash" | "dashDotDotHeavy" | "wave" | "wavyHeavy" | "wavyDouble" | "none" => {
            Ok(raw.to_owned())
        }
        _ => Err(CommandError::BadRequest(format!(
            "unsupported underline pattern `{raw}`"
        ))),
    }
}

pub(crate) fn validate_hex_or_auto(raw: &str) -> Result<String, CommandError> {
    if raw == "auto" {
        return Ok("auto".to_owned());
    }
    validate_hex_rgb(raw)
}

pub(crate) fn validate_hex_rgb(raw: &str) -> Result<String, CommandError> {
    let trimmed = raw.strip_prefix('#').unwrap_or(raw);
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(trimmed.to_ascii_uppercase())
    } else {
        Err(CommandError::BadRequest(format!(
            "color `{raw}` must be 6-hex RGB"
        )))
    }
}

pub(super) fn validate_highlight_name(raw: &str) -> Result<&'static str, CommandError> {
    match raw {
        "black" => Ok("black"),
        "blue" => Ok("blue"),
        "cyan" => Ok("cyan"),
        "green" => Ok("green"),
        "magenta" => Ok("magenta"),
        "red" => Ok("red"),
        "yellow" => Ok("yellow"),
        "white" => Ok("white"),
        "darkBlue" => Ok("darkBlue"),
        "darkCyan" => Ok("darkCyan"),
        "darkGreen" => Ok("darkGreen"),
        "darkMagenta" => Ok("darkMagenta"),
        "darkRed" => Ok("darkRed"),
        "darkYellow" => Ok("darkYellow"),
        "darkGray" => Ok("darkGray"),
        "lightGray" => Ok("lightGray"),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported highlight color `{raw}`"
        ))),
    }
}

pub(crate) fn is_xml_safe(s: &str) -> bool {
    !s.chars()
        .any(|c| matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}'))
}
