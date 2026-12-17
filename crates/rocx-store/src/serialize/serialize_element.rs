use super::*;

pub(super) fn parse_tz_suffix(raw: &str) -> Option<String> {
    if !raw.is_ascii() {
        return None;
    }
    if raw.is_empty() || raw.eq_ignore_ascii_case("Z") {
        return Some("Z".to_owned());
    }
    let sign = raw.as_bytes().first().copied()?;
    if !matches!(sign, b'+' | b'-') {
        return None;
    }
    let rest = &raw[1..];
    let (hh_str, mm_str) = match rest.len() {
        2 => (rest, "00"),
        4 => (&rest[..2], &rest[2..]),
        5 if rest.as_bytes().get(2) == Some(&b':') => (&rest[..2], &rest[3..]),
        _ => return None,
    };
    let hh = parse_ascii_digits(hh_str)?;
    let mm = parse_ascii_digits(mm_str)?;
    if hh > 23 || mm > 59 {
        return None;
    }
    Some(format!("{}{hh:02}:{mm:02}", sign as char))
}

pub(super) fn split_fraction_and_tz(rest: &str) -> Option<(&str, &str)> {
    let tz_start = rest.find(['Z', 'z', '+', '-']);
    let (frac_part, tz_part) = match tz_start {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if frac_part.is_empty() {
        return Some(("", tz_part));
    }
    let digits = frac_part.strip_prefix('.')?;
    if digits.is_empty() || digits.len() > 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((frac_part, tz_part))
}

pub(super) fn parse_time_part(time: &str) -> Option<(u32, u32, u32, &str, &str)> {
    if !time.is_ascii() || time.len() < 5 || time.as_bytes().get(2) != Some(&b':') {
        return None;
    }
    let hour = parse_ascii_digits(&time[..2])?;
    let minute = parse_ascii_digits(&time[3..5])?;
    if hour > 23 || minute > 59 {
        return None;
    }
    let after_min = &time[5..];
    if let Some(after_colon) = after_min.strip_prefix(':') {
        if after_colon.len() < 2 {
            return None;
        }
        let second = parse_ascii_digits(&after_colon[..2])?;
        if second > 59 {
            return None;
        }
        let (frac, tz) = split_fraction_and_tz(&after_colon[2..])?;
        return Some((hour, minute, second, frac, tz));
    }
    if after_min.starts_with('.') {
        return None;
    }
    Some((hour, minute, 0, "", after_min))
}

/// Normalizes common OOXML date/time strings into strict ISO 8601 `YYYY-MM-DDTHH:MM:SS(.fff)?(Z|[+-]HH:MM)`.
#[must_use]
pub fn normalize_iso8601_datetime(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !trimmed.is_ascii()
        || trimmed.len() < 10
        || trimmed.as_bytes().get(4) != Some(&b'-')
        || trimmed.as_bytes().get(7) != Some(&b'-')
    {
        return None;
    }
    let year = parse_ascii_digits(&trimmed[..4])?;
    let month = parse_ascii_digits(&trimmed[5..7])?;
    let day = parse_ascii_digits(&trimmed[8..10])?;
    let max_day = days_in_month(year, month)?;
    if day == 0 || day > max_day {
        return None;
    }
    if trimmed.len() == 10 {
        return Some(format!("{year:04}-{month:02}-{day:02}T00:00:00Z"));
    }
    let sep = trimmed.as_bytes()[10];
    if !matches!(sep, b'T' | b't' | b' ') {
        return None;
    }
    let (hour, minute, second, frac, tz_raw) = parse_time_part(&trimmed[11..])?;
    let tz = parse_tz_suffix(tz_raw)?;
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{frac}{tz}"
    ))
}

pub(super) fn has_wml_attr(attrs: &[OoxmlAttribute], local: &str) -> bool {
    attrs
        .iter()
        .any(|a| a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == local)
}

pub(super) fn make_wml_attr(local: &str, value: &str) -> OoxmlAttribute {
    OoxmlAttribute {
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(local),
        prefix: Some(Arc::from("w")),
        value: Box::from(value),
    }
}

