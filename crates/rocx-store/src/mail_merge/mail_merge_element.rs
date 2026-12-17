use super::{
    Arc, BTreeMap, MAX_MAIL_MERGE_CELL_BYTES, MAX_MAIL_MERGE_COLS, MAX_MAIL_MERGE_FIELD_MAPS,
    MAX_MAIL_MERGE_JSON_DEPTH, MAX_MAIL_MERGE_ROWS, MAX_MAIL_MERGE_SOURCE_BYTES,
    MAX_MAIL_MERGE_STR_LEN, MailMergeDataType, MailMergeDestination, MailMergeError,
    MailMergeFieldMapData, MailMergeMainDocType, MailMergeOdso, MailMergeSettings,
    NamespaceBinding, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode,
    OoxmlPackage, RawXmlElement, RawXmlNode, ResourceLimits, SettingsEditOutcome, StoreError,
    WmlBuilder, XmlNamespace, compact_ascii_alnum, is_valid_xml_text, lookup_mapped_column,
    lookup_record_column, read_xml_bounded, settings_part_id, upsert_settings_element,
};

/// Validates that `settings` uses valid XML 1.0 text and bounded sizes.
pub fn validate_mail_merge_settings(settings: &MailMergeSettings) -> Result<(), MailMergeError> {
    validate_opt_str(
        "mainDocumentType",
        Some(settings.main_document_type.as_wml()),
    )?;
    validate_opt_str("dataType", Some(settings.data_type.as_wml()))?;
    if let Some(dest) = &settings.destination {
        validate_opt_str("destination", Some(dest.as_wml()))?;
    }
    validate_opt_str("connectString", settings.connect_string.as_deref())?;
    validate_opt_str("query", settings.query.as_deref())?;
    validate_opt_str("dataSource", settings.data_source_rel_id.as_deref())?;
    validate_opt_str("headerSource", settings.header_source_rel_id.as_deref())?;
    validate_opt_str("addressFieldName", settings.address_field_name.as_deref())?;
    validate_opt_str("mailSubject", settings.mail_subject.as_deref())?;
    if let Some(odso) = &settings.odso {
        validate_opt_str("odso.udl", odso.udl.as_deref())?;
        validate_opt_str("odso.table", odso.table.as_deref())?;
        validate_opt_str("odso.src", odso.src_rel_id.as_deref())?;
        if odso.field_map_data.len() > MAX_MAIL_MERGE_FIELD_MAPS {
            return Err(MailMergeError::LimitExceeded(format!(
                "fieldMapData count {} exceeds maximum {MAX_MAIL_MERGE_FIELD_MAPS}",
                odso.field_map_data.len()
            )));
        }
        for fm in &odso.field_map_data {
            validate_opt_str("fieldMapData.type", fm.map_type.as_deref())?;
            validate_opt_str("fieldMapData.name", fm.canonical_name.as_deref())?;
            validate_opt_str("fieldMapData.mappedName", fm.mapped_name.as_deref())?;
            validate_opt_str("fieldMapData.lid", fm.lid.as_deref())?;
        }
    }
    Ok(())
}

pub(super) fn validate_opt_str(label: &str, value: Option<&str>) -> Result<(), MailMergeError> {
    let Some(s) = value else {
        return Ok(());
    };
    if s.len() > MAX_MAIL_MERGE_STR_LEN {
        return Err(MailMergeError::LimitExceeded(format!(
            "{label} exceeds maximum length {MAX_MAIL_MERGE_STR_LEN}"
        )));
    }
    if !is_valid_xml_text(s) || s.contains(['\r', '\n']) {
        return Err(MailMergeError::InvalidData(format!(
            "{label} must be valid XML 1.0 text without line breaks"
        )));
    }
    Ok(())
}

