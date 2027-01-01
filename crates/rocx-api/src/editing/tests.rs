use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_commands::{CommandError, PathSandbox};
use rocx_contracts::ResourceLimits;
use rocx_io::FormatId;
use rocx_store::{OoxmlPackage, validate_package_invariants};

use crate::{
    ApiConfig, ApiError, ConvertFormat, DocxClient, ParagraphAlign, ParagraphQueryOptions,
    ProofCategory, ProofSeverity, ReplaceParams, SetSelectionParams, TextQueryOptions,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_api_editing_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn typed_editing_formatting_styles_tables_proofing_and_save_round_trip() {
    verify_convert_format_helpers();

    let temp = TempDirGuard::new("round_trip");
    let allowed_dir = temp.path().join("allowed");
    let outside_dir = temp.path().join("outside");
    std::fs::create_dir_all(&allowed_dir).expect("create allowed");
    std::fs::create_dir_all(&outside_dir).expect("create outside");

    let config = ApiConfig {
        sandbox: PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir.clone()]),
        ..ApiConfig::default()
    };
    let mut client = DocxClient::open_from_template(None, config).expect("normal doc");

    verify_styles_and_formatting(&mut client);
    verify_replace_undo_redo_and_proofing(&mut client);
    verify_breaks_links_tables_and_save_sandbox(&mut client, &allowed_dir, &outside_dir);
}

fn verify_convert_format_helpers() {
    assert_eq!(
        ConvertFormat::from_extension("docx"),
        Some(ConvertFormat::Docx)
    );
    assert_eq!(
        ConvertFormat::from_extension(".MD"),
        Some(ConvertFormat::Markdown)
    );
    assert_eq!(
        ConvertFormat::from_path(Path::new("out.pdf")),
        Some(ConvertFormat::Pdf)
    );
    assert_eq!(ConvertFormat::from_extension("exe"), None);
    assert_eq!(
        ConvertFormat::from_extension(".ODT"),
        Some(ConvertFormat::Odt)
    );
    assert_eq!(ConvertFormat::Markdown.to_format_id(), FormatId::Markdown);
    assert_eq!(ConvertFormat::Odt.to_format_id(), FormatId::Odt);
    assert_eq!(ConvertFormat::Odt.as_str(), "odt");
    assert_eq!(ConvertFormat::Pdf.as_str(), "pdf");
}

fn verify_styles_and_formatting(client: &mut DocxClient) {
    let styles = client.list_styles().expect("list_styles");
    assert!(styles.iter().any(|s| s.style_id == "Normal"));
    assert!(styles.iter().any(|s| s.style_id == "Heading1"));

    client.insert_text("Report TitleX").expect("insert title");
    client.delete_backward().expect("delete trailing X");
    client.apply_style("Heading1").expect("apply Heading1");
    client
        .set_alignment(ParagraphAlign::Center)
        .expect("center align");
    client
        .set_alignment(ParagraphAlign::Justify)
        .expect("justify align");
    client.split_paragraph().expect("split paragraph");
    client.apply_style("Normal").expect("apply Normal");

    client
        .insert_text("ZBody alpha alpha hte word")
        .expect("insert body");
    client
        .set_selection(SetSelectionParams::at_paragraph(1, 0))
        .expect("caret at start");
    client.delete_forward().expect("delete leading Z");

    client
        .set_selection(SetSelectionParams::range_in_paragraph(1, 0, 4))
        .expect("select Body");
    client.set_bold(Some(true)).expect("set_bold");
    client.set_italic(Some(true)).expect("set_italic");
    client.set_underline(Some(true)).expect("set_underline");
    client.set_font_family("Calibri").expect("set_font_family");
    client.set_font_size(14.0).expect("set_font_size");
    client.set_text_color("#1A2B3C").expect("set_text_color");

    let nan_err = client
        .set_font_size(f64::NAN)
        .expect_err("NaN font size must reject");
    assert!(matches!(nan_err, ApiError::InvalidArgument(_)));

    let paras = client
        .get_paragraphs(ParagraphQueryOptions {
            include_runs: true,
            ..ParagraphQueryOptions::default()
        })
        .expect("get_paragraphs");
    assert_eq!(paras.paragraphs[0].text, "Report Title");
    assert_eq!(paras.paragraphs[0].heading_level, Some(1));
    let body_run = &paras.paragraphs[1].runs.as_ref().expect("runs")[0];
    assert!(body_run.bold);
    assert!(body_run.italic);
    assert!(body_run.underline);
    assert_eq!(body_run.font_family.as_deref(), Some("Calibri"));
    assert!((body_run.font_size_pt - 14.0).abs() < 0.01);
    assert_eq!(body_run.color.as_deref(), Some("1A2B3C"));

    let toggled_bold = client.set_bold(None).expect("toggle bold off");
    assert_eq!(toggled_bold.data["active"], false);
    let toggled_italic = client.set_italic(None).expect("toggle italic off");
    assert_eq!(toggled_italic.data["active"], false);
    let toggled_underline = client.set_underline(None).expect("toggle underline off");
    assert_eq!(toggled_underline.data["active"], false);

    let bad_style = client
        .apply_style("MissingStyleId")
        .expect_err("unknown style must fail");
    assert!(matches!(
        bad_style,
        ApiError::Command(CommandError::BadRequest(_))
    ));
    client
        .set_alignment(ParagraphAlign::Left)
        .expect("left align");
    client
        .set_alignment(ParagraphAlign::Right)
        .expect("right align");
}

