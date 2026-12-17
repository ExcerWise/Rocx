use super::{
    AbstractNumDef, BTreeMap, LegacyNumberingSpec, LevelOverride, ListMarkerAlign,
    MAX_DRAWING_EXTENT_PT, MAX_LEVEL_INDENT_PT, MAX_LIST_VALUE, MAX_LVL_OVERRIDES,
    MAX_LVL_TEXT_LENGTH, MAX_MARKER_TEXT_LENGTH, MAX_NUMBERING_DEFINITIONS, MAX_STYLE_ID_LEN,
    MultiLevelType, NumDef, NumPicBulletDef, NumberFormat, NumberingLevel, NumberingLevelIndent,
    NumberingSuffix, OoxmlElement, OoxmlPackage, OoxmlProperty, ParsedNumberingRoot, PartId,
    REL_TYPE_NUMBERING, ResolvedRunStyle, ResolvedTabStop, TabStopAlignment, TabStopLeader,
    TargetMode, Twips, any_rel_attr, attr_opt_i64, attr_str, clamp_pt, clamp_signed_pt,
    detect_symbol_encoding, emu_i64_to_pt, extract_simple_wml_props, find_descendant_named,
    find_svg_blip_rel_id, find_wml_child, on_off_str, parse_css_length_pt, parse_css_props,
    parse_tabs_element, parse_twips_measure, remap_symbol_char,
};

pub(super) fn find_numbering_part(pkg: &OoxmlPackage) -> Option<&rocx_store::OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_NUMBERING
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    let fallback = PartId::new("word/numbering.xml").ok()?;
    pkg.part(&fallback)
}

pub(super) fn parse_numbering_root(root: &OoxmlElement) -> ParsedNumberingRoot {
    let mut parsed = ParsedNumberingRoot::default();
    if !root.is_wml("numbering") {
        return parsed;
    }

    for node in &root.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if elem.is_wml("numPicBullet") && parsed.pic_bullets.len() < MAX_NUMBERING_DEFINITIONS {
            if let Some(pb) = parse_num_pic_bullet(elem) {
                parsed.pic_bullets.insert(pb.id.clone(), pb);
            }
        } else if elem.is_wml("abstractNum")
            && parsed.abstract_nums.len() < MAX_NUMBERING_DEFINITIONS
        {
            if let Some(def) = parse_abstract_num(elem) {
                parsed
                    .abstract_nums
                    .insert(def.abstract_num_id.clone(), def);
            }
        } else if elem.is_wml("num")
            && parsed.nums.len() < MAX_NUMBERING_DEFINITIONS
            && let Some(def) = parse_num_def(elem)
        {
            parsed.nums.insert(def.num_id.clone(), def);
        }
    }

    parsed
}

pub(super) fn parse_num_pic_bullet(elem: &OoxmlElement) -> Option<NumPicBulletDef> {
    let id = elem
        .wml_attr("numPicBulletId")
        .or_else(|| attr_str(elem, "numPicBulletId"))?
        .trim()
        .to_owned();
    if id.is_empty() || id.len() > MAX_STYLE_ID_LEN {
        return None;
    }

    if let Some(pict) = find_wml_child(elem, "pict")
        && let Some(imagedata) = find_descendant_named(pict, "imagedata")
        && let Some(rel_id) = any_rel_attr(imagedata)
        && !rel_id.is_empty()
        && rel_id.len() <= MAX_STYLE_ID_LEN
    {
        let (width_pt, height_pt) = find_descendant_named(pict, "shape")
            .or_else(|| find_descendant_named(pict, "rect"))
            .or_else(|| find_descendant_named(pict, "oval"))
            .and_then(|s| attr_str(s, "style"))
            .map(parse_vml_pic_bullet_size)
            .unwrap_or((None, None));
        return Some(NumPicBulletDef {
            id,
            rel_id: rel_id.to_owned(),
            width_pt,
            height_pt,
        });
    }

    if let Some(drawing) = find_wml_child(elem, "drawing")
        && let Some(blip) = find_descendant_named(drawing, "blip")
        && let Some(rel_id) = find_svg_blip_rel_id(blip)
            .or_else(|| attr_str(blip, "embed").map(str::to_owned))
            .filter(|s| !s.is_empty() && s.len() <= MAX_STYLE_ID_LEN)
    {
        let extent = find_descendant_named(drawing, "extent");
        let width_pt = attr_opt_i64(extent, "cx")
            .filter(|&v| v > 0)
            .map(|v| emu_i64_to_pt(v).clamp(1.0, MAX_DRAWING_EXTENT_PT));
        let height_pt = attr_opt_i64(extent, "cy")
            .filter(|&v| v > 0)
            .map(|v| emu_i64_to_pt(v).clamp(1.0, MAX_DRAWING_EXTENT_PT));
        return Some(NumPicBulletDef {
            id,
            rel_id,
            width_pt,
            height_pt,
        });
    }

    None
}

