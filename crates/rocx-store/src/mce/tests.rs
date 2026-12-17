use rocx_contracts::{PartId, ResourceLimits};

use super::{MAX_MCE_DEPTH, MceContext, MceScope, is_alternate_content, validate_part_mce};
use crate::errors::{StoreError, WarningCollector};
use crate::namespaces::{
    ADEC_NS, ASVG_NS, CHART_NS, CX_NS, DGM_NS, DRAWINGML_NS, MC_NS, OMML_NS, PIC_NS, RELS_NS,
    ROCX_EXT_NS, VML_NS, W14_NS, W15_NS, W16_NS, W16CEX_NS, W16CID_NS, W16DU_NS, W16SDTDH_NS,
    W16SE_NS, WML_NS, WP_NS, WP14_NS, WP15_NS, WPC_NS, WPG_NS, WPS_NS, XML_NS, XSI_NS,
};
use crate::package::OoxmlPackage;
use crate::serialize::serialize_ooxml_part;
use crate::tree::{OoxmlNode, OoxmlPart, build_ooxml_part};
use crate::xml::read_xml_bounded;

const DOC_CT: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";

fn build_part(xml: &str) -> OoxmlPart {
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse xml");
    let mut warnings = WarningCollector::new(64);
    build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        DOC_CT,
        &raw,
        &mut warnings,
    )
    .expect("build part")
}

fn collect_text_logical(
    ctx: &MceContext,
    elem: &crate::tree::OoxmlElement,
    scope: &MceScope,
    depth: usize,
    out: &mut String,
) {
    if depth > MAX_MCE_DEPTH {
        return;
    }
    let child_scope = scope.push_element(elem);
    let logical = ctx.logical_children(&elem.children, child_scope.as_ref(), depth, 32);
    for item in logical.iter(child_scope.as_ref()) {
        match item.node {
            OoxmlNode::Text(t) if elem.is_wml("t") => out.push_str(&t.value),
            OoxmlNode::Text(_) => {}
            OoxmlNode::Element(ce) => {
                collect_text_logical(ctx, ce, item.scope, depth + 1, out);
            }
        }
    }
}

#[test]
fn standard_registry_recognizes_word_and_ooxml_namespaces() {
    let ctx = MceContext::standard();
    for uri in [
        XML_NS,
        MC_NS,
        XSI_NS,
        RELS_NS,
        WML_NS,
        OMML_NS,
        DRAWINGML_NS,
        WP_NS,
        WP14_NS,
        WP15_NS,
        WPS_NS,
        WPG_NS,
        WPC_NS,
        PIC_NS,
        VML_NS,
        W14_NS,
        W15_NS,
        W16_NS,
        W16SE_NS,
        W16CID_NS,
        W16CEX_NS,
        W16SDTDH_NS,
        W16DU_NS,
        DGM_NS,
        CHART_NS,
        CX_NS,
        ASVG_NS,
        ADEC_NS,
        ROCX_EXT_NS,
    ] {
        assert!(ctx.is_understood(uri), "expected understood: {uri}");
    }
    // Strict URIs map to Transitional and are also understood.
    assert!(ctx.is_understood("http://purl.oclc.org/ooxml/wordprocessingml/main"));
    assert!(!ctx.is_understood(""));
    assert!(!ctx.is_understood("urn:example:unsupported"));

    let empty = MceContext::empty().with_namespace("urn:custom:ext");
    assert!(!empty.is_understood(WML_NS));
    assert!(empty.is_understood("urn:custom:ext"));

    let without_wps = MceContext::standard().without_namespace(WPS_NS);
    assert!(!without_wps.is_understood(WPS_NS));
    assert!(without_wps.is_understood(WML_NS));
}

#[test]
fn evaluates_multiple_choice_branches_and_nested_alternate_content() {
    let part = build_part(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wps="{WPS_NS}" xmlns:w14="{W14_NS}" xmlns:ext="urn:example:unknown">
              <w:body>
                <w:p>
                  <mc:AlternateContent>
                    <mc:Choice Requires="ext"><w:r><w:t>FirstUnknown</w:t></w:r></mc:Choice>
                    <mc:Choice Requires="wps ext"><w:r><w:t>MixedUnknown</w:t></w:r></mc:Choice>
                    <mc:Choice Requires="wps w14">
                      <mc:AlternateContent>
                        <mc:Choice Requires="ext"><w:r><w:t>InnerUnknown</w:t></w:r></mc:Choice>
                        <mc:Fallback><w:r><w:t>NestedFallbackChosen</w:t></w:r></mc:Fallback>
                      </mc:AlternateContent>
                    </mc:Choice>
                    <mc:Choice Requires="w14"><w:r><w:t>FourthChoiceIgnored</w:t></w:r></mc:Choice>
                    <mc:Fallback><w:r><w:t>OuterFallback</w:t></w:r></mc:Fallback>
                  </mc:AlternateContent>
                </w:p>
              </w:body>
            </w:document>"#
    ));

    let ctx = MceContext::standard();
    let root_scope = MceScope::new_rooted();
    let mut text = String::new();
    collect_text_logical(&ctx, &part.root, &root_scope, 0, &mut text);
    assert_eq!(text, "NestedFallbackChosen");

    // Lossless tree keeps all Choice branches and Fallback intact.
    let serialized = String::from_utf8(serialize_ooxml_part(&part).expect("serialize")).unwrap();
    assert!(serialized.contains("FirstUnknown"));
    assert!(serialized.contains("MixedUnknown"));
    assert!(serialized.contains("NestedFallbackChosen"));
    assert!(serialized.contains("OuterFallback"));
}

