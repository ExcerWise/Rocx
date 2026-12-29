use super::{
    ChromeMode, CommandError, EditorSession, FULL_CIRCLE_60K, NodeKind, OoxmlElement,
    ParagraphComposerMode, ROTATE_STEP_60K, TextDirection, Value, XmlNamespace,
    active_selection_subdoc_info, equation_remove_params, find_element_in_part,
    header_footer_contextual_params, json, read_paragraph_composer, require_scalar_or_object,
    story_part, wrap_scalar_or_object,
};

pub(super) fn export_params(
    slot_id: &str,
    format: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Ok(json!({ "format": format })),
        Some(Value::String(path)) => Ok(json!({ "path": path, "format": format })),
        Some(Value::Object(mut map)) => {
            map.insert("format".to_owned(), Value::String(format.to_owned()));
            Ok(Value::Object(map))
        }
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

pub(super) fn columns_params(value: Option<Value>) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Err(CommandError::BadRequest(
            "slot `layout.columns` requires a column count or parameters object".to_owned(),
        )),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(Value::Number(n)) => {
            let count = n.as_u64().ok_or_else(|| {
                CommandError::BadRequest("unsupported column count for `layout.columns`".to_owned())
            })?;
            Ok(json!({ "count": count, "equalWidth": true, "spaceTwips": 720 }))
        }
        Some(Value::String(s)) => {
            let count: u64 = match s.as_str() {
                "one" => 1,
                "two" => 2,
                "three" => 3,
                other => other.parse::<u64>().map_err(|_| {
                    CommandError::BadRequest(format!(
                        "unsupported columns preset `{other}` for `layout.columns`"
                    ))
                })?,
            };
            Ok(json!({ "count": count, "equalWidth": true, "spaceTwips": 720 }))
        }
        Some(_) => Err(CommandError::BadRequest(
            "unsupported value type for slot `layout.columns`".to_owned(),
        )),
    }
}

pub(super) fn line_numbers_params(value: Option<Value>) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Err(CommandError::BadRequest(
            "slot `layout.lineNumbers` requires a mode or parameters object".to_owned(),
        )),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(Value::String(s)) => match s.as_str() {
            "none" | "continuous" | "restartPage" | "restartSection" | "options" => {
                Ok(json!({ "mode": s }))
            }
            other => Err(CommandError::BadRequest(format!(
                "unsupported line numbers preset `{other}` for `layout.lineNumbers`"
            ))),
        },
        Some(_) => Err(CommandError::BadRequest(
            "unsupported value type for slot `layout.lineNumbers`".to_owned(),
        )),
    }
}

pub(super) fn margins_params(value: Option<Value>) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Err(CommandError::BadRequest(
            "slot `layout.margins` requires a value or parameters object".to_owned(),
        )),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(Value::String(preset)) => match preset.as_str() {
            "normal" => Ok(json!({
                "topTwips": 1440,
                "rightTwips": 1440,
                "bottomTwips": 1440,
                "leftTwips": 1440
            })),
            "narrow" => Ok(json!({
                "topTwips": 720,
                "rightTwips": 720,
                "bottomTwips": 720,
                "leftTwips": 720
            })),
            "moderate" => Ok(json!({
                "topTwips": 1440,
                "rightTwips": 1080,
                "bottomTwips": 1440,
                "leftTwips": 1080
            })),
            "wide" => Ok(json!({
                "topTwips": 1440,
                "rightTwips": 2880,
                "bottomTwips": 1440,
                "leftTwips": 2880
            })),
            other => Err(CommandError::BadRequest(format!(
                "unsupported margin preset `{other}`"
            ))),
        },
        Some(_) => Err(CommandError::BadRequest(
            "unsupported value type for slot `layout.margins`".to_owned(),
        )),
    }
}

pub(super) fn toggle_chrome_mode_params(
    session: &EditorSession,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => {
            let next = match session.chrome_mode() {
                ChromeMode::ModernRibbon => "classic",
                ChromeMode::ClassicMenus => "modern",
            };
            Ok(json!({ "mode": next }))
        }
        other => wrap_scalar_or_object("view.chrome_mode", "mode", other, false, false, true),
    }
}