pub(super) fn parse_vml_pic_bullet_size(style: &str) -> (Option<f64>, Option<f64>) {
    let props = parse_css_props(style);
    let w = props
        .get("width")
        .and_then(|v| parse_css_length_pt(v))
        .filter(|&v| v > 0.0)
        .map(|v| v.clamp(1.0, MAX_DRAWING_EXTENT_PT));
    let h = props
        .get("height")
        .and_then(|v| parse_css_length_pt(v))
        .filter(|&v| v > 0.0)
        .map(|v| v.clamp(1.0, MAX_DRAWING_EXTENT_PT));
    (w, h)
}

pub(super) fn parse_abstract_num(elem: &OoxmlElement) -> Option<AbstractNumDef> {
    let id = elem.wml_attr("abstractNumId")?.to_owned();
    if id.is_empty() || id.len() > MAX_STYLE_ID_LEN {
        return None;
    }
    let multi_level_type = find_wml_child(elem, "multiLevelType")
        .and_then(|e| e.wml_attr("val"))
        .map_or(MultiLevelType::Multilevel, MultiLevelType::from_wml);
    let num_style_link = find_wml_child(elem, "numStyleLink")
        .and_then(|e| e.wml_attr("val"))
        .filter(|s| !s.is_empty() && s.len() <= MAX_STYLE_ID_LEN)
        .map(str::to_owned);
    let style_link = find_wml_child(elem, "styleLink")
        .and_then(|e| e.wml_attr("val"))
        .filter(|s| !s.is_empty() && s.len() <= MAX_STYLE_ID_LEN)
        .map(str::to_owned);

    let mut levels = BTreeMap::new();
    for node in &elem.children {
        let Some(child) = node.as_element() else {
            continue;
        };
        if child.is_wml("lvl")
            && let Some((lvl, _)) = parse_lvl_element(child)
        {
            levels.insert(lvl.ilvl, lvl);
        }
    }

    Some(AbstractNumDef {
        abstract_num_id: id,
        multi_level_type,
        levels,
        num_style_link,
        style_link,
    })
}

pub(super) fn parse_num_def(elem: &OoxmlElement) -> Option<NumDef> {
    let num_id = elem.wml_attr("numId")?.to_owned();
    if num_id.is_empty() || num_id.len() > MAX_STYLE_ID_LEN {
        return None;
    }
    let abstract_num_id = find_wml_child(elem, "abstractNumId")
        .and_then(|e| e.wml_attr("val"))?
        .to_owned();
    if abstract_num_id.is_empty() || abstract_num_id.len() > MAX_STYLE_ID_LEN {
        return None;
    }

    let mut overrides = BTreeMap::new();
    for node in &elem.children {
        let Some(ov_elem) = node.as_element() else {
            continue;
        };
        if !ov_elem.is_wml("lvlOverride") || overrides.len() >= MAX_LVL_OVERRIDES {
            continue;
        }
        let Some(ilvl) = ov_elem
            .wml_attr("ilvl")
            .and_then(|v| v.parse::<u8>().ok())
            .filter(|&v| v <= 8)
        else {
            continue;
        };
        let start_override = find_wml_child(ov_elem, "startOverride")
            .and_then(|e| e.wml_attr("val"))
            .and_then(|v| v.parse::<u32>().ok())
            .map(|v| v.min(MAX_LIST_VALUE));
        let (mut level, level_has_explicit_start) =
            match find_wml_child(ov_elem, "lvl").and_then(parse_lvl_element) {
                Some((lvl, explicit)) => (Some(lvl), explicit),
                None => (None, false),
            };
        if !level_has_explicit_start
            && let Some(so) = start_override
            && let Some(ref mut lvl) = level
        {
            lvl.start = so;
        }
        overrides.insert(
            ilvl,
            LevelOverride {
                start_override,
                level,
                level_has_explicit_start,
            },
        );
    }

    Some(NumDef {
        num_id,
        abstract_num_id,
        overrides,
    })
}