/// Reads `<w:mailMerge>` from `word/settings.xml` (modeled or raw XML), returning `None` if absent.
///
/// Connection strings, queries, and relationships are read strictly as inert metadata.
#[must_use]
pub fn read_mail_merge_settings(pkg: &OoxmlPackage) -> Option<MailMergeSettings> {
    let sid = settings_part_id(pkg)?;
    if let Some(part) = pkg.part(&sid) {
        let mm = part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("mailMerge") || e.local_name.as_ref() == "mailMerge")?;
        return Some(parse_mail_merge_ooxml(mm));
    }
    if let Some(raw_bytes) = pkg.raw_part(&sid)
        && let Ok(root) = read_xml_bounded(raw_bytes, &ResourceLimits::DEFAULT)
    {
        let mm = root
            .children
            .iter()
            .filter_map(|n| match n {
                RawXmlNode::Element(e) => Some(e),
                RawXmlNode::Text(_) => None,
            })
            .find(|e| e.local_name.as_ref() == "mailMerge")?;
        return Some(parse_mail_merge_raw(mm));
    }
    None
}

pub(super) fn wml_attr_val<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attr(&XmlNamespace::Wml, local)
        .or_else(|| elem.attr(&XmlNamespace::None, local))
}

pub(super) fn rels_attr_id(elem: &OoxmlElement) -> Option<&str> {
    elem.attr(&XmlNamespace::Rels, "id")
        .or_else(|| elem.attr(&XmlNamespace::None, "id"))
}

pub(super) fn parse_wml_bool_val(raw: Option<&str>) -> bool {
    match raw.map(str::trim) {
        None => true,
        Some(v) => matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "on"),
    }
}