pub(super) fn normalize_document_conformance_attr(
    attrs: &mut Vec<OoxmlAttribute>,
    conformance: OoxmlConformance,
) {
    match conformance {
        OoxmlConformance::Strict => {
            attrs.retain(|a| {
                !((a.namespace == XmlNamespace::Wml || a.namespace == XmlNamespace::None)
                    && a.local_name.as_ref() == "conformance")
            });
            attrs.push(make_wml_attr("conformance", "strict"));
        }
        OoxmlConformance::Transitional => {
            attrs.retain(|a| {
                !((a.namespace == XmlNamespace::Wml || a.namespace == XmlNamespace::None)
                    && a.local_name.as_ref() == "conformance"
                    && a.value.eq_ignore_ascii_case("strict"))
            });
        }
    }
}

pub(super) fn normalize_tbl_look_attrs(
    attrs: &mut Vec<OoxmlAttribute>,
    ctx: &mut SerializeCtx<'_>,
) {
    let Some(val_pos) = attrs
        .iter()
        .position(|a| a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "val")
    else {
        return;
    };
    let raw_val = attrs.remove(val_pos).value;
    if let Ok(mask) = u16::from_str_radix(raw_val.trim(), 16) {
        for &(bit, name) in TBL_LOOK_BITS {
            if !has_wml_attr(attrs, name) {
                let flag = if (mask & bit) != 0 { "1" } else { "0" };
                attrs.push(make_wml_attr(name, flag));
            }
        }
    }
    ctx.push_loss_warning(
        "dropped Transitional-only attribute w:tblLook/@w:val during Strict OOXML export"
            .to_owned(),
    );
}

pub(super) fn normalize_cnf_style_attrs(
    attrs: &mut Vec<OoxmlAttribute>,
    ctx: &mut SerializeCtx<'_>,
) {
    let Some(val_pos) = attrs
        .iter()
        .position(|a| a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "val")
    else {
        return;
    };
    let raw_val = attrs.remove(val_pos).value;
    let trimmed = raw_val.trim();
    if trimmed.len() == 12 && trimmed.bytes().all(|b| b == b'0' || b == b'1') {
        for (bit_ch, name) in trimmed.bytes().zip(CNF_STYLE_BITS.iter()) {
            if !has_wml_attr(attrs, name) {
                let flag = if bit_ch == b'1' { "1" } else { "0" };
                attrs.push(make_wml_attr(name, flag));
            }
        }
    }
    ctx.push_loss_warning(
        "dropped Transitional-only attribute w:cnfStyle/@w:val during Strict OOXML export"
            .to_owned(),
    );
}

pub(super) fn drop_legacy_protection_attrs(
    elem_local: &str,
    attrs: &mut Vec<OoxmlAttribute>,
    ctx: &mut SerializeCtx<'_>,
) {
    let mut dropped = Vec::new();
    attrs.retain(|a| {
        if a.namespace == XmlNamespace::Wml
            && LEGACY_PROTECTION_ATTRS.contains(&a.local_name.as_ref())
        {
            dropped.push(a.local_name.as_ref().to_owned());
            false
        } else {
            true
        }
    });
    for name in dropped {
        ctx.push_loss_warning(format!(
            "dropped Transitional-only attribute w:{elem_local}/@w:{name} during Strict OOXML export"
        ));
    }
}

pub(super) fn normalize_strict_date_attrs(
    elem: &OoxmlElement,
    attrs: &mut [OoxmlAttribute],
    ctx: &mut SerializeCtx<'_>,
) {
    for attr in attrs {
        let is_date_attr = (attr.namespace == XmlNamespace::Wml
            && matches!(attr.local_name.as_ref(), "date" | "fullDate"))
            || (elem.is_wml("date")
                && attr.namespace == XmlNamespace::None
                && attr.local_name.as_ref() == "fullDate");
        if !is_date_attr {
            continue;
        }
        match normalize_iso8601_datetime(&attr.value) {
            Some(normalized) => {
                if normalized != attr.value.as_ref() {
                    attr.value = normalized.into_boxed_str();
                }
            }
            None => {
                ctx.push_loss_warning(format!(
                    "attribute {} on w:{} is not a valid ISO 8601 date-time for Strict OOXML",
                    attr.local_name, elem.local_name
                ));
            }
        }
    }
}