pub(super) fn parse_lvl_element(elem: &OoxmlElement) -> Option<(NumberingLevel, bool)> {
    let ilvl = elem
        .wml_attr("ilvl")
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|&v| v <= 8)?;

    let explicit_start = find_wml_child(elem, "start")
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.parse::<u32>().ok())
        .map(|v| v.min(MAX_LIST_VALUE));
    let has_explicit_start = explicit_start.is_some();
    let start = explicit_start.unwrap_or(1);

    let num_fmt_elem = find_wml_child(elem, "numFmt");
    let num_fmt = num_fmt_elem
        .and_then(|e| e.wml_attr("val"))
        .map_or(NumberFormat::Decimal, NumberFormat::from_wml);
    let num_fmt_custom = num_fmt_elem
        .and_then(|e| e.wml_attr("format"))
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(MAX_LVL_TEXT_LENGTH).collect());

    let lvl_text_elem = find_wml_child(elem, "lvlText");
    let lvl_text_null = lvl_text_elem
        .and_then(|e| e.wml_attr("null"))
        .is_some_and(on_off_str);
    let lvl_text = if lvl_text_null {
        String::new()
    } else {
        lvl_text_elem
            .and_then(|e| e.wml_attr("val"))
            .map(|s| s.chars().take(MAX_LVL_TEXT_LENGTH).collect())
            .unwrap_or_default()
    };

    let lvl_jc = find_wml_child(elem, "lvlJc")
        .and_then(|e| e.wml_attr("val"))
        .map_or(ListMarkerAlign::Left, ListMarkerAlign::from_wml);

    let suff = find_wml_child(elem, "suff")
        .and_then(|e| e.wml_attr("val"))
        .map_or(NumberingSuffix::Tab, NumberingSuffix::from_wml);

    let lvl_restart = find_wml_child(elem, "lvlRestart")
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.parse::<u32>().ok());

    let is_lgl =
        find_wml_child(elem, "isLgl").is_some_and(|e| e.wml_attr("val").is_none_or(on_off_str));

    let p_style = find_wml_child(elem, "pStyle")
        .and_then(|e| e.wml_attr("val"))
        .filter(|s| !s.is_empty() && s.len() <= MAX_STYLE_ID_LEN)
        .map(str::to_owned);

    let pic_bullet_id = find_wml_child(elem, "lvlPicBulletId")
        .and_then(|e| e.wml_attr("val"))
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= MAX_STYLE_ID_LEN)
        .map(str::to_owned);

    let legacy = find_wml_child(elem, "legacy").map(parse_legacy_element);

    let p_pr = find_wml_child(elem, "pPr");
    let mut indent = parse_level_indent(p_pr);
    let mut tabs: Vec<ResolvedTabStop> = p_pr
        .and_then(|p| find_wml_child(p, "tabs"))
        .map(|t| {
            parse_tabs_element(t)
                .into_iter()
                .filter(|tab| tab.alignment != TabStopAlignment::Clear)
                .map(|tab| ResolvedTabStop {
                    position_pt: Twips(tab.position_twips).to_points().value(),
                    alignment: tab.alignment,
                    leader: tab.leader,
                })
                .collect()
        })
        .unwrap_or_default();

    if let Some(leg) = legacy
        && leg.legacy
    {
        apply_legacy_fallbacks(leg, suff, &mut indent, &mut tabs);
    }

    let r_pr = find_wml_child(elem, "rPr")
        .map(|r| extract_simple_wml_props(r, &["rPrChange"]))
        .unwrap_or_default();
    let vanish = r_pr_is_vanish(&r_pr);

    Some((
        NumberingLevel {
            ilvl,
            start,
            num_fmt,
            num_fmt_custom,
            lvl_text,
            lvl_jc,
            suff,
            lvl_restart,
            is_lgl,
            p_style,
            pic_bullet_id,
            legacy,
            indent,
            tabs,
            r_pr,
            vanish,
        },
        has_explicit_start,
    ))
}

pub(super) fn parse_legacy_element(elem: &OoxmlElement) -> LegacyNumberingSpec {
    let legacy = elem.wml_attr("legacy").is_some_and(on_off_str);
    let legacy_space_pt = elem
        .wml_attr("legacySpace")
        .and_then(parse_twips_measure)
        .filter(|&v| v >= 0)
        .map_or(0.0, |tw| {
            clamp_pt(Twips(tw).to_points().value()).min(MAX_LEVEL_INDENT_PT)
        });
    let legacy_indent_pt = elem
        .wml_attr("legacyIndent")
        .and_then(parse_twips_measure)
        .map_or(0.0, |tw| {
            clamp_signed_pt(Twips(tw).to_points().value())
                .clamp(-MAX_LEVEL_INDENT_PT, MAX_LEVEL_INDENT_PT)
        });
    LegacyNumberingSpec {
        legacy,
        legacy_space_pt,
        legacy_indent_pt,
    }
}

