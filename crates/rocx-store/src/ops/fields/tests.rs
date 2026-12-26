use std::collections::BTreeMap;

use rocx_contracts::ResourceLimits;

use crate::errors::StoreRejection;
use crate::namespaces::{OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::fields::{EquationInput, PageFieldKind, TocEntry, is_allowed_field_instruction};
use crate::ops::{TreeDocOp, find_element_in_part};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::revision_view::project_final_paragraph_text;
use crate::store::TreeDocumentStore;
use crate::tree::{NodeKind, OoxmlElement, OoxmlNode};

fn pkg_from_doc_xml(doc_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip fixture");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open fixture")
        .0
}

fn assert_d9_parity(pkg: &OoxmlPackage) {
    let saved = pkg.to_bytes().expect("serialize");
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    for (part_id, part) in pkg.parts() {
        let reopened_part = reopened.part(part_id).expect("part survives reopen");
        assert_eq!(
            canonical_ooxml_fingerprint(part),
            canonical_ooxml_fingerprint(reopened_part),
            "canonical fingerprint mismatch for `{}`",
            part_id.as_str()
        );
    }

    let d1 = semantic_digest(pkg);
    let d2 = semantic_digest(&reopened);
    let diffs = diff_semantic_digests(&d1, &d2);
    assert!(diffs.is_empty(), "semantic digest mismatch: {diffs:?}");
}

fn has_element_named(root: &OoxmlElement, ns: XmlNamespace, local: &str) -> bool {
    if root.namespace == ns && root.local_name.as_ref() == local {
        return true;
    }
    root.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| has_element_named(ce, ns.clone(), local))
}

fn collect_fld_chars<'a>(elem: &'a OoxmlElement, out: &mut Vec<&'a OoxmlElement>) {
    if elem.kind == NodeKind::FldChar {
        out.push(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_fld_chars(ce, out);
        }
    }
}

fn assert_formula_allowlist_and_formatting(deep_parens: &str) {
    use crate::table_formula::{
        FormulaError, MAX_FORMULA_LEN, MAX_FORMULA_NODES, format_formula_number,
        is_allowed_formula_instruction,
    };

    assert_eq!(FormulaError::Syntax.to_string(), "!Syntax Error");
    assert_eq!(FormulaError::ZeroDivide.to_string(), "!Zero Divide");
    assert_eq!(FormulaError::CircularRef.to_string(), "!Circular Ref");
    assert_eq!(FormulaError::OutOfRange.to_string(), "!Out of Range");
    assert_eq!(FormulaError::LimitExceeded.to_string(), "!Limit Exceeded");

    assert!(is_allowed_formula_instruction("=SUM(ABOVE)"));
    assert!(is_allowed_formula_instruction(
        r#" =sum(left) \# "$#,##0.00" "#
    ));
    assert!(!is_allowed_formula_instruction("=DDEAUTO()"));
    assert!(!is_allowed_formula_instruction("=SUM(ABOVE"));
    assert!(!is_allowed_formula_instruction("="));
    assert!(!is_allowed_formula_instruction(&format!(
        "={}",
        "1+".repeat(MAX_FORMULA_LEN)
    )));
    assert!(!is_allowed_formula_instruction(deep_parens));
    let many_nodes = format!("={}", vec!["1"; MAX_FORMULA_NODES + 2].join("+"));
    assert!(!is_allowed_formula_instruction(&many_nodes));

    assert_eq!(format_formula_number(-0.0, None), "0");
    assert_eq!(format_formula_number(1234.5, Some("#,##0.00")), "1,234.50");
    assert_eq!(
        format_formula_number(1234.5, Some("$#,##0.00")),
        "$1,234.50"
    );
    assert_eq!(format_formula_number(0.256, Some("0%")), "26%");
}

fn collect_tbl_cells(tbl_elem: &OoxmlElement) -> Vec<rocx_contracts::NodeId> {
    let mut cell_ids = Vec::new();
    for child in &tbl_elem.children {
        if let Some(tr) = child.as_element().filter(|e| e.is_wml("tr")) {
            for tc in &tr.children {
                if let Some(cell) = tc.as_element().filter(|e| e.is_wml("tc")) {
                    cell_ids.push(cell.id);
                }
            }
        }
    }
    cell_ids
}

fn first_cell_para_text(store: &TreeDocumentStore, cell_id: rocx_contracts::NodeId) -> String {
    let p = find_element_in_part(store.package().main_part(), cell_id)
        .unwrap()
        .children
        .iter()
        .find_map(|n| n.as_element().filter(|e| e.kind == NodeKind::Paragraph))
        .unwrap();
    project_final_paragraph_text(p)
}