pub(super) fn parse_mail_merge_ooxml(mm: &OoxmlElement) -> MailMergeSettings {
    let mut out = MailMergeSettings::default();
    let mut direct_field_maps = Vec::new();
    for child in mm.children.iter().filter_map(OoxmlNode::as_element) {
        let local = child.local_name.as_ref();
        match local {
            "mainDocumentType" => {
                if let Some(v) = wml_attr_val(child, "val") {
                    out.main_document_type = MailMergeMainDocType::from_wml(v);
                }
            }
            "linkToQuery" => out.link_to_query = parse_wml_bool_val(wml_attr_val(child, "val")),
            "dataType" => {
                if let Some(v) = wml_attr_val(child, "val") {
                    out.data_type = MailMergeDataType::from_wml(v);
                }
            }
            "defaultSQL" => out.default_sql = parse_wml_bool_val(wml_attr_val(child, "val")),
            "doNotSuppressBlankLines" => {
                out.do_not_suppress_blank_lines = parse_wml_bool_val(wml_attr_val(child, "val"));
            }
            "destination" => {
                out.destination = wml_attr_val(child, "val").map(MailMergeDestination::from_wml);
            }
            "mailAsAttachment" => {
                out.mail_as_attachment = parse_wml_bool_val(wml_attr_val(child, "val"));
            }
            "viewMergedData" => {
                out.view_merged_data = parse_wml_bool_val(wml_attr_val(child, "val"));
            }
            "activeRecord" => {
                out.active_record =
                    wml_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "checkErrors" => {
                out.check_errors =
                    wml_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "connectString" => out.connect_string = wml_attr_val(child, "val").map(str::to_owned),
            "query" => out.query = wml_attr_val(child, "val").map(str::to_owned),
            "dataSource" => out.data_source_rel_id = rels_attr_id(child).map(str::to_owned),
            "headerSource" => out.header_source_rel_id = rels_attr_id(child).map(str::to_owned),
            "addressFieldName" => {
                out.address_field_name = wml_attr_val(child, "val").map(str::to_owned);
            }
            "mailSubject" => out.mail_subject = wml_attr_val(child, "val").map(str::to_owned),
            "odso" => out.odso = Some(parse_odso_ooxml(child)),
            "fieldMapData" if direct_field_maps.len() < MAX_MAIL_MERGE_FIELD_MAPS => {
                direct_field_maps.push(parse_field_map_ooxml(child));
            }
            _ => {}
        }
    }
    if !direct_field_maps.is_empty() {
        let odso = out.odso.get_or_insert_with(MailMergeOdso::default);
        let room = MAX_MAIL_MERGE_FIELD_MAPS.saturating_sub(odso.field_map_data.len());
        odso.field_map_data
            .extend(direct_field_maps.into_iter().take(room));
    }
    out
}

pub(super) fn parse_odso_ooxml(odso_el: &OoxmlElement) -> MailMergeOdso {
    let mut odso = MailMergeOdso::default();
    for child in odso_el.children.iter().filter_map(OoxmlNode::as_element) {
        match child.local_name.as_ref() {
            "udl" => odso.udl = wml_attr_val(child, "val").map(str::to_owned),
            "table" => odso.table = wml_attr_val(child, "val").map(str::to_owned),
            "src" => odso.src_rel_id = rels_attr_id(child).map(str::to_owned),
            "colDelim" => {
                odso.col_delim =
                    wml_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "fHdr" => odso.first_row_header = Some(parse_wml_bool_val(wml_attr_val(child, "val"))),
            "fieldMapData" if odso.field_map_data.len() < MAX_MAIL_MERGE_FIELD_MAPS => {
                odso.field_map_data.push(parse_field_map_ooxml(child));
            }
            _ => {}
        }
    }
    odso
}

pub(super) fn parse_field_map_ooxml(fm: &OoxmlElement) -> MailMergeFieldMapData {
    let mut out = MailMergeFieldMapData::default();
    for child in fm.children.iter().filter_map(OoxmlNode::as_element) {
        match child.local_name.as_ref() {
            "type" => out.map_type = wml_attr_val(child, "val").map(str::to_owned),
            "name" => out.canonical_name = wml_attr_val(child, "val").map(str::to_owned),
            "mappedName" => out.mapped_name = wml_attr_val(child, "val").map(str::to_owned),
            "column" => {
                out.column = wml_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "lid" => out.lid = wml_attr_val(child, "val").map(str::to_owned),
            "dynamicAddress" => {
                out.dynamic_address =
                    wml_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            _ => {}
        }
    }
    out
}

pub(super) fn raw_attr_val<'a>(elem: &'a RawXmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(super) fn parse_mail_merge_raw(mm: &RawXmlElement) -> MailMergeSettings {
    let mut out = MailMergeSettings::default();
    let mut direct_field_maps = Vec::new();
    for child in mm.children.iter().filter_map(|n| match n {
        RawXmlNode::Element(e) => Some(e),
        RawXmlNode::Text(_) => None,
    }) {
        match child.local_name.as_ref() {
            "mainDocumentType" => {
                if let Some(v) = raw_attr_val(child, "val") {
                    out.main_document_type = MailMergeMainDocType::from_wml(v);
                }
            }
            "linkToQuery" => out.link_to_query = parse_wml_bool_val(raw_attr_val(child, "val")),
            "dataType" => {
                if let Some(v) = raw_attr_val(child, "val") {
                    out.data_type = MailMergeDataType::from_wml(v);
                }
            }
            "defaultSQL" => out.default_sql = parse_wml_bool_val(raw_attr_val(child, "val")),
            "doNotSuppressBlankLines" => {
                out.do_not_suppress_blank_lines = parse_wml_bool_val(raw_attr_val(child, "val"));
            }
            "destination" => {
                out.destination = raw_attr_val(child, "val").map(MailMergeDestination::from_wml);
            }
            "mailAsAttachment" => {
                out.mail_as_attachment = parse_wml_bool_val(raw_attr_val(child, "val"));
            }
            "viewMergedData" => {
                out.view_merged_data = parse_wml_bool_val(raw_attr_val(child, "val"));
            }
            "activeRecord" => {
                out.active_record =
                    raw_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "checkErrors" => {
                out.check_errors =
                    raw_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "connectString" => out.connect_string = raw_attr_val(child, "val").map(str::to_owned),
            "query" => out.query = raw_attr_val(child, "val").map(str::to_owned),
            "dataSource" => out.data_source_rel_id = raw_attr_val(child, "id").map(str::to_owned),
            "headerSource" => {
                out.header_source_rel_id = raw_attr_val(child, "id").map(str::to_owned);
            }
            "addressFieldName" => {
                out.address_field_name = raw_attr_val(child, "val").map(str::to_owned);
            }
            "mailSubject" => out.mail_subject = raw_attr_val(child, "val").map(str::to_owned),
            "odso" => out.odso = Some(parse_odso_raw(child)),
            "fieldMapData" if direct_field_maps.len() < MAX_MAIL_MERGE_FIELD_MAPS => {
                direct_field_maps.push(parse_field_map_raw(child));
            }
            _ => {}
        }
    }
    if !direct_field_maps.is_empty() {
        let odso = out.odso.get_or_insert_with(MailMergeOdso::default);
        let room = MAX_MAIL_MERGE_FIELD_MAPS.saturating_sub(odso.field_map_data.len());
        odso.field_map_data
            .extend(direct_field_maps.into_iter().take(room));
    }
    out
}

pub(super) fn parse_odso_raw(odso_el: &RawXmlElement) -> MailMergeOdso {
    let mut odso = MailMergeOdso::default();
    for child in odso_el.children.iter().filter_map(|n| match n {
        RawXmlNode::Element(e) => Some(e),
        RawXmlNode::Text(_) => None,
    }) {
        match child.local_name.as_ref() {
            "udl" => odso.udl = raw_attr_val(child, "val").map(str::to_owned),
            "table" => odso.table = raw_attr_val(child, "val").map(str::to_owned),
            "src" => odso.src_rel_id = raw_attr_val(child, "id").map(str::to_owned),
            "colDelim" => {
                odso.col_delim =
                    raw_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "fHdr" => odso.first_row_header = Some(parse_wml_bool_val(raw_attr_val(child, "val"))),
            "fieldMapData" if odso.field_map_data.len() < MAX_MAIL_MERGE_FIELD_MAPS => {
                odso.field_map_data.push(parse_field_map_raw(child));
            }
            _ => {}
        }
    }
    odso
}

pub(super) fn parse_field_map_raw(fm: &RawXmlElement) -> MailMergeFieldMapData {
    let mut out = MailMergeFieldMapData::default();
    for child in fm.children.iter().filter_map(|n| match n {
        RawXmlNode::Element(e) => Some(e),
        RawXmlNode::Text(_) => None,
    }) {
        match child.local_name.as_ref() {
            "type" => out.map_type = raw_attr_val(child, "val").map(str::to_owned),
            "name" => out.canonical_name = raw_attr_val(child, "val").map(str::to_owned),
            "mappedName" => out.mapped_name = raw_attr_val(child, "val").map(str::to_owned),
            "column" => {
                out.column = raw_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            "lid" => out.lid = raw_attr_val(child, "val").map(str::to_owned),
            "dynamicAddress" => {
                out.dynamic_address =
                    raw_attr_val(child, "val").and_then(|v| v.trim().parse::<u32>().ok());
            }
            _ => {}
        }
    }
    out
}

pub(super) fn wml_val_child(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    local_name: &str,
    val: &str,
) -> OoxmlNode {
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        local_name,
        vec![builder.attr("val", val)],
        Vec::new(),
    ))
}

pub(super) fn wml_flag_child(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    local_name: &str,
) -> OoxmlNode {
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        local_name,
        Vec::new(),
        Vec::new(),
    ))
}

pub(super) fn rels_id_child(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    local_name: &str,
    rel_id: &str,
) -> OoxmlNode {
    let attr = OoxmlAttribute::new(XmlNamespace::Rels, "id", Some(Arc::from("r")), rel_id);
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        local_name,
        vec![attr],
        Vec::new(),
    ))
}

pub(super) fn build_mail_merge_element(settings: &MailMergeSettings) -> OoxmlElement {
    let builder = WmlBuilder::for_bindings(&[NamespaceBinding {
        prefix: "w".to_owned(),
        namespace: XmlNamespace::Wml,
    }]);
    let mut alloc = NodeIdAllocator::new();
    let mut children = Vec::new();
    children.push(wml_val_child(
        &builder,
        &mut alloc,
        "mainDocumentType",
        settings.main_document_type.as_wml(),
    ));
    if settings.link_to_query {
        children.push(wml_flag_child(&builder, &mut alloc, "linkToQuery"));
    }
    children.push(wml_val_child(
        &builder,
        &mut alloc,
        "dataType",
        settings.data_type.as_wml(),
    ));
    if settings.default_sql {
        children.push(wml_flag_child(&builder, &mut alloc, "defaultSQL"));
    }
    if settings.do_not_suppress_blank_lines {
        children.push(wml_flag_child(
            &builder,
            &mut alloc,
            "doNotSuppressBlankLines",
        ));
    }
    if let Some(dest) = &settings.destination {
        children.push(wml_val_child(
            &builder,
            &mut alloc,
            "destination",
            dest.as_wml(),
        ));
    }
    if settings.mail_as_attachment {
        children.push(wml_flag_child(&builder, &mut alloc, "mailAsAttachment"));
    }
    if settings.view_merged_data {
        children.push(wml_flag_child(&builder, &mut alloc, "viewMergedData"));
    }
    if let Some(active) = settings.active_record {
        children.push(wml_val_child(
            &builder,
            &mut alloc,
            "activeRecord",
            &active.to_string(),
        ));
    }
    if let Some(err_mode) = settings.check_errors {
        children.push(wml_val_child(
            &builder,
            &mut alloc,
            "checkErrors",
            &err_mode.to_string(),
        ));
    }
    if let Some(conn) = &settings.connect_string {
        children.push(wml_val_child(&builder, &mut alloc, "connectString", conn));
    }
    if let Some(q) = &settings.query {
        children.push(wml_val_child(&builder, &mut alloc, "query", q));
    }
    if let Some(rid) = &settings.data_source_rel_id {
        children.push(rels_id_child(&builder, &mut alloc, "dataSource", rid));
    }
    if let Some(rid) = &settings.header_source_rel_id {
        children.push(rels_id_child(&builder, &mut alloc, "headerSource", rid));
    }
    if let Some(afn) = &settings.address_field_name {
        children.push(wml_val_child(&builder, &mut alloc, "addressFieldName", afn));
    }
    if let Some(subj) = &settings.mail_subject {
        children.push(wml_val_child(&builder, &mut alloc, "mailSubject", subj));
    }
    if let Some(odso) = &settings.odso {
        children.push(build_odso_node(&builder, &mut alloc, odso));
    }
    Arc::try_unwrap(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        "mailMerge",
        Vec::new(),
        children,
    ))
    .expect("freshly built element has single Arc owner")
}

pub(super) fn build_odso_node(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    odso: &MailMergeOdso,
) -> OoxmlNode {
    let mut children = Vec::new();
    if let Some(udl) = &odso.udl {
        children.push(wml_val_child(builder, alloc, "udl", udl));
    }
    if let Some(table) = &odso.table {
        children.push(wml_val_child(builder, alloc, "table", table));
    }
    if let Some(rid) = &odso.src_rel_id {
        children.push(rels_id_child(builder, alloc, "src", rid));
    }
    if let Some(delim) = odso.col_delim {
        children.push(wml_val_child(
            builder,
            alloc,
            "colDelim",
            &delim.to_string(),
        ));
    }
    if let Some(fhdr) = odso.first_row_header {
        children.push(wml_val_child(
            builder,
            alloc,
            "fHdr",
            if fhdr { "1" } else { "0" },
        ));
    }
    for fm in odso.field_map_data.iter().take(MAX_MAIL_MERGE_FIELD_MAPS) {
        let mut fm_children = Vec::new();
        if let Some(t) = &fm.map_type {
            fm_children.push(wml_val_child(builder, alloc, "type", t));
        }
        if let Some(name) = &fm.canonical_name {
            fm_children.push(wml_val_child(builder, alloc, "name", name));
        }
        if let Some(mapped) = &fm.mapped_name {
            fm_children.push(wml_val_child(builder, alloc, "mappedName", mapped));
        }
        if let Some(col) = fm.column {
            fm_children.push(wml_val_child(builder, alloc, "column", &col.to_string()));
        }
        if let Some(lid) = &fm.lid {
            fm_children.push(wml_val_child(builder, alloc, "lid", lid));
        }
        if let Some(dyn_addr) = fm.dynamic_address {
            fm_children.push(wml_val_child(
                builder,
                alloc,
                "dynamicAddress",
                &dyn_addr.to_string(),
            ));
        }
        children.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Generic,
            "fieldMapData",
            Vec::new(),
            fm_children,
        )));
    }
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        "odso",
        Vec::new(),
        children,
    ))
}