pub(super) fn apply_legacy_fallbacks(
    leg: LegacyNumberingSpec,
    suff: NumberingSuffix,
    indent: &mut NumberingLevelIndent,
    tabs: &mut Vec<ResolvedTabStop>,
) {
    if !indent.stated_left && !indent.stated_first_line_offset {
        indent.left_pt = (leg.legacy_indent_pt + leg.legacy_space_pt)
            .clamp(-MAX_LEVEL_INDENT_PT, MAX_LEVEL_INDENT_PT);
        indent.stated_left = true;
        if leg.legacy_space_pt > 0.0 {
            indent.hanging_pt = leg.legacy_space_pt.min(MAX_LEVEL_INDENT_PT);
            indent.stated_first_line_offset = true;
        }
    }
    if tabs.is_empty() && suff == NumberingSuffix::Tab && leg.legacy_space_pt > 0.0 {
        let pos = if indent.stated_left {
            indent.left_pt
        } else {
            (leg.legacy_indent_pt + leg.legacy_space_pt).clamp(0.0, MAX_LEVEL_INDENT_PT)
        };
        if pos > 0.0 {
            tabs.push(ResolvedTabStop {
                position_pt: pos,
                alignment: TabStopAlignment::Left,
                leader: TabStopLeader::None,
            });
        }
    }
}

pub(super) fn parse_level_indent(p_pr: Option<&OoxmlElement>) -> NumberingLevelIndent {
    let Some(ind) = p_pr.and_then(|p| find_wml_child(p, "ind")) else {
        return NumberingLevelIndent::default();
    };
    let left_raw = ind
        .wml_attr("left")
        .or_else(|| ind.wml_attr("start"))
        .and_then(parse_twips_measure);
    let right_raw = ind
        .wml_attr("right")
        .or_else(|| ind.wml_attr("end"))
        .and_then(parse_twips_measure);
    let hanging_raw = ind
        .wml_attr("hanging")
        .and_then(parse_twips_measure)
        .filter(|&v| v >= 0);
    let first_line_raw = ind.wml_attr("firstLine").and_then(parse_twips_measure);

    NumberingLevelIndent {
        left_pt: left_raw.map_or(0.0, |tw| {
            clamp_signed_pt(Twips(tw).to_points().value())
                .clamp(-MAX_LEVEL_INDENT_PT, MAX_LEVEL_INDENT_PT)
        }),
        right_pt: right_raw.map_or(0.0, |tw| {
            clamp_signed_pt(Twips(tw).to_points().value())
                .clamp(-MAX_LEVEL_INDENT_PT, MAX_LEVEL_INDENT_PT)
        }),
        hanging_pt: hanging_raw.map_or(0.0, |tw| {
            clamp_pt(Twips(tw).to_points().value()).min(MAX_LEVEL_INDENT_PT)
        }),
        first_line_pt: first_line_raw.map_or(0.0, |tw| {
            clamp_signed_pt(Twips(tw).to_points().value())
                .clamp(-MAX_LEVEL_INDENT_PT, MAX_LEVEL_INDENT_PT)
        }),
        stated_left: left_raw.is_some(),
        stated_right: right_raw.is_some(),
        stated_first_line_offset: hanging_raw.is_some() || first_line_raw.is_some(),
    }
}

pub(super) fn r_pr_is_vanish(r_pr: &[OoxmlProperty]) -> bool {
    let mut vanish = false;
    for prop in r_pr {
        if prop.local_name == "vanish" {
            vanish = prop.attributes.get("val").is_none_or(|v| on_off_str(v));
        }
    }
    vanish
}

pub(super) fn lvl_restart_trigger_ilvl(target_ilvl: u8, lvl_restart: Option<u32>) -> Option<u8> {
    match lvl_restart {
        Some(0) => None,
        None => target_ilvl.checked_sub(1),
        Some(trigger_one_based) => {
            let trigger = trigger_one_based.saturating_sub(1);
            if trigger >= u32::from(target_ilvl) {
                None
            } else {
                Some(trigger as u8)
            }
        }
    }
}