fn verify_replace_undo_redo_and_proofing(client: &mut DocxClient) {
    let miss_rep = client
        .replace(&ReplaceParams::new("never_matches", "x"))
        .expect("replace miss");
    assert!(!miss_rep.changed);

    let rep = client
        .replace(&ReplaceParams::new("word", "term"))
        .expect("replace one");
    assert!(rep.changed);
    let rep_all = client
        .replace_all(&ReplaceParams::new("alpha", "beta"))
        .expect("replace_all");
    assert!(rep_all.changed);
    let after_replace = client
        .get_text(TextQueryOptions::default())
        .expect("text after replace");
    assert!(after_replace.text.contains("Body beta beta hte term"));

    let undone = client.undo().expect("undo replace_all");
    assert!(undone.changed);
    let after_undo = client
        .get_text(TextQueryOptions::default())
        .expect("text after undo");
    assert!(after_undo.text.contains("Body alpha alpha hte term"));

    let redone = client.redo().expect("redo replace_all");
    assert!(redone.changed);
    let after_redo = client
        .get_text(TextQueryOptions::default())
        .expect("text after redo");
    assert!(after_redo.text.contains("Body beta beta hte term"));

    let issues = client.check_spelling().expect("check_spelling");
    assert!(issues.iter().any(|i| {
        i.category == ProofCategory::Spelling
            && i.severity == ProofSeverity::Error
            && i.suggestions.iter().any(|s| s == "the")
    }));
}