fn assert_latex_constructs_and_bounds() {
    use crate::latex_omml::{
        LatexError, MAX_LATEX_DEPTH, MAX_LATEX_LEN, MAX_LATEX_NODES, latex_to_omml, omml_to_latex,
    };
    use crate::tree::NodeIdAllocator;

    let mut alloc = NodeIdAllocator::from_part(
        pkg_from_doc_xml(&format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#
        ))
        .main_part(),
    );

    let constructs = [
        r"\frac{a}{b}",
        r"\dfrac{x+1}{y-1}",
        r"\tfrac{1}{2}",
        r"\binom{n}{k}",
        r"\sqrt{x}",
        r"\sqrt[3]{x}",
        r"x^2 + x_i + x_i^2 + {}_a^b X",
        r"\int_0^\infty f(x) dx + \sum_{i=1}^n i^2",
        r"\prod_{k=1}^m a_k + \coprod_{j} b_j + \iint D + \iiint V + \oint C + \bigcup_i A_i + \bigcap_i B_i",
        r"\left( \frac{a}{b} \right) + \left[ x \right] + \left\{ y \right\} + \left| z \right| + \left. w \right.",
        r"\begin{matrix} 1 & 2 \\ 3 & 4 \end{matrix}",
        r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}",
        r"\begin{bmatrix} 1 & 0 \\ 0 & 1 \end{bmatrix} + \begin{Bmatrix} x \\ y \end{Bmatrix} + \begin{vmatrix} a & b \\ c & d \end{vmatrix} + \begin{Vmatrix} u \\ v \end{Vmatrix}",
        r"\begin{cases} x^2 & x \geq 0 \\ -x & x < 0 \end{cases}",
        r"\begin{aligned} a &= b + c \\ d &= e \end{aligned}",
        r"\hat{x} + \tilde{y} + \bar{z} + \vec{v} + \dot{q} + \ddot{q} + \overline{ab} + \underline{cd} + \overbrace{x+y}^{n} + \underbrace{a+b}_{k}",
        r"\sin(x) + \cos(x) + \tan(x) + \cot(x) + \sec(x) + \csc(x) + \log(x) + \ln(x) + \exp(x) + \lim_{x \to 0} x + \max(a,b) + \min(a,b) + \sup S + \inf S + \det(A) + \gcd(a,b)",
        r"\text{where } x \in \mathbb{R} \text{ and } \mathcal{L}(\mathbf{v}) = \mathrm{d} \mathit{f}",
        r"\alpha + \beta + \gamma + \delta + \epsilon + \zeta + \eta + \theta + \iota + \kappa + \lambda + \mu + \nu + \xi + \pi + \rho + \sigma + \tau + \upsilon + \phi + \chi + \psi + \omega + \Gamma + \Delta + \Theta + \Lambda + \Xi + \Pi + \Sigma + \Upsilon + \Phi + \Psi + \Omega",
        r"a \pm b \mp c \times d \div e \cdot f \leq g \geq h \neq i \approx j \equiv k \sim l \subset m \subseteq n \in \mathbb{R} \notin \emptyset \forall \exists \nabla \partial \infty \to \mapsto \Rightarrow \Leftrightarrow",
    ];

    for (idx, src) in constructs.iter().enumerate() {
        let display = idx % 2 == 1;
        let omml = latex_to_omml(src, display, &mut alloc)
            .unwrap_or_else(|e| panic!("failed to parse `{src}`: {e:?}"));
        assert_eq!(omml.namespace, XmlNamespace::Omml);
        assert_eq!(
            omml.local_name.as_ref(),
            if display { "oMathPara" } else { "oMath" }
        );
        let round_trip = omml_to_latex(&omml);
        assert!(
            !round_trip.trim().is_empty(),
            "empty round-trip for `{src}`"
        );
        let reparsed = latex_to_omml(&round_trip, display, &mut alloc)
            .unwrap_or_else(|e| panic!("failed to re-parse `{round_trip}` from `{src}`: {e:?}"));
        assert_eq!(
            omml_to_latex(&reparsed),
            round_trip,
            "idempotent LaTeX round-trip failed for `{src}`"
        );
    }

    let binom_omml = latex_to_omml(r"\binom{n}{k}", false, &mut alloc).expect("binom");
    assert!(has_element_named(&binom_omml, XmlNamespace::Omml, "d"));
    assert!(has_element_named(&binom_omml, XmlNamespace::Omml, "f"));
    assert_eq!(omml_to_latex(&binom_omml), r"\binom{n}{k}");

    assert_eq!(MAX_LATEX_LEN, 4_096);
    assert_eq!(MAX_LATEX_DEPTH, 32);
    assert_eq!(MAX_LATEX_NODES, 1_024);

    let too_long = "x".repeat(MAX_LATEX_LEN + 1);
    let err_len: LatexError = latex_to_omml(&too_long, false, &mut alloc).unwrap_err();
    assert!(!err_len.message.is_empty());

    let too_deep = format!("{}x{}", "{".repeat(35), "}".repeat(35));
    assert!(latex_to_omml(&too_deep, false, &mut alloc).is_err());

    let too_many_nodes = "{a}".repeat(MAX_LATEX_NODES + 20);
    assert!(latex_to_omml(&too_many_nodes, false, &mut alloc).is_err());

    assert!(latex_to_omml(r"\begin{matrix} a & b", false, &mut alloc).is_err());
    assert!(latex_to_omml(r"\frac{a}{", false, &mut alloc).is_err());
    assert!(latex_to_omml(r"\left( a + b", false, &mut alloc).is_err());
}