pub(super) fn toggle_direction_params(
    session: &EditorSession,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => {
            let next = match session.direction() {
                TextDirection::Ltr => "rtl",
                TextDirection::Rtl => "ltr",
            };
            Ok(json!({ "direction": next }))
        }
        other => wrap_scalar_or_object("view.direction", "direction", other, false, false, true),
    }
}

pub(super) fn toggle_paragraph_composer_params(
    session: &EditorSession,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => {
            let next = match read_paragraph_composer(session.package()) {
                ParagraphComposerMode::Greedy => "multiLine",
                ParagraphComposerMode::MultiLine => "greedy",
            };
            Ok(json!({ "mode": next }))
        }
        other => wrap_scalar_or_object(
            "layout.paragraphComposer",
            "mode",
            other,
            false,
            false,
            true,
        ),
    }
}

pub(super) fn object_or_default(
    slot_id: &str,
    value: Option<Value>,
    default: Value,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

pub(super) fn require_object_params(
    slot_id: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        None | Some(Value::Null) => Err(CommandError::BadRequest(format!(
            "slot `{slot_id}` requires parameters object"
        ))),
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

pub(super) fn find_picture_xfrm(root: &OoxmlElement) -> Option<&OoxmlElement> {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if (elem.kind == NodeKind::PictureShapeProperties
            || (matches!(elem.namespace, XmlNamespace::Pic | XmlNamespace::Wps)
                && elem.local_name.as_ref() == "spPr"))
            && let Some(xfrm) = elem.children.iter().find_map(|c| {
                c.as_element()
                    .filter(|e| {
                        e.kind == NodeKind::PictureTransform
                            || (e.namespace == XmlNamespace::DrawingMl
                                && e.local_name.as_ref() == "xfrm")
                    })
                    .map(AsRef::as_ref)
            })
        {
            return Some(xfrm);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn selected_drawing_xfrm_state(session: &EditorSession) -> (i64, bool, bool) {
    let Some(drawing_id) = session.selection().selected_drawing() else {
        return (0, false, false);
    };
    let Some(part) = story_part(session.package(), session.selection().story()) else {
        return (0, false, false);
    };
    let Some(drawing) = find_element_in_part(part, drawing_id) else {
        return (0, false, false);
    };
    let Some(xfrm) = find_picture_xfrm(drawing) else {
        return (0, false, false);
    };
    let rot = xfrm
        .attr(&XmlNamespace::None, "rot")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map_or(0, |v| v.rem_euclid(FULL_CIRCLE_60K));
    let flip_h = matches!(
        xfrm.attr(&XmlNamespace::None, "flipH").map(str::trim),
        Some("1" | "true")
    );
    let flip_v = matches!(
        xfrm.attr(&XmlNamespace::None, "flipV").map(str::trim),
        Some("1" | "true")
    );
    (rot, flip_h, flip_v)
}

pub(super) fn shape_color_slot_params(
    slot_id: &str,
    key: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Ok(json!({ key: Value::Null })),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(Value::String(s)) => {
            if s.eq_ignore_ascii_case("clear") || s.eq_ignore_ascii_case("none") {
                Ok(json!({ key: Value::Null }))
            } else {
                Ok(json!({ key: s }))
            }
        }
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

pub(super) fn image_transform_slot_params(
    session: &EditorSession,
    slot_id: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => {
            let (cur_rot, cur_flip_h, cur_flip_v) = selected_drawing_xfrm_state(session);
            match slot_id {
                "image.rotateClockwise" | "shape.rotateClockwise" => {
                    let next_rot = (cur_rot + ROTATE_STEP_60K).rem_euclid(FULL_CIRCLE_60K);
                    Ok(json!({ "rotation60k": next_rot }))
                }
                "image.flipHorizontal" | "shape.flipHorizontal" => {
                    Ok(json!({ "flipH": !cur_flip_h }))
                }
                "image.flipVertical" | "shape.flipVertical" => Ok(json!({ "flipV": !cur_flip_v })),
                _ => unreachable!("only called for drawing transform slots"),
            }
        }
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

pub(super) fn build_slot_params(
    session: &EditorSession,
    slot_id: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    match slot_id {
        "file.exportMarkdown" => export_params(slot_id, "md", value),
        "file.exportOdt" => export_params(slot_id, "odt", value),
        "file.exportFodt" => export_params(slot_id, "fodt", value),
        "file.exportHwpx" => export_params(slot_id, "hwpx", value),
        "file.exportRtf" => export_params(slot_id, "rtf", value),
        "file.exportTxt" => export_params(slot_id, "txt", value),
        "file.exportHtml" => export_params(slot_id, "html", value),
        "file.exportEpub" => export_params(slot_id, "epub", value),
        "file.exportPdf" => export_params(slot_id, "pdf", value),
        "edit.pastePlain" => match value {
            None | Some(Value::Null) => Ok(json!({ "mode": "keepTextOnly" })),
            Some(Value::Object(mut map)) => {
                map.insert("mode".to_owned(), Value::String("keepTextOnly".to_owned()));
                Ok(Value::Object(map))
            }
            Some(Value::String(text)) => Ok(json!({ "mode": "keepTextOnly", "plainText": text })),
            Some(_) => Err(CommandError::BadRequest(format!(
                "unsupported value type for slot `{slot_id}`"
            ))),
        },
        "edit.find" => require_scalar_or_object(slot_id, "query", value, false, false, true),
        "text.bold"
        | "text.italic"
        | "text.strike"
        | "text.subscript"
        | "text.superscript"
        | "paragraph.contextualSpacing" => {
            wrap_scalar_or_object(slot_id, "value", value, true, false, false)
        }
        "text.underline" => wrap_scalar_or_object(slot_id, "value", value, true, false, true),
        "text.color" | "text.highlight" => {
            require_scalar_or_object(slot_id, "color", value, false, false, true)
        }
        "format.emphasisMark" => {
            require_scalar_or_object(slot_id, "mark", value, false, false, true)
        }
        "format.ruby" => require_scalar_or_object(slot_id, "rubyText", value, false, false, true),
        "font.family" => require_scalar_or_object(slot_id, "family", value, false, false, true),
        "font.size" => require_scalar_or_object(slot_id, "sizePt", value, false, true, true),
        "paragraph.alignLeft" => Ok(json!({ "align": "left" })),
        "paragraph.alignCenter" => Ok(json!({ "align": "center" })),
        "paragraph.alignRight" => Ok(json!({ "align": "right" })),
        "paragraph.alignJustify" => Ok(json!({ "align": "both" })),
        "paragraph.listBullet" => Ok(json!({ "kind": "bullet" })),
        "paragraph.listOrdered" => Ok(json!({ "kind": "ordered" })),
        "paragraph.multilevelList" => {
            object_or_default(slot_id, value, json!({ "preset": "decimalOutline" }))
        }
        "paragraph.chapterNumbering" => {
            object_or_default(slot_id, value, json!({ "preset": "headingChapter" }))
        }
        "paragraph.restartNumbering" => object_or_default(slot_id, value, json!({ "startAt": 1 })),
        "paragraph.continueNumbering" => object_or_default(slot_id, value, json!({})),
        "paragraph.decreaseIndent" => {
            object_or_default(slot_id, value, json!({ "deltaTwips": -720 }))
        }
        "paragraph.increaseIndent" => {
            object_or_default(slot_id, value, json!({ "deltaTwips": 720 }))
        }
        "paragraph.lineSpacing" => {
            require_scalar_or_object(slot_id, "multiple", value, false, true, false)
        }
        "paragraph.shading" => require_scalar_or_object(slot_id, "fill", value, false, false, true),
        "styles.gallery" => {
            let mut params =
                require_scalar_or_object(slot_id, "styleId", value, false, false, true)?;
            params["wholeParagraphs"] = Value::Bool(true);
            Ok(params)
        }
        "insert.table" => object_or_default(
            slot_id,
            value,
            json!({ "rows": 2, "cols": 2, "insertAfter": true }),
        ),
        "insert.header" => object_or_default(
            slot_id,
            value,
            json!({ "action": "enter", "kind": "header", "type": "default", "createIfMissing": true }),
        ),
        "insert.footer" => object_or_default(
            slot_id,
            value,
            json!({ "action": "enter", "kind": "footer", "type": "default", "createIfMissing": true }),
        ),
        "insert.pageNumber" => match value {
            None | Some(Value::Null) => Ok(json!({ "kind": "page" })),
            other => wrap_scalar_or_object(slot_id, "kind", other, false, false, true),
        },
        "headerFooter.totalPages" => match value {
            None | Some(Value::Null) => Ok(json!({ "kind": "numPages" })),
            other => wrap_scalar_or_object(slot_id, "kind", other, false, false, true),
        },
        "headerFooter.insertDate" => match value {
            None | Some(Value::Null) => Ok(json!({ "kind": "date" })),
            other => wrap_scalar_or_object(slot_id, "kind", other, false, false, true),
        },
        "headerFooter.goToHeader"
        | "headerFooter.goToFooter"
        | "headerFooter.prevSection"
        | "headerFooter.nextSection"
        | "headerFooter.differentFirstPage"
        | "headerFooter.differentOddEven"
        | "headerFooter.linkToPrevious"
        | "headerFooter.headerDistance"
        | "headerFooter.footerDistance"
        | "headerFooter.removeHeader"
        | "headerFooter.removeFooter"
        | "headerFooter.close" => header_footer_contextual_params(session, slot_id, value),
        "equation.fraction" => {
            object_or_default(slot_id, value, json!({ "latex": r"\frac{a}{b}" }))
        }
        "equation.sqrt" => object_or_default(slot_id, value, json!({ "latex": r"\sqrt{x}" })),
        "equation.integral" => {
            object_or_default(slot_id, value, json!({ "latex": r"\int_{a}^{b} f(x)\,dx" }))
        }
        "equation.sum" => {
            object_or_default(slot_id, value, json!({ "latex": r"\sum_{i=1}^{n} a_{i}" }))
        }
        "equation.matrix" => object_or_default(
            slot_id,
            value,
            json!({ "latex": r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}" }),
        ),
        "equation.brackets" => {
            object_or_default(slot_id, value, json!({ "latex": r"\left( x \right)" }))
        }
        "equation.superscript" => object_or_default(slot_id, value, json!({ "latex": r"x^{2}" })),
        "equation.subscript" => object_or_default(slot_id, value, json!({ "latex": r"x_{i}" })),
        "equation.remove" => equation_remove_params(session, value),
        "insert.contentControl" => match value {
            None | Some(Value::Null) => Ok(json!({ "kind": "plainText" })),
            other => wrap_scalar_or_object(slot_id, "kind", other, false, false, true),
        },
        "form.properties" | "form.prevField" | "form.nextField" | "form.validateAll"
        | "form.removeControl" => object_or_default(slot_id, value, json!({})),
        "form.designMode" => wrap_scalar_or_object(slot_id, "enabled", value, true, false, false),
        "design.themes" => require_scalar_or_object(slot_id, "theme", value, false, false, true),
        "design.colors" | "design.fonts" => {
            require_scalar_or_object(slot_id, "scheme", value, false, false, true)
        }
        "design.pageColor" => require_scalar_or_object(slot_id, "color", value, false, false, true),
        "edit.pasteSpecial" => match value {
            None | Some(Value::Null) => Ok(json!({ "mode": "mergeFormatting" })),
            other => require_scalar_or_object(slot_id, "mode", other, false, false, true),
        },
        "layout.margins" => margins_params(value),
        "layout.orientation" => {
            require_scalar_or_object(slot_id, "orientation", value, false, false, true)
        }
        "layout.pageSize" => require_scalar_or_object(slot_id, "preset", value, false, false, true),
        "layout.columns" => columns_params(value),
        "layout.lineNumbers" => line_numbers_params(value),
        "layout.paragraphComposer" => toggle_paragraph_composer_params(session, value),
        "table.insertRowAbove" => Ok(json!({ "after": false })),
        "table.insertRowBelow" => Ok(json!({ "after": true })),
        "table.insertColumnLeft" => Ok(json!({ "after": false })),
        "table.insertColumnRight" => Ok(json!({ "after": true })),
        "table.splitCell" => object_or_default(slot_id, value, json!({ "rows": 1, "cols": 2 })),
        "table.cellFill" => require_scalar_or_object(slot_id, "fillHex", value, false, false, true),
        "table.cellAlign" => require_scalar_or_object(slot_id, "align", value, false, false, true),
        "table.rowHeight" => {
            require_scalar_or_object(slot_id, "heightTwips", value, false, true, false)
        }
        "image.wrap" | "shape.wrap" => {
            require_scalar_or_object(slot_id, "mode", value, false, false, true)
        }
        "image.colorMode" => {
            require_scalar_or_object(slot_id, "colorMode", value, false, false, true)
        }
        "image.resetEffects" => match value {
            None | Some(Value::Null) => Ok(json!({ "reset": true })),
            Some(Value::Object(mut map)) => {
                map.entry("reset".to_owned()).or_insert(Value::Bool(true));
                Ok(Value::Object(map))
            }
            Some(_) => Err(CommandError::BadRequest(format!(
                "unsupported value type for slot `{slot_id}`"
            ))),
        },
        "image.rotateClockwise"
        | "image.flipHorizontal"
        | "image.flipVertical"
        | "shape.rotateClockwise"
        | "shape.flipHorizontal"
        | "shape.flipVertical" => image_transform_slot_params(session, slot_id, value),
        "insert.shape" => wrap_scalar_or_object(slot_id, "preset", value, false, false, true),
        "insert.smartArt" => wrap_scalar_or_object(slot_id, "layout", value, false, false, true),
        "insert.barcode" => wrap_scalar_or_object(slot_id, "symbology", value, false, false, true),
        "insert.oleObject" | "insert.media" => {
            wrap_scalar_or_object(slot_id, "path", value, false, false, true)
        }
        "insert.textBox" => wrap_scalar_or_object(slot_id, "text", value, false, false, true),
        "shape.fillColor" => shape_color_slot_params(slot_id, "fillHex", value),
        "shape.outlineColor" => shape_color_slot_params(slot_id, "strokeHex", value),
        "shape.outlineDash" => {
            require_scalar_or_object(slot_id, "strokeDash", value, false, false, true)
        }
        "shape.editText" => require_scalar_or_object(slot_id, "text", value, false, false, true),
        "shape.linkTextBox" => require_object_params(slot_id, value),
        "shape.unlinkTextBox" | "shape.delete" => object_or_default(slot_id, value, json!({})),
        "view.chrome_mode" => toggle_chrome_mode_params(session, value),
        "view.direction" => toggle_direction_params(session, value),
        "view.theme" => require_scalar_or_object(slot_id, "theme", value, false, false, true),
        "view.darkCanvas" => {
            wrap_scalar_or_object(slot_id, "darkCanvas", value, true, false, false)
        }
        "view.gridlines" => {
            wrap_scalar_or_object(slot_id, "showGridlines", value, true, false, false)
        }
        "view.snapToGrid" => {
            wrap_scalar_or_object(slot_id, "snapToGrid", value, true, false, false)
        }
        "view.baselineGrid" => {
            wrap_scalar_or_object(slot_id, "showBaselineGrid", value, true, false, false)
        }
        "view.boundaries" => {
            wrap_scalar_or_object(slot_id, "showBoundaries", value, true, false, false)
        }
        "view.gridConfig" => {
            require_scalar_or_object(slot_id, "gridSpacingPt", value, false, true, false)
        }
        "view.uiScale" => require_scalar_or_object(slot_id, "scale", value, false, true, false),
        "view.styleSpotlight" => {
            wrap_scalar_or_object(slot_id, "showStyleSpotlight", value, true, false, false)
        }
        "view.languageTags" => {
            wrap_scalar_or_object(slot_id, "showLanguageTags", value, true, false, false)
        }
        "view.ribbonCollapsed" => {
            wrap_scalar_or_object(slot_id, "collapsed", value, true, false, false)
        }
        "insert.symbol" => require_scalar_or_object(slot_id, "symbol", value, false, false, true),
        "edit.goTo" => match value {
            Some(Value::Object(map)) => Ok(Value::Object(map)),
            Some(Value::String(s)) => Ok(json!({ "kind": "page", "value": s })),
            Some(Value::Number(n)) => Ok(json!({ "kind": "page", "value": n })),
            None | Some(Value::Null) => Err(CommandError::BadRequest(
                "slot `edit.goTo` requires parameters object or page target".to_owned(),
            )),
            Some(_) => Err(CommandError::BadRequest(
                "unsupported value type for slot `edit.goTo`".to_owned(),
            )),
        },
        "view.printLayout" => Ok(json!({ "mode": "printLayout" })),
        "view.webLayout" => Ok(json!({ "mode": "webLayout" })),
        "view.draftView" => Ok(json!({ "mode": "draft" })),
        "view.outlineView" => Ok(json!({ "mode": "outline" })),
        "view.readMode" => Ok(json!({ "mode": "readMode" })),
        "view.editorMode" => require_scalar_or_object(slot_id, "mode", value, false, false, true),
        "view.printPreview" => Ok(json!({})),
        "view.singlePage" => Ok(json!({ "spread": "singlePage" })),
        "view.multiPage" => Ok(json!({ "spread": "multiPage" })),
        "view.bookView" => Ok(json!({ "spread": "bookView" })),
        "view.hideWhitespace" => wrap_scalar_or_object(slot_id, "hide", value, true, false, false),
        "view.fullScreen" => {
            wrap_scalar_or_object(slot_id, "fullScreen", value, true, false, false)
        }
        "view.splitView" | "view.splitSideBySide" => {
            wrap_scalar_or_object(slot_id, "split", value, true, false, false)
        }
        "view.zoom_in" | "view.zoom_out" => {
            wrap_scalar_or_object(slot_id, "step", value, false, true, false)
        }
        "view.zoom" => require_scalar_or_object(slot_id, "zoom", value, false, true, false),
        "view.zoom_fit_width" | "view.zoom_fit_page" | "view.zoom_optimal" => {
            object_or_default(slot_id, value, json!({}))
        }
        "view.setLocale" => require_scalar_or_object(slot_id, "locale", value, false, false, true),
        "review.track_changes" => {
            wrap_scalar_or_object(slot_id, "enabled", value, true, false, false)
        }
        "review.markup_mode" => {
            require_scalar_or_object(slot_id, "mode", value, false, false, true)
        }
        "review.reviewing_pane" | "comment.show_pane" | "version.history" => {
            wrap_scalar_or_object(slot_id, "open", value, true, false, false)
        }
        "review.accept" | "review.accept_next" | "review.reject" | "review.reject_next" => {
            wrap_scalar_or_object(slot_id, "groupId", value, false, true, false)
        }
        "comment.new" => require_scalar_or_object(slot_id, "text", value, false, false, true),
        "comment.delete" => match value {
            None | Some(Value::Null) => match session.active_comment_id() {
                Some(cid) => Ok(json!({ "commentId": cid })),
                None => Err(CommandError::BadRequest(
                    "slot `comment.delete` requires `commentId` or an active comment".to_owned(),
                )),
            },
            other => require_scalar_or_object(slot_id, "commentId", other, false, false, true),
        },
        "version.save_named" => {
            require_scalar_or_object(slot_id, "label", value, false, false, true)
        }
        // Intentionally parameterless (or optional-param read-only) slots
        "file.new"
        | "file.newFromTemplate"
        | "file.save"
        | "file.updateAttachedTemplate"
        | "file.properties"
        | "edit.undo"
        | "edit.redo"
        | "edit.cut"
        | "edit.copy"
        | "edit.paste"
        | "edit.selectAll"
        | "edit.formatPainter"
        | "text.clearFormatting"
        | "styles.manage"
        | "insert.pageBreak"
        | "insert.sectionBreakNextPage"
        | "insert.sectionBreakContinuous"
        | "insert.sectionBreakEvenPage"
        | "insert.sectionBreakOddPage"
        | "insert.footnote"
        | "insert.endnote"
        | "insert.toc"
        | "insert.index"
        | "fields.updateAll"
        | "bibliography.manageSources"
        | "bibliography.insertBibliography"
        | "zotero.insertBibliography"
        | "zotero.refresh"
        | "master.manage"
        | "master.showDocument"
        | "master.expandCollapse"
        | "master.createSubDocument"
        | "master.splitSubDocument"
        | "table.deleteRow"
        | "table.deleteColumn"
        | "table.mergeCells"
        | "image.delete"
        | "tools.spelling"
        | "tools.compliance"
        | "tools.thesaurus"
        | "tools.dictionaries"
        | "layout.hyphenation"
        | "tools.wordCount"
        | "tools.mailMerge"
        | "review.accept_all"
        | "review.reject_all"
        | "review.prev_change"
        | "review.next_change"
        | "review.inspectPrivacy"
        | "review.redactSelection"
        | "review.redactArea"
        | "review.redactPreview"
        | "comment.prev"
        | "comment.next"
        | "outline.promote"
        | "outline.demote"
        | "outline.demoteToBody"
        | "outline.moveUp"
        | "outline.moveDown" => object_or_default(slot_id, value, json!({})),
        "review.redact" => match value {
            None | Some(Value::Null) => Ok(json!({})),
            Some(Value::Bool(open)) => Ok(json!({ "open": open })),
            Some(obj @ Value::Object(_)) => Ok(obj),
            Some(_) => Err(CommandError::BadRequest(format!(
                "slot `{slot_id}` expects an optional boolean or object parameter"
            ))),
        },
        "review.redactExportPdf" => require_object_params(slot_id, value),
        "style.updateFromSelection" => {
            wrap_scalar_or_object(slot_id, "styleId", value, false, false, true)
        }
        "table.editTableStyle"
        | "table.formula"
        | "table.sort"
        | "table.convertTextToTable"
        | "table.convertTableToText" => require_object_params(slot_id, value),
        "insert.markIndexEntry" => {
            require_scalar_or_object(slot_id, "mainEntry", value, false, false, true)
        }
        "insert.markTcEntry" => {
            require_scalar_or_object(slot_id, "text", value, false, false, true)
        }
        "index.applyConcordance" => {
            require_scalar_or_object(slot_id, "path", value, false, false, true)
        }
        "bibliography.style" => {
            require_scalar_or_object(slot_id, "style", value, false, false, true)
        }
        "master.insertSubDocument" => {
            require_scalar_or_object(slot_id, "targetPath", value, false, false, true)
        }
        "master.unlinkSubDocument" => {
            require_scalar_or_object(slot_id, "relId", value, false, false, true)
        }
        "master.mergeSubDocuments" => require_object_params(slot_id, value),
        "master.applyTemplateToAll" => {
            wrap_scalar_or_object(slot_id, "templatePath", value, false, false, true)
        }
        "master.toggleLock" => match value {
            None | Some(Value::Null) => {
                if let Some((rel_id, locked)) = active_selection_subdoc_info(session) {
                    Ok(json!({ "relId": rel_id, "locked": !locked }))
                } else {
                    Err(CommandError::Rejected(
                        rocx_store::StoreRejection::InvalidOperation(
                            "selection must be inside an expanded subdocument to toggle lock"
                                .to_owned(),
                        ),
                    ))
                }
            }
            Some(Value::Object(map)) => Ok(Value::Object(map)),
            Some(_) => Err(CommandError::BadRequest(format!(
                "unsupported value type for slot `{slot_id}`"
            ))),
        },
        _ => require_object_params(slot_id, value),
    }
}