fn verify_breaks_links_tables_and_save_sandbox(
    client: &mut DocxClient,
    allowed_dir: &Path,
    outside_dir: &Path,
) {
    client
        .set_selection(SetSelectionParams::at_paragraph(1, 23))
        .expect("caret at end of body");
    client.insert_page_break().expect("insert_page_break");
    client
        .insert_hyperlink("https://example.org", Some("Example"))
        .expect("insert_hyperlink");
    client
        .set_selection(SetSelectionParams::range_in_paragraph(1, 0, 4))
        .expect("select Body for range hyperlink");
    client
        .insert_hyperlink("https://example.org/body", None)
        .expect("wrap selection in hyperlink");
    let bad_link = client
        .insert_hyperlink("javascript:alert(1)", Some("Evil"))
        .expect_err("javascript url must be rejected");
    assert!(matches!(
        bad_link,
        ApiError::Command(CommandError::Rejected(_))
    ));

    client.insert_table(2, 3).expect("insert_table");
    client.select_all().expect("select_all");
    assert!(!client.get_selection().expect("sel").is_collapsed);

    let untitled_err = client
        .save()
        .expect_err("untitled save must require save_as");
    assert!(matches!(
        untitled_err,
        ApiError::Command(CommandError::Rejected(_))
    ));

    let outside_docx = outside_dir.join("escape.docx");
    let escape_save = client
        .save_as(&outside_docx)
        .expect_err("sandbox must block outside save_as");
    assert!(matches!(
        escape_save,
        ApiError::Command(CommandError::SandboxViolation(_))
    ));
    let escape_export = client
        .export_file(
            &outside_dir.join("escape.md"),
            Some(ConvertFormat::Markdown),
        )
        .expect_err("sandbox must block outside export");
    assert!(matches!(
        escape_export,
        ApiError::Command(CommandError::SandboxViolation(_))
    ));

    let saved_docx = allowed_dir.join("out.docx");
    let written_path = client.save_as(&saved_docx).expect("save_as");
    assert!(written_path.exists());
    let saved_again = client.save().expect("save after save_as");
    assert_eq!(saved_again, written_path);

    let md_report = client
        .export_file(&allowed_dir.join("out.md"), None)
        .expect("export md");
    assert!(md_report.bytes > 0);
    assert!(md_report.path.exists());

    let odt_report = client
        .export_file(&allowed_dir.join("out.odt"), Some(ConvertFormat::Odt))
        .expect("export odt");
    assert!(odt_report.bytes > 0);
    assert!(odt_report.path.exists());

    let pdf_report = client
        .export_file(&allowed_dir.join("out.pdf"), Some(ConvertFormat::Pdf))
        .expect("export pdf");
    assert!(pdf_report.bytes > 0);
    assert!(pdf_report.path.exists());

    let mut odt_sync = DocxClient::new_blank(ApiConfig {
        sandbox: PathSandbox::confined(
            vec![allowed_dir.to_path_buf()],
            vec![allowed_dir.to_path_buf()],
        ),
        ..ApiConfig::default()
    })
    .expect("odt sync client");
    odt_sync.insert_text("Equation ").expect("insert");
    odt_sync
        .execute_json(
            "insert.equation",
            serde_json::json!({ "linearText": "a+b=c" }),
        )
        .expect("insert equation");
    let lossy_odt_path = allowed_dir.join("lossy_sync.odt");
    let save_rep = odt_sync
        .save_as_with_report(&lossy_odt_path)
        .expect("save_as_with_report odt");
    assert!(save_rep.synced_from_odt);
    assert!(!save_rep.synced_from_markdown);
    assert!(
        save_rep
            .stripped_categories
            .iter()
            .any(|c| c == "mathEquations")
    );
    let clean_rep = odt_sync.save_with_report().expect("clean save_with_report");
    assert!(!clean_rep.synced_from_odt);
    assert!(clean_rep.stripped_categories.is_empty());

    let disk_bytes = std::fs::read(&written_path).expect("read saved docx");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&disk_bytes, &ResourceLimits::DEFAULT).expect("parse saved");
    validate_package_invariants(&pkg).expect("valid package invariants");
}