/// Inserts, replaces, or removes `<w:mailMerge>` in `word/settings.xml` at `CT_Settings` schema position.
pub fn write_mail_merge_settings(
    pkg: &mut OoxmlPackage,
    settings: Option<&MailMergeSettings>,
) -> Result<SettingsEditOutcome, StoreError> {
    let elem = settings.map(build_mail_merge_element);
    upsert_settings_element(pkg, "mailMerge", elem)
}

pub(super) fn check_source_byte_budget(
    len: usize,
    limits: &ResourceLimits,
) -> Result<(), MailMergeError> {
    let cap = limits.max_part_bytes.min(MAX_MAIL_MERGE_SOURCE_BYTES);
    if len > cap {
        return Err(MailMergeError::LimitExceeded(format!(
            "dataset size {len} bytes exceeds maximum {cap} bytes"
        )));
    }
    Ok(())
}

pub(super) fn validate_dataset_cell(label: &str, text: &str) -> Result<(), MailMergeError> {
    if text.len() > MAX_MAIL_MERGE_CELL_BYTES {
        return Err(MailMergeError::LimitExceeded(format!(
            "dataset {label} exceeds maximum {MAX_MAIL_MERGE_CELL_BYTES} bytes"
        )));
    }
    if !is_valid_xml_text(text) {
        return Err(MailMergeError::InvalidData(format!(
            "dataset {label} contains invalid XML 1.0 characters"
        )));
    }
    Ok(())
}