fn pkg_with_protection_mode(doc_xml: &str, edit_mode: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="{edit_mode}" w:enforcement="1"/></w:settings>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn assert_update_equation_protections() {
    let sdt_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr>
                        <w:sdtContent><w:p><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></w:p></w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let mut sdt_store = TreeDocumentStore::new(pkg_from_doc_xml(&sdt_doc));
    let locked_eq_id = sdt_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[1]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        sdt_store.transact([TreeDocOp::UpdateEquation {
            equation_id: locked_eq_id,
            equation: EquationInput::Latex {
                source: "y".to_owned(),
                display: false,
            },
        }]),
        Err(StoreRejection::ContentControlLocked)
    ));

    let prot_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
                <w:body>
                    <w:p><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></w:p>
                    <w:p><w:pPr><w:sectPr/></w:pPr></w:p>
                    <w:p><m:oMath><m:r><m:t>y</m:t></m:r></m:oMath></w:p>
                    <w:sectPr><w:formProt w:val="0"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let mut forms_store = TreeDocumentStore::new(pkg_with_protection_mode(&prot_doc, "forms"));
    let body = forms_store.package().main_part().root.children[0]
        .as_element()
        .unwrap();
    let sec1_eq = body.children[0].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .id;
    let sec2_eq = body.children[2].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        forms_store.transact([TreeDocOp::UpdateEquation {
            equation_id: sec1_eq,
            equation: EquationInput::Latex {
                source: "z".to_owned(),
                display: false,
            },
        }]),
        Err(StoreRejection::DocumentProtected)
    ));
    forms_store
        .transact([TreeDocOp::UpdateEquation {
            equation_id: sec2_eq,
            equation: EquationInput::Latex {
                source: "z^2".to_owned(),
                display: false,
            },
        }])
        .expect("UpdateEquation allowed in unprotected section under Forms");

    let mut ro_store = TreeDocumentStore::new(pkg_with_protection_mode(&prot_doc, "readOnly"));
    let ro_eq = ro_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        ro_store.transact([TreeDocOp::UpdateEquation {
            equation_id: ro_eq,
            equation: EquationInput::Latex {
                source: "w".to_owned(),
                display: false,
            },
        }]),
        Err(StoreRejection::DocumentProtected)
    ));

    let mut tc_store =
        TreeDocumentStore::new(pkg_with_protection_mode(&prot_doc, "trackedChanges"));
    let tc_eq = tc_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        tc_store.transact([TreeDocOp::UpdateEquation {
            equation_id: tc_eq,
            equation: EquationInput::Latex {
                source: "w".to_owned(),
                display: false,
            },
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    ));
}

fn assert_inner_omath_promotion_update() {
    use crate::latex_omml::omml_to_latex;
    use crate::store::TransactionOptions;
    use crate::tree::validate_part;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
                <w:body>
                    <w:p><m:oMathPara><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></m:oMathPara></w:p>
                </w:body>
            </w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.index().paragraphs()[0];
    let p_el = find_element_in_part(store.package().main_part(), p0).expect("p0");
    let para_eq = p_el.children[0].as_element().expect("oMathPara");
    let inner_eq = para_eq.children[0].as_element().expect("inner oMath");
    assert_eq!(para_eq.local_name.as_ref(), "oMathPara");
    assert_eq!(inner_eq.local_name.as_ref(), "oMath");
    let para_eq_id = para_eq.id;
    let inner_id = inner_eq.id;

    let res = store
        .transact_with(TransactionOptions::interactive(), |tx| {
            tx.apply(&TreeDocOp::UpdateEquation {
                equation_id: inner_id,
                equation: EquationInput::Latex {
                    source: r"\frac{1}{2}".to_owned(),
                    display: true,
                },
            })
        })
        .expect("promote inner oMath");
    assert!(res.dirty_nodes.contains(&para_eq_id));
    assert!(res.deleted_nodes.contains(&inner_id));
    assert!(find_element_in_part(store.package().main_part(), inner_id).is_none());

    let surviving =
        find_element_in_part(store.package().main_part(), para_eq_id).expect("oMathPara");
    assert_eq!(surviving.local_name.as_ref(), "oMathPara");
    assert_eq!(omml_to_latex(surviving), r"\frac{1}{2}");
    validate_part(store.package().main_part()).expect("valid after promotion");
    assert_d9_parity(store.package());

    store.undo().expect("undo promotion");
    assert!(find_element_in_part(store.package().main_part(), inner_id).is_some());

    store.redo().expect("redo promotion");
    assert!(find_element_in_part(store.package().main_part(), inner_id).is_none());
    let redone =
        find_element_in_part(store.package().main_part(), para_eq_id).expect("redone oMathPara");
    assert_eq!(omml_to_latex(redone), r"\frac{1}{2}");
}

mod field_ops_allow;
mod index_persists_escaped;
mod table_formula_evaluates;
mod zotero_fields;