#[test]
fn m19_api_client_proofing_hyphenation_and_thesaurus_facades() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::{
        CommandId, HyphenationAcrossPageRule, HyphenationSettings, LanguageToolConfig,
        ProofRuleConfig, WordSpacingControl,
    };

    let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank client");
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");

    let api_dicts = client.list_dictionaries().expect("list_dictionaries");
    let cmd_dicts = session
        .execute_command(CommandRequest::new(
            CommandId::new("proof.listDictionaries").unwrap(),
            serde_json::json!({}),
        ))
        .expect("session listDictionaries");
    assert_eq!(api_dicts.len(), 26);
    assert_eq!(
        serde_json::to_value(&api_dicts).unwrap(),
        cmd_dicts.data["packs"]
    );

    let gc_api = client.get_grammar_config().expect("get_grammar_config");
    let gc_cmd = session
        .execute_command(CommandRequest::new(
            CommandId::new("proof.getGrammarConfig").unwrap(),
            serde_json::json!({}),
        ))
        .expect("session getGrammarConfig");
    assert_eq!(gc_api.rules.len(), 14);
    assert_eq!(
        serde_json::to_value(&gc_api.config).unwrap(),
        gc_cmd.data["config"]
    );
    assert_eq!(
        serde_json::to_value(&gc_api.language_tool).unwrap(),
        gc_cmd.data["languageTool"]
    );

    let mut next_rule_cfg = ProofRuleConfig {
        check_style: false,
        ..gc_api.config
    };
    next_rule_cfg
        .disabled_rules
        .insert("grammar.article_an".to_owned());
    let lt_cfg = LanguageToolConfig {
        enabled: false,
        timeout_ms: 1_500,
        ..LanguageToolConfig::default()
    };
    client
        .set_grammar_config(&next_rule_cfg, Some(&lt_cfg))
        .expect("set_grammar_config");
    let gc_after = client
        .get_grammar_config()
        .expect("get_grammar_config after");
    assert_eq!(gc_after.config, next_rule_cfg);
    assert_eq!(gc_after.language_tool, lt_cfg);

    let hyph0 = client.get_hyphenation().expect("get_hyphenation");
    assert_eq!(hyph0, HyphenationSettings::default());
    let custom_hyph = HyphenationSettings {
        auto_hyphenation: true,
        hyphenate_caps: false,
        hyphenation_zone_twips: 420,
        consecutive_hyphen_limit: 3,
        min_word_length: 6,
        min_leading_chars: 3,
        min_trailing_chars: 2,
        across_page_rule: HyphenationAcrossPageRule::MoveLine,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 75,
            desired_pct: 100,
            max_pct: 145,
        },
    };
    client
        .set_hyphenation(&custom_hyph)
        .expect("set_hyphenation");
    assert_eq!(
        client.get_hyphenation().expect("get_hyphenation after"),
        custom_hyph
    );

    client.insert_text("Happy day").expect("insert_text");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Happy day" }),
        ))
        .expect("session insertText");
    client
        .set_selection(SetSelectionParams::at_paragraph(0, 2))
        .expect("caret on Happy");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            serde_json::json!({ "paragraphIndex": 0, "anchorOffset": 2 }),
        ))
        .expect("session caret on Happy");

    let api_th = client
        .thesaurus_lookup(None, None)
        .expect("thesaurus_lookup")
        .expect("Happy entry present");
    let cmd_th = session
        .execute_command(CommandRequest::new(
            CommandId::new("proof.thesaurusLookup").unwrap(),
            serde_json::json!({}),
        ))
        .expect("session thesaurusLookup");
    assert_eq!(serde_json::to_value(&api_th).unwrap(), cmd_th.data["entry"]);

    let syn = api_th.senses[0].synonyms[0].clone();
    client
        .replace_with_synonym(&syn.to_lowercase(), None)
        .expect("replace_with_synonym");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("proof.replaceWithSynonym").unwrap(),
            serde_json::json!({ "synonym": syn.to_lowercase() }),
        ))
        .expect("session replaceWithSynonym");
    let text_api = client.get_text(TextQueryOptions::default()).unwrap().text;
    let text_cmd = session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.getText").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap()
        .data["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(text_api, text_cmd);
    assert!(text_api.starts_with(&syn));

    let bad_hyph = HyphenationSettings {
        hyphenation_zone_twips: 99_999,
        ..HyphenationSettings::default()
    };
    assert!(matches!(
        client.set_hyphenation(&bad_hyph),
        Err(ApiError::InvalidArgument(_))
    ));
    assert!(
        client
            .thesaurus_lookup(Some("zzzznotaword"), Some("en-US"))
            .expect("missing word returns None")
            .is_none()
    );
    let fast = client
        .thesaurus_lookup(Some("fast"), Some("en-US"))
        .expect("explicit lookup")
        .expect("fast entry");
    assert!(!fast.senses.is_empty());
    let first_pid = client
        .get_paragraphs(ParagraphQueryOptions::default())
        .unwrap()
        .paragraphs[0]
        .node_id;
    let syn_len = syn.encode_utf16().count() as u32;
    client
        .replace_with_synonym("joyful", Some((first_pid, 0, syn_len)))
        .expect("explicit span replace_with_synonym");
    assert!(
        client
            .get_text(TextQueryOptions::default())
            .unwrap()
            .text
            .starts_with("Joyful")
    );
}