pub(super) fn check_json_depth(
    val: &serde_json::Value,
    depth: usize,
) -> Result<(), MailMergeError> {
    if depth > MAX_MAIL_MERGE_JSON_DEPTH {
        return Err(MailMergeError::LimitExceeded(format!(
            "JSON nesting depth exceeds maximum {MAX_MAIL_MERGE_JSON_DEPTH}"
        )));
    }
    match val {
        serde_json::Value::Array(items) => {
            for item in items {
                check_json_depth(item, depth + 1)?;
            }
        }
        serde_json::Value::Object(map) => {
            for v in map.values() {
                check_json_depth(v, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn detect_csv_delimiter(text: &str) -> char {
    let first_line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let mut in_quotes = false;
    let mut commas = 0usize;
    let mut semis = 0usize;
    let mut tabs = 0usize;
    for ch in first_line.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => commas += 1,
            ';' if !in_quotes => semis += 1,
            '\t' if !in_quotes => tabs += 1,
            _ => {}
        }
    }
    if tabs > commas && tabs >= semis {
        '\t'
    } else if semis > commas {
        ';'
    } else {
        ','
    }
}

pub(super) fn parse_rfc4180_rows(
    text: &str,
    delim: char,
) -> Result<Vec<Vec<String>>, MailMergeError> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut in_quotes = false;
    let mut field_started = false;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    push_csv_char(&mut cell, '"')?;
                } else {
                    in_quotes = false;
                }
            } else {
                push_csv_char(&mut cell, ch)?;
            }
            continue;
        }
        if ch == '"' && !field_started {
            in_quotes = true;
            field_started = true;
        } else if ch == delim {
            push_csv_cell(&mut current_row, &mut cell, &mut field_started)?;
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if field_started || !current_row.is_empty() {
                push_csv_cell(&mut current_row, &mut cell, &mut field_started)?;
                push_csv_row(&mut rows, &mut current_row)?;
            }
        } else {
            field_started = true;
            push_csv_char(&mut cell, ch)?;
        }
    }
    if in_quotes {
        return Err(MailMergeError::InvalidData(
            "unterminated quoted CSV field".to_owned(),
        ));
    }
    if field_started || !current_row.is_empty() {
        push_csv_cell(&mut current_row, &mut cell, &mut field_started)?;
        push_csv_row(&mut rows, &mut current_row)?;
    }
    Ok(rows)
}