#[test]
fn process_content_unwraps_wildcard_and_qualified_names_losslessly() {
    let part = build_part(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:ext="urn:example:ext1" xmlns:other="urn:example:ext2"
              mc:Ignorable="ext other"
              mc:ProcessContent="ext:* other:keep">
              <w:body>
                <w:p>
                  <ext:outer><ext:inner><w:r><w:t>Wildcard</w:t></w:r></ext:inner></ext:outer>
                  <other:keep><w:r><w:t>Qualified</w:t></w:r><other:drop><w:r><w:t>Hidden</w:t></w:r></other:drop></other:keep>
                  <other:skip><w:r><w:t>Skipped</w:t></w:r></other:skip>
                </w:p>
              </w:body>
            </w:document>"#
    ));

    let ctx = MceContext::standard();
    let root_scope = MceScope::new_rooted();
    let mut text = String::new();
    collect_text_logical(&ctx, &part.root, &root_scope, 0, &mut text);
    assert_eq!(text, "WildcardQualified");

    // Round-trip through serialize -> parse preserves mc:ProcessContent wildcard and tree.
    let xml_bytes = serialize_ooxml_part(&part).expect("serialize");
    let xml_str = String::from_utf8(xml_bytes.clone()).unwrap();
    assert!(xml_str.contains("ext:*") || xml_str.contains(":*"));
    assert!(xml_str.contains("Skipped"));

    let raw = read_xml_bounded(&xml_bytes, &ResourceLimits::DEFAULT).expect("reparse");
    let mut warnings = WarningCollector::new(64);
    let reparsed =
        build_ooxml_part(part.part_id.clone(), DOC_CT, &raw, &mut warnings).expect("rebuild");
    let mut text_after = String::new();
    collect_text_logical(&ctx, &reparsed.root, &root_scope, 0, &mut text_after);
    assert_eq!(text_after, "WildcardQualified");
}

#[test]
fn must_understand_rejects_unknown_and_allows_known_or_unselected() {
    let ctx = MceContext::standard();

    let known_part = build_part(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" mc:MustUnderstand="w14"><w:body><w:p/></w:body></w:document>"#
    ));
    validate_part_mce(&known_part, &ctx, &ResourceLimits::DEFAULT)
        .expect("understood MustUnderstand passes");

    let unknown_part = build_part(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:ext="urn:example:unknown" mc:MustUnderstand="ext"><w:body><w:p/></w:body></w:document>"#
    ));
    let err = validate_part_mce(&unknown_part, &ctx, &ResourceLimits::DEFAULT)
        .expect_err("unknown MustUnderstand must fail");
    assert!(matches!(
        err,
        StoreError::UnsupportedMustUnderstandNamespace {
            ref prefix,
            ref namespace,
            ..
        } if prefix == "ext" && namespace == "urn:example:unknown"
    ));

    // Unselected Choice containing MustUnderstand for an unknown namespace does not fail.
    let unselected_part = build_part(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:ext="urn:example:unknown">
              <w:body><w:p>
                <mc:AlternateContent>
                  <mc:Choice Requires="ext"><w:r mc:MustUnderstand="ext"><w:t>Skip</w:t></w:r></mc:Choice>
                  <mc:Fallback><w:r><w:t>Use</w:t></w:r></mc:Fallback>
                </mc:AlternateContent>
              </w:p></w:body>
            </w:document>"#
    ));
    validate_part_mce(&unselected_part, &ctx, &ResourceLimits::DEFAULT)
        .expect("unselected Choice MustUnderstand must not reject");

    // Undeclared prefix in MustUnderstand fails at parse/classify time.
    let raw_undeclared = read_xml_bounded(
            format!(
                r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" mc:MustUnderstand="missing"><w:body/></w:document>"#
            )
            .as_bytes(),
            &ResourceLimits::DEFAULT,
        )
        .expect("raw xml");
    let mut warnings = WarningCollector::new(16);
    let undeclared_err = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        DOC_CT,
        &raw_undeclared,
        &mut warnings,
    )
    .expect_err("undeclared MustUnderstand fails");
    assert!(matches!(undeclared_err, StoreError::Xml(_)));
}