pub(super) fn conformance_normalized_attributes<'a>(
    elem: &'a OoxmlElement,
    is_root: bool,
    ctx: &mut SerializeCtx<'_>,
) -> Cow<'a, [OoxmlAttribute]> {
    let base = normalized_element_attributes(elem);
    if ctx.conformance == OoxmlConformance::Transitional {
        let needs_strip = is_root
            && elem.is_wml("document")
            && base.iter().any(|a| {
                (a.namespace == XmlNamespace::Wml || a.namespace == XmlNamespace::None)
                    && a.local_name.as_ref() == "conformance"
                    && a.value.eq_ignore_ascii_case("strict")
            });
        if !needs_strip {
            return base;
        }
        let mut owned = base.into_owned();
        normalize_document_conformance_attr(&mut owned, OoxmlConformance::Transitional);
        return Cow::Owned(owned);
    }

    let needs_doc_attr = is_root && elem.is_wml("document");
    let is_tbl_look = elem.is_wml("tblLook") && has_wml_attr(base.as_ref(), "val");
    let is_cnf_style = elem.is_wml("cnfStyle") && has_wml_attr(base.as_ref(), "val");
    let is_protection = elem.is_wml("documentProtection") || elem.is_wml("writeProtection");
    let has_date_attr = base.iter().any(|a| {
        (a.namespace == XmlNamespace::Wml && matches!(a.local_name.as_ref(), "date" | "fullDate"))
            || (elem.is_wml("date")
                && a.namespace == XmlNamespace::None
                && a.local_name.as_ref() == "fullDate")
    });
    if !needs_doc_attr && !is_tbl_look && !is_cnf_style && !is_protection && !has_date_attr {
        return base;
    }

    let mut owned = base.into_owned();
    if needs_doc_attr {
        normalize_document_conformance_attr(&mut owned, OoxmlConformance::Strict);
    }
    if is_tbl_look {
        normalize_tbl_look_attrs(&mut owned, ctx);
    }
    if is_cnf_style {
        normalize_cnf_style_attrs(&mut owned, ctx);
    }
    if is_protection {
        drop_legacy_protection_attrs(&elem.local_name, &mut owned, ctx);
    }
    if has_date_attr {
        normalize_strict_date_attrs(elem, &mut owned, ctx);
    }
    Cow::Owned(owned)
}

pub(super) fn is_strict_datetime_text_element(elem: &OoxmlElement) -> bool {
    (elem.namespace.as_str() == DCTERMS_NS
        && matches!(elem.local_name.as_ref(), "created" | "modified"))
        || (elem.namespace.as_str() == VT_NS && elem.local_name.as_ref() == "filetime")
}

pub(super) fn normalized_datetime_element_text(
    elem: &OoxmlElement,
    children: &[OoxmlNode],
    ctx: &mut SerializeCtx<'_>,
) -> Option<String> {
    if ctx.conformance != OoxmlConformance::Strict || !is_strict_datetime_text_element(elem) {
        return None;
    }
    if children.is_empty() || !children.iter().all(OoxmlNode::is_text) {
        return None;
    }
    let raw = wml_text_value_of(elem);
    match normalize_iso8601_datetime(&raw) {
        Some(norm) => Some(norm),
        None => {
            ctx.push_loss_warning(format!(
                "element `{}` text is not a valid ISO 8601 date-time for Strict OOXML",
                elem.local_name
            ));
            None
        }
    }
}

pub(super) fn serialize_node(
    node: &OoxmlNode,
    ctx: &mut SerializeCtx<'_>,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
    inherited_preserve: bool,
    root_declarations: Option<&str>,
    out: &mut String,
) -> Result<(), StoreError> {
    match node {
        OoxmlNode::Text(text) => {
            out.push_str(&escape_xml(&text.value)?);
            Ok(())
        }
        OoxmlNode::Element(elem) => serialize_element(
            elem,
            ctx,
            inherited_bindings,
            inherited_preserve,
            root_declarations,
            out,
        ),
    }
}