pub(super) fn push_csv_char(cell: &mut String, ch: char) -> Result<(), MailMergeError> {
    if cell.len().saturating_add(ch.len_utf8()) > MAX_MAIL_MERGE_CELL_BYTES {
        return Err(MailMergeError::LimitExceeded(format!(
            "CSV cell exceeds maximum {MAX_MAIL_MERGE_CELL_BYTES} bytes"
        )));
    }
    cell.push(ch);
    Ok(())
}

pub(super) fn push_csv_cell(
    row: &mut Vec<String>,
    cell: &mut String,
    field_started: &mut bool,
) -> Result<(), MailMergeError> {
    if row.len() >= MAX_MAIL_MERGE_COLS {
        return Err(MailMergeError::LimitExceeded(format!(
            "CSV column count exceeds maximum {MAX_MAIL_MERGE_COLS}"
        )));
    }
    row.push(std::mem::take(cell));
    *field_started = false;
    Ok(())
}

pub(super) fn push_csv_row(
    rows: &mut Vec<Vec<String>>,
    row: &mut Vec<String>,
) -> Result<(), MailMergeError> {
    if rows.len() > MAX_MAIL_MERGE_ROWS {
        return Err(MailMergeError::LimitExceeded(format!(
            "CSV row count exceeds maximum {MAX_MAIL_MERGE_ROWS}"
        )));
    }
    rows.push(std::mem::take(row));
    Ok(())
}