#[test]
fn m19_api_client_compliance_facades() {
    use rocx_contracts::{ComplianceConfig, ComplianceDomain};

    let mut comp_client = DocxClient::new_blank(ApiConfig::default()).expect("blank");
    comp_client
        .insert_text("The colour--is due to the fact that it fails.")
        .expect("insert compliance text");
    let comp_report = comp_client
        .check_compliance(None, None)
        .expect("check_compliance");
    assert!(comp_report.summary.total >= 3);
    assert_eq!(
        comp_client.list_compliance_packs().expect("packs").len(),
        26
    );
    let cfg_info = comp_client
        .get_compliance_config(Some("en-US"))
        .expect("get_compliance_config");
    assert!(cfg_info.config.enabled);

    let colour = comp_report
        .issues
        .iter()
        .find(|i| i.rule_id == "compliance.en-US.orthography.colour_to_color")
        .expect("colour issue");
    comp_client
        .apply_compliance_fix(
            colour.paragraph_id,
            colour.utf16_start,
            colour.utf16_end,
            "color",
            Some("colour"),
        )
        .expect("apply_compliance_fix");
    let after_fix = comp_client.check_compliance(None, None).expect("after fix");
    assert!(!after_fix.issues.iter().any(|i| i.rule_id == colour.rule_id));

    let writing = after_fix
        .issues
        .iter()
        .find(|i| i.domain == ComplianceDomain::Writing)
        .expect("writing issue");
    comp_client
        .ignore_compliance_occurrence(
            writing.paragraph_id,
            &writing.rule_id,
            writing.occurrence_hash,
        )
        .expect("ignore occurrence");
    let after_ignore = comp_client
        .check_compliance(None, None)
        .expect("after ignore");
    assert!(
        !after_ignore
            .issues
            .iter()
            .any(|i| i.rule_id == writing.rule_id)
    );

    comp_client
        .clear_ignored_compliance_occurrences()
        .expect("clear ignored");
    let after_clear = comp_client
        .check_compliance(None, None)
        .expect("after clear");
    assert!(
        after_clear
            .issues
            .iter()
            .any(|i| i.rule_id == writing.rule_id)
    );

    let mut next_cfg = cfg_info.config.clone();
    next_cfg.check_layout = false;
    next_cfg.check_structure = false;
    next_cfg
        .enabled_packs
        .insert("abnt.academic-2023".to_owned());
    comp_client
        .set_compliance_config(&next_cfg)
        .expect("set extended compliance config");
    let updated_cfg = comp_client
        .get_compliance_config(None)
        .expect("updated config");
    assert!(!updated_cfg.config.check_layout);
    assert!(!updated_cfg.config.check_structure);
    assert!(
        updated_cfg
            .config
            .enabled_packs
            .contains("abnt.academic-2023")
    );

    let exported = comp_client
        .export_compliance_pack("abnt.academic-2023", None)
        .expect("export_compliance_pack");
    assert_eq!(exported.data["packId"], "abnt.academic-2023");
    let exported_json = exported.data["json"].as_str().expect("exported json");
    let validated = comp_client
        .validate_compliance_pack_json(exported_json, None, None)
        .expect("validate_compliance_pack_json");
    assert_eq!(validated.data["valid"], true);

    let mut next_comp_cfg = cfg_info.config.clone();
    next_comp_cfg.check_writing = false;
    comp_client
        .set_compliance_config(&next_comp_cfg)
        .expect("set_compliance_config");
    let after_disable_writing = comp_client
        .check_compliance(None, None)
        .expect("after disable writing");
    assert!(
        !after_disable_writing
            .issues
            .iter()
            .any(|i| i.domain == ComplianceDomain::Writing)
    );
    comp_client
        .set_compliance_config(&ComplianceConfig::default())
        .expect("restore compliance config");
}