pub(super) fn format_marker_text(
    level: &NumberingLevel,
    counters: &[u32; 9],
    formats: &[NumberFormat; 9],
    custom_formats: &[Option<String>; 9],
    marker_run_style: &ResolvedRunStyle,
) -> String {
    if level.vanish {
        return String::new();
    }
    if level.num_fmt == NumberFormat::Bullet && !contains_level_placeholder(&level.lvl_text) {
        let mapped = remap_bullet_text(&level.lvl_text, marker_run_style.font_family.as_deref());
        return mapped.chars().take(MAX_MARKER_TEXT_LENGTH).collect();
    }
    let effective_formats = if level.is_lgl {
        let mut out = *formats;
        for fmt in &mut out {
            if *fmt != NumberFormat::Bullet && *fmt != NumberFormat::None {
                *fmt = NumberFormat::Decimal;
            }
        }
        out
    } else {
        *formats
    };
    let empty_customs: [Option<String>; 9] = Default::default();
    let effective_customs = if level.is_lgl {
        &empty_customs
    } else {
        custom_formats
    };
    expand_lvl_text(
        &level.lvl_text,
        counters,
        &effective_formats,
        effective_customs,
    )
}

pub(super) fn contains_level_placeholder(lvl_text: &str) -> bool {
    let bytes = lvl_text.as_bytes();
    bytes
        .windows(2)
        .any(|w| w[0] == b'%' && (b'1'..=b'9').contains(&w[1]))
}

pub(super) fn remap_bullet_text(lvl_text: &str, font_family: Option<&str>) -> String {
    let Some(family) = font_family else {
        return lvl_text.to_owned();
    };
    let Some(encoding) = detect_symbol_encoding(family) else {
        return lvl_text.to_owned();
    };
    lvl_text
        .chars()
        .map(|ch| remap_symbol_char(encoding, ch))
        .collect()
}

pub(super) fn expand_lvl_text(
    lvl_text: &str,
    counters: &[u32; 9],
    formats: &[NumberFormat; 9],
    custom_formats: &[Option<String>; 9],
) -> String {
    let mut out = String::new();
    let mut chars = lvl_text.chars().peekable();
    while let Some(ch) = chars.next() {
        if out.chars().count() >= MAX_MARKER_TEXT_LENGTH {
            break;
        }
        if ch == '%'
            && let Some(&next) = chars.peek()
            && ('1'..='9').contains(&next)
        {
            chars.next();
            let lvl = (next as usize) - ('1' as usize);
            let fmt = formats[lvl];
            let piece = if fmt == NumberFormat::Bullet {
                String::new()
            } else {
                fmt.format_value_with_custom(counters[lvl], custom_formats[lvl].as_deref())
            };
            for g in piece.chars() {
                if out.chars().count() >= MAX_MARKER_TEXT_LENGTH {
                    break;
                }
                out.push(g);
            }
            continue;
        }
        out.push(ch);
    }
    out
}

pub(super) fn compute_explicit_numbering_tab_stop(level: &NumberingLevel) -> Option<f64> {
    if level.suff != NumberingSuffix::Tab {
        return None;
    }
    let explicit_stops = level
        .tabs
        .iter()
        .filter(|t| !matches!(t.alignment, TabStopAlignment::Clear | TabStopAlignment::Bar))
        .map(|t| t.position_pt);

    if level.indent.hanging_pt > 0.0 {
        let slot_start = level.indent.left_pt - level.indent.hanging_pt;
        explicit_stops
            .filter(|&pos| pos > slot_start)
            .min_by(f64::total_cmp)
    } else {
        explicit_stops.min_by(f64::total_cmp)
    }
}

pub(super) fn compute_numbering_tab_stop(
    level: &NumberingLevel,
    uses_indent_tab_stop: bool,
) -> Option<f64> {
    if level.suff != NumberingSuffix::Tab {
        return None;
    }
    let explicit_stops = level
        .tabs
        .iter()
        .filter(|t| !matches!(t.alignment, TabStopAlignment::Clear | TabStopAlignment::Bar))
        .map(|t| t.position_pt);

    if level.indent.hanging_pt > 0.0 {
        let slot_start = level.indent.left_pt - level.indent.hanging_pt;
        let nearest_past_slot = explicit_stops
            .filter(|&pos| pos > slot_start)
            .min_by(f64::total_cmp);
        if uses_indent_tab_stop {
            return Some(match nearest_past_slot {
                Some(pos) if pos < level.indent.left_pt => pos,
                _ => level.indent.left_pt,
            });
        }
        return nearest_past_slot;
    }

    explicit_stops.min_by(f64::total_cmp)
}