#[test]
fn is_alternate_content_and_from_part_and_container_helpers_work() {
    let part = build_part(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wps="{WPS_NS}">
              <w:body>
                <w:p>
                  <mc:AlternateContent>
                    <mc:Choice Requires="wps"><w:r><w:t>Ok</w:t></w:r></mc:Choice>
                  </mc:AlternateContent>
                </w:p>
              </w:body>
            </w:document>"#
    ));
    let body = part.root.children[0].as_element().unwrap();
    let para = body.children[0].as_element().unwrap();
    let ac = para.children[0].as_element().unwrap();
    assert!(is_alternate_content(ac));
    assert!(!is_alternate_content(para));

    let ctx = MceContext::standard();
    let scope = MceScope::from_part_and_container(Some(&part), para);
    assert!(scope.is_rooted());
    let branch = ctx.select_alternate_content(ac, &scope).expect("choice");
    assert_eq!(branch.local_name.as_ref(), "Choice");

    // Unrooted scope falls back to well-known prefixes.
    let unrooted = MceScope::from_part_and_container(None, para);
    assert!(!unrooted.is_rooted());
    let branch2 = ctx.select_alternate_content(ac, &unrooted).expect("choice");
    assert_eq!(branch2.local_name.as_ref(), "Choice");

    // Blank package round-trip smoke check.
    let blank = OoxmlPackage::new_blank();
    let bytes = blank.to_bytes().expect("to_bytes");
    let (reloaded, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("from_bytes");
    assert_eq!(reloaded.main_part_id(), blank.main_part_id());
}

#[test]
fn logical_children_respects_depth_and_node_budgets_and_missing_requires() {
    let part = build_part(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:ext="urn:example:ext"
              mc:Ignorable="ext" mc:ProcessContent="ext:*">
              <w:body>
                <w:p>
                  <mc:AlternateContent>
                    <mc:Choice><w:r><w:t>MissingRequires</w:t></w:r></mc:Choice>
                    <mc:Choice Requires=""><w:r><w:t>EmptyRequires</w:t></w:r></mc:Choice>
                    <mc:Fallback><w:r><w:t>UsedFallback</w:t></w:r></mc:Fallback>
                  </mc:AlternateContent>
                  <ext:wrap><w:r><w:t>Unwrapped</w:t></w:r></ext:wrap>
                </w:p>
              </w:body>
            </w:document>"#
    ));
    let ctx = MceContext::standard();
    let body = part.root.children[0].as_element().unwrap();
    let para = body.children[0].as_element().unwrap();
    let scope = MceScope::from_part_and_container(Some(&part), para);

    let ac = para.children[0].as_element().unwrap();
    let chosen = ctx.select_alternate_content(ac, &scope).expect("fallback");
    assert_eq!(chosen.local_name.as_ref(), "Fallback");
    assert!(ctx.select_alternate_content(para, &scope).is_none());

    let wrap = para.children[1].as_element().unwrap();
    assert!(scope.is_ignored_element(&ctx, wrap));
    assert!(scope.should_unwrap_element(&ctx, wrap));

    // Tight depth budget drops expansion cleanly.
    let capped_depth = ctx.logical_children(&para.children, &scope, 33, 32);
    assert_eq!(capped_depth.iter(&scope).count(), para.children.len());

    // Tight node budget stops expansion cleanly without panic.
    let capped_nodes = ctx.logical_children_bounded(&para.children, &scope, 0, 32, 1);
    assert!(capped_nodes.iter(&scope).count() <= 1);

    // Tight ResourceLimits on validate_part_mce triggers ResourceLimitExceeded.
    let tiny_limits = ResourceLimits {
        max_xml_nodes: 2,
        ..ResourceLimits::DEFAULT
    };
    let limit_err = validate_part_mce(&part, &ctx, &tiny_limits).expect_err("node limit");
    assert!(matches!(limit_err, StoreError::Contract(_)));
}

#[test]
fn expand_element_slice_and_from_part_body_preserve_branch_and_wrapper_scopes() {
    let part = build_part(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}">
              <w:body xmlns:ext="urn:example:body-ext" mc:Ignorable="ext" mc:ProcessContent="ext:*">
                <ext:wrap xmlns:inner="urn:example:inner" mc:Ignorable="inner" mc:ProcessContent="inner:*">
                  <mc:AlternateContent xmlns:ac="urn:example:ac" mc:Ignorable="ac">
                    <mc:Choice Requires="w">
                      <inner:box><w:p><w:r><w:t>Inside</w:t></w:r></w:p></inner:box>
                    </mc:Choice>
                  </mc:AlternateContent>
                </ext:wrap>
              </w:body>
            </w:document>"#
    ));
    let body = part.root.children[0].as_element().unwrap();
    let body_scope = MceScope::from_part_body(Some(&part));
    assert!(body_scope.is_rooted());
    assert!(body_scope.resolve_prefix(Some("ext")).is_some());

    let elems: Vec<&crate::OoxmlElement> = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(std::convert::AsRef::as_ref)
        .collect();
    let ctx = MceContext::standard();
    let expanded = ctx.expand_element_slice(&elems, &body_scope, 0, MAX_MCE_DEPTH);
    assert_eq!(expanded.len(), 1);
    let (para, para_scope) = &expanded[0];
    assert_eq!(para.local_name.as_ref(), "p");
    assert!(para_scope.resolve_prefix(Some("ext")).is_some());
    assert!(para_scope.resolve_prefix(Some("inner")).is_some());
    assert!(para_scope.is_ignorable_ns(&crate::XmlNamespace::from_uri("urn:example:ac")));
}