pub(super) fn serialize_element(
    elem: &OoxmlElement,
    ctx: &mut SerializeCtx<'_>,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
    inherited_preserve: bool,
    root_declarations: Option<&str>,
    out: &mut String,
) -> Result<(), StoreError> {
    let is_root = root_declarations.is_some();
    let mut declarations = String::new();
    let owned_bindings;
    let bindings = if elem.namespace_bindings().is_empty() {
        inherited_bindings
    } else {
        owned_bindings = collect_element_declarations(
            elem,
            is_root,
            inherited_bindings,
            ctx.prefixes,
            ctx.conformance,
            &mut declarations,
        )?;
        &owned_bindings
    };

    let elem_attrs = conformance_normalized_attributes(elem, is_root, ctx);
    let preserve = inherited_preserve_of(elem_attrs.as_ref(), inherited_preserve);
    let tag_name =
        controlled_element_qname(&elem.namespace, &elem.local_name, bindings, ctx.prefixes)?;

    out.push('<');
    out.push_str(&tag_name);
    if let Some(root_decls) = root_declarations {
        out.push_str(root_decls);
    }
    out.push_str(&declarations);

    for attr in ordered_unique_attributes(&elem.namespace, elem_attrs.as_ref())? {
        let attr_name =
            controlled_attribute_qname(&attr.namespace, &attr.local_name, ctx.prefixes)?;
        let raw_val =
            controlled_attribute_value(attr, elem, bindings, ctx.prefixes, ctx.conformance)?;
        let escaped_val = escape_xml_attr(&raw_val)?;
        let _ = write!(out, " {attr_name}=\"{escaped_val}\"");
    }

    let sig_children = significant_children(elem, preserve).into_owned();
    let ordered_children = serialized_property_order(elem, sig_children);
    if ordered_children.is_empty() {
        out.push_str("/>");
        return Ok(());
    }

    out.push('>');
    if let Some(norm_text) = normalized_datetime_element_text(elem, &ordered_children, ctx) {
        out.push_str(&escape_xml(&norm_text)?);
    } else {
        for child in &ordered_children {
            serialize_node(child, ctx, bindings, preserve, None, out)?;
        }
    }
    let _ = write!(out, "</{tag_name}>");
    Ok(())
}

/// Serializes a canonical [`OoxmlPart`] into normalized Transitional UTF-8 XML bytes.
pub fn serialize_ooxml_part(part: &OoxmlPart) -> Result<Vec<u8>, StoreError> {
    serialize_ooxml_part_with_warnings(part, OoxmlConformance::Transitional, None)
}

/// Serializes a canonical [`OoxmlPart`] for the requested [`OoxmlConformance`], returning XML bytes
/// and any diagnostic warnings emitted during Strict attribute normalization.
pub fn serialize_ooxml_part_with_conformance(
    part: &OoxmlPart,
    conformance: OoxmlConformance,
) -> Result<(Vec<u8>, Vec<ImportWarning>), StoreError> {
    let mut warnings = WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
    let bytes = serialize_ooxml_part_with_warnings(part, conformance, Some(&mut warnings))?;
    Ok((bytes, warnings.into_warnings()))
}

pub(crate) fn serialize_ooxml_part_with_warnings(
    part: &OoxmlPart,
    conformance: OoxmlConformance,
    warnings: Option<&mut WarningCollector>,
) -> Result<Vec<u8>, StoreError> {
    let mut out = String::with_capacity(256);
    out.push_str(XML_DECLARATION);
    serialize_ooxml_element_into(
        &part.root,
        conformance,
        Some(part.part_id.as_str()),
        warnings,
        &mut out,
    )?;
    Ok(out.into_bytes())
}

/// Serializes a single canonical [`OoxmlElement`] subtree as a standalone Transitional XML fragment.
pub fn serialize_ooxml_element(elem: &OoxmlElement) -> Result<String, StoreError> {
    let mut out = String::with_capacity(128);
    serialize_ooxml_element_into(elem, OoxmlConformance::Transitional, None, None, &mut out)?;
    Ok(out)
}

/// Serializes a single canonical [`OoxmlElement`] subtree for the requested [`OoxmlConformance`].
pub fn serialize_ooxml_element_with_conformance(
    elem: &OoxmlElement,
    conformance: OoxmlConformance,
) -> Result<(String, Vec<ImportWarning>), StoreError> {
    let mut warnings = WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
    let mut out = String::with_capacity(128);
    serialize_ooxml_element_into(elem, conformance, None, Some(&mut warnings), &mut out)?;
    Ok((out, warnings.into_warnings()))
}

pub(super) fn serialize_ooxml_element_into(
    elem: &OoxmlElement,
    conformance: OoxmlConformance,
    part_name: Option<&str>,
    warnings: Option<&mut WarningCollector>,
    out: &mut String,
) -> Result<(), StoreError> {
    let prefixes = controlled_prefix_map(elem, conformance);
    let (root_bindings, root_declarations) = root_scope_and_declarations(&prefixes, conformance)?;
    let mut ctx = SerializeCtx {
        prefixes: &prefixes,
        conformance,
        part_name,
        warnings,
    };
    serialize_element(
        elem,
        &mut ctx,
        &root_bindings,
        false,
        Some(&root_declarations),
        out,
    )
}