/// Looks up `name` in `record` using `<w:fieldMapData>` mappings and case-insensitive column matching.
#[must_use]
pub fn resolve_merge_field_in_record(
    record: &BTreeMap<String, String>,
    field_map: &[MailMergeFieldMapData],
    name: &str,
    prefer_mapped: bool,
) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    if prefer_mapped
        && let Some(mapped_col) = lookup_mapped_column(field_map, trimmed)
        && let Some(val) = lookup_record_column(record, mapped_col)
    {
        return Some(val.to_owned());
    }
    if let Some(val) = lookup_record_column(record, trimmed) {
        return Some(val.to_owned());
    }
    if !prefer_mapped
        && let Some(mapped_col) = lookup_mapped_column(field_map, trimmed)
        && let Some(val) = lookup_record_column(record, mapped_col)
    {
        return Some(val.to_owned());
    }
    // Check common canonical aliases (e.g. "FirstName" vs "First Name")
    let compact = compact_ascii_alnum(trimmed);
    for fm in field_map {
        if let Some(canon) = fm.canonical_name.as_deref()
            && compact_ascii_alnum(canon) == compact
            && let Some(mapped) = fm.mapped_name.as_deref()
            && let Some(val) = lookup_record_column(record, mapped)
        {
            return Some(val.to_owned());
        }
    }
    record
        .iter()
        .find(|(k, _)| compact_ascii_alnum(k) == compact)
        .map(|(_, v)| v.clone())
}
