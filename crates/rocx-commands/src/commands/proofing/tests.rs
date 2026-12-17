use rocx_contracts::CommandId;
use rocx_layout::CaretPosition;
use rocx_store::{OoxmlPackage, StoryScope, project_final_paragraph_text};
use serde_json::json;

use crate::commands::{CommandOutcome, CommandRequest};
use crate::error::CommandError;
use crate::selection::DocumentSelection;
use crate::session::{EditorSession, SessionConfig};

fn exec(
    s: &mut EditorSession,
    name: &str,
    params: serde_json::Value,
) -> Result<CommandOutcome, CommandError> {
    s.execute_command(CommandRequest::new(CommandId::new(name).unwrap(), params))
}

fn verify_dictionaries_and_custom_words(
    s: &mut EditorSession,
    allowed_dir: &std::path::Path,
    outside_dir: &std::path::Path,
) {
    let sv_aff_allowed = allowed_dir.join("sv-SE.aff");
    let sv_dic_allowed = allowed_dir.join("sv-SE.dic");
    std::fs::write(&sv_aff_allowed, "SET UTF-8\n").expect("write allowed aff");
    std::fs::write(&sv_dic_allowed, "1\nhej\n").expect("write allowed dic");
    let sv_aff_outside = outside_dir.join("sv-SE.aff");
    let sv_dic_outside = outside_dir.join("sv-SE.dic");
    std::fs::write(&sv_aff_outside, "SET UTF-8\n").expect("write outside aff");
    std::fs::write(&sv_dic_outside, "1\nhej\n").expect("write outside dic");

    let dicts = exec(s, "proof.listDictionaries", json!({})).expect("proof.listDictionaries");
    let packs = dicts.data["packs"].as_array().expect("packs array");
    assert_eq!(packs.len(), 26);
    let en_us = packs
        .iter()
        .find(|p| p["language"] == "en-US")
        .expect("en-US pack");
    assert_eq!(en_us["has_hyphenation"], true);
    assert_eq!(en_us["has_thesaurus"], true);

    let outside_err = exec(
        s,
        "proof.installDictionary",
        json!({
            "language": "sv-SE",
            "affPath": sv_aff_outside,
            "dicPath": sv_dic_outside
        }),
    )
    .expect_err("outside sandbox path must fail");
    assert!(matches!(outside_err, CommandError::SandboxViolation(_)));

    assert!(
        exec(
            s,
            "proof.installDictionary",
            json!({
                "language": "sv-SE",
                "affPath": sv_aff_allowed,
                "dicText": "1\nhej\n"
            })
        )
        .is_err()
    );

    exec(
        s,
        "proof.installDictionary",
        json!({
            "language": "sv-SE",
            "affPath": sv_aff_allowed,
            "dicPath": sv_dic_allowed
        }),
    )
    .expect("confined installDictionary via paths");
    let packs_after = exec(s, "proof.listDictionaries", json!({})).unwrap();
    assert!(
        packs_after.data["packs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["language"] == "sv-SE" && p["source"] == "User")
    );

    let rm_sv = exec(s, "proof.removeDictionary", json!({ "language": "sv-SE" }))
        .expect("remove user pack");
    assert_eq!(rm_sv.data["removed"], true);
    assert!(exec(s, "proof.removeDictionary", json!({ "language": "en-US" })).is_err());

    exec(
        s,
        "proof.installDictionary",
        json!({
            "language": "da-DK",
            "affText": "SET UTF-8\n",
            "dicText": "1\ntak\n"
        }),
    )
    .expect("installDictionary via bounded text");
    assert_eq!(
        exec(s, "proof.removeDictionary", json!({ "language": "da-DK" }))
            .unwrap()
            .data["removed"],
        true
    );

    exec(s, "proof.addCustomWord", json!({ "word": "RocxCustom" })).unwrap();
    let cw = exec(s, "proof.listCustomWords", json!({})).unwrap();
    assert_eq!(cw.data["words"], json!(["rocxcustom"]));
    let rm_cw = exec(s, "proof.removeCustomWord", json!({ "word": "RocxCustom" }))
        .expect("removeCustomWord");
    assert_eq!(rm_cw.data["removed"], true);
    let cw2 = exec(s, "proof.listCustomWords", json!({})).unwrap();
    assert_eq!(cw2.data["words"], json!([]));
}

fn verify_grammar_and_languagetool(s: &mut EditorSession) {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let gc = exec(s, "proof.getGrammarConfig", json!({})).expect("getGrammarConfig");
    assert_eq!(gc.data["rules"].as_array().unwrap().len(), 14);
    assert_eq!(gc.data["config"]["check_spelling"], true);
    assert_eq!(gc.data["languageTool"]["enabled"], false);

    assert!(
        exec(
            s,
            "proof.setGrammarConfig",
            json!({
                "languageTool": {
                    "enabled": true,
                    "endpoint": "http://169.254.169.254/v2/check",
                    "allowRemote": false
                }
            })
        )
        .is_err()
    );

    exec(s, "edit.insertText", json!({ "text": "The the Quick car" })).unwrap();
    let pid = s.store().body().index().paragraphs()[0];
    let spans_before = exec(s, "proof.checkDocument", json!({})).unwrap();
    assert!(
        spans_before.data["spans"]
            .as_array()
            .unwrap()
            .iter()
            .any(|sp| sp["code"] == "grammar.repeated_word")
    );

    exec(
        s,
        "proof.ignoreRule",
        json!({ "ruleId": "grammar.repeated_word" }),
    )
    .expect("ignoreRule");
    let spans_ignored = exec(s, "proof.checkDocument", json!({})).unwrap();
    assert!(
        !spans_ignored.data["spans"]
            .as_array()
            .unwrap()
            .iter()
            .any(|sp| sp["code"] == "grammar.repeated_word")
    );

    exec(
        s,
        "proof.setGrammarConfig",
        json!({
            "checkStyle": false,
            "disabledRules": ["grammar.mixed_case_word"]
        }),
    )
    .expect("setGrammarConfig");
    let gc2 = exec(s, "proof.getGrammarConfig", json!({})).unwrap();
    assert_eq!(gc2.data["config"]["check_style"], false);
    assert_eq!(
        gc2.data["config"]["disabled_rules"],
        json!(["grammar.mixed_case_word"])
    );

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LT");
    let port = listener.local_addr().unwrap().port();
    let server_thread = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = r#"{"matches":[{"message":"LT demo","offset":0,"length":3,"replacements":[{"value":"A"}],"rule":{"id":"LT_DEMO","issueType":"grammar"}}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    exec(
        s,
        "proof.setGrammarConfig",
        json!({
            "languageTool": {
                "enabled": true,
                "endpoint": format!("http://127.0.0.1:{port}/v2/check"),
                "allowRemote": false,
                "timeoutMs": 2000
            }
        }),
    )
    .expect("enable mock LT");
    let lt_res = exec(
        s,
        "proof.checkLanguageTool",
        json!({ "paragraphId": pid.0 }),
    )
    .expect("checkLanguageTool");
    let _ = server_thread.join();
    assert_eq!(lt_res.data["matchCount"], 1);
    let doc_with_lt = exec(s, "proof.checkDocument", json!({})).unwrap();
    assert!(
        doc_with_lt.data["spans"]
            .as_array()
            .unwrap()
            .iter()
            .any(|sp| sp["code"] == "languagetool.LT_DEMO")
    );

    exec(
        s,
        "proof.setGrammarConfig",
        json!({
            "languageTool": {
                "enabled": true,
                "endpoint": format!("http://127.0.0.1:{port}/v2/check"),
                "timeoutMs": 200
            }
        }),
    )
    .unwrap();
    let lt_offline =
        exec(s, "proof.checkLanguageTool", json!({})).expect("offline LT degrades gracefully");
    assert!(lt_offline.data["degradedReason"].is_string());
}

fn verify_hyphenation_and_suppress_auto_hyphens(s: &mut EditorSession) {
    use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings};
    use rocx_store::serialize_ooxml_part;

    let hyph0: HyphenationSettings = serde_json::from_value(
        exec(s, "proof.getHyphenation", json!({}))
            .expect("getHyphenation")
            .data,
    )
    .expect("deserialize HyphenationSettings");
    assert!(!hyph0.auto_hyphenation);

    exec(
        s,
        "proof.setHyphenation",
        json!({
            "autoHyphenation": true,
            "hyphenateCaps": false,
            "hyphenationZoneTwips": 480,
            "consecutiveHyphenLimit": 2,
            "minWordLength": 6,
            "minLeadingChars": 3,
            "minTrailingChars": 2,
            "acrossPageRule": "moveWord",
            "wordSpacing": {
                "enabled": true,
                "minPct": 75,
                "desiredPct": 100,
                "maxPct": 140
            }
        }),
    )
    .expect("setHyphenation");
    let hyph1: HyphenationSettings =
        serde_json::from_value(exec(s, "proof.getHyphenation", json!({})).unwrap().data).unwrap();
    assert!(hyph1.auto_hyphenation);
    assert!(!hyph1.hyphenate_caps);
    assert_eq!(hyph1.across_page_rule, HyphenationAcrossPageRule::MoveWord);
    assert!(hyph1.word_spacing.enabled);
    assert_eq!(hyph1.word_spacing.min_pct, 75);

    exec(
        s,
        "paragraph.suppressAutoHyphens",
        json!({ "suppress": true }),
    )
    .expect("suppressAutoHyphens true");
    let xml1 = String::from_utf8(serialize_ooxml_part(s.package().main_part()).unwrap()).unwrap();
    assert!(xml1.contains("<w:suppressAutoHyphens/>"));

    exec(
        s,
        "paragraph.format",
        json!({ "suppressAutoHyphens": false }),
    )
    .expect("paragraph.format suppressAutoHyphens false");
    let xml2 = String::from_utf8(serialize_ooxml_part(s.package().main_part()).unwrap()).unwrap();
    assert!(!xml2.contains("<w:suppressAutoHyphens/>"));
}

fn verify_thesaurus_and_protection(s: &mut EditorSession) {
    use rocx_store::serialize_ooxml_part;

    let pid = s.store().body().index().paragraphs()[0];
    let part_id = s.package().main_part_id().clone();
    exec(s, "edit.selectAll", json!({})).unwrap();
    exec(s, "edit.insertText", json!({ "text": "Happy world" })).unwrap();
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: pid,
            utf16_offset: 2,
        },
    ))
    .unwrap();

    let th = exec(s, "proof.thesaurusLookup", json!({})).expect("thesaurusLookup at caret");
    assert_eq!(th.data["found"], true);
    let first_syn = th.data["entry"]["senses"][0]["synonyms"][0]
        .as_str()
        .expect("synonym string")
        .to_owned();

    exec(
        s,
        "proof.replaceWithSynonym",
        json!({ "synonym": first_syn.to_lowercase() }),
    )
    .expect("replaceWithSynonym preserves Title casing");
    let text_replaced = {
        let para = rocx_store::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
        project_final_paragraph_text(para)
    };
    assert!(text_replaced.starts_with(&first_syn));

    exec(s, "edit.undo", json!({})).expect("undo replaceWithSynonym");
    let text_undone = {
        let para = rocx_store::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
        project_final_paragraph_text(para)
    };
    assert_eq!(text_undone, "Happy world");
    exec(s, "edit.redo", json!({})).expect("redo replaceWithSynonym");

    exec(s, "review.toggleTrackChanges", json!({ "enabled": true })).unwrap();
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id,
            paragraph_id: pid,
            utf16_offset: 2,
        },
    ))
    .unwrap();
    exec(s, "proof.replaceWithSynonym", json!({ "synonym": "glad" }))
        .expect("tracked replaceWithSynonym");
    let xml_tracked =
        String::from_utf8(serialize_ooxml_part(s.package().main_part()).unwrap()).unwrap();
    assert!(xml_tracked.contains("<w:del"));
    assert!(xml_tracked.contains("<w:ins"));

    exec(
        s,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    assert!(matches!(
        exec(
            s,
            "proof.setHyphenation",
            json!({ "autoHyphenation": false })
        ),
        Err(CommandError::Rejected(_))
    ));
    assert!(matches!(
        exec(
            s,
            "paragraph.suppressAutoHyphens",
            json!({ "suppress": true })
        ),
        Err(CommandError::Rejected(_))
    ));
    assert!(matches!(
        exec(
            s,
            "proof.replaceWithSynonym",
            json!({ "synonym": "joyful" })
        ),
        Err(CommandError::Rejected(_))
    ));
}

fn verify_install_grammar_and_lt_edges(
    s: &mut EditorSession,
    bad_utf8: &std::path::Path,
    ok_dic: &std::path::Path,
) {
    assert!(exec(s, "proof.listDictionaries", json!({ "extra": 1 })).is_err());
    assert!(
        exec(
            s,
            "proof.installDictionary",
            json!({ "language": "und", "affText": "SET UTF-8\n", "dicText": "1\nx\n" })
        )
        .is_err()
    );
    assert!(exec(s, "proof.installDictionary", json!({ "language": "sv-SE" })).is_err());
    assert!(
        exec(
            s,
            "proof.installDictionary",
            json!({ "language": "sv-SE", "affText": " ", "dicText": "1\nx\n" })
        )
        .is_err()
    );
    assert!(
        exec(
            s,
            "proof.installDictionary",
            json!({ "language": "sv-SE", "affPath": bad_utf8, "dicPath": ok_dic })
        )
        .is_err()
    );
    let huge = "a".repeat(rocx_proof::MAX_DICTIONARY_BYTES + 1);
    assert!(matches!(
        exec(
            s,
            "proof.installDictionary",
            json!({ "language": "sv-SE", "affText": huge, "dicText": "1\nx\n" })
        ),
        Err(CommandError::Engine(_))
    ));

    assert_eq!(
        exec(s, "proof.removeDictionary", json!({ "language": "ja-JP" }))
            .unwrap()
            .data["removed"],
        false
    );
    assert!(exec(s, "proof.removeDictionary", json!({ "language": "bad!" })).is_err());
    assert_eq!(
        exec(s, "proof.removeCustomWord", json!({ "word": "missing" }))
            .unwrap()
            .data["removed"],
        false
    );
    assert!(exec(s, "proof.removeCustomWord", json!({ "word": " " })).is_err());

    assert!(exec(s, "proof.setGrammarConfig", json!({})).is_err());
    assert!(
        exec(
            s,
            "proof.setGrammarConfig",
            json!({ "disabledRules": "notArray" })
        )
        .is_err()
    );
    assert!(
        exec(
            s,
            "proof.setGrammarConfig",
            json!({ "languageTool": { "allowRemote": true, "allow_remote": false } })
        )
        .is_err()
    );
    assert!(exec(s, "proof.ignoreRule", json!({ "ruleId": "  " })).is_err());
    assert_eq!(
        exec(
            s,
            "proof.ignoreRule",
            json!({ "ruleId": "style.wordiness" })
        )
        .unwrap()
        .data["added"],
        true
    );
    assert_eq!(
        exec(
            s,
            "proof.ignoreRule",
            json!({ "ruleId": "style.wordiness" })
        )
        .unwrap()
        .data["added"],
        false
    );

    let lt_disabled = exec(s, "proof.checkLanguageTool", json!({})).unwrap();
    assert_eq!(lt_disabled.data["enabled"], false);
    assert_eq!(lt_disabled.data["checkedParagraphs"], 0);
    exec(
        s,
        "proof.setGrammarConfig",
        json!({ "languageTool": { "enabled": true } }),
    )
    .unwrap();
    assert!(
        exec(
            s,
            "proof.checkLanguageTool",
            json!({ "paragraphId": 999_999 })
        )
        .is_err()
    );
}

fn verify_hyphenation_and_thesaurus_edges(s: &mut EditorSession) {
    assert!(exec(s, "proof.setHyphenation", json!({})).is_err());
    assert!(
        exec(
            s,
            "proof.setHyphenation",
            json!({ "acrossPageRule": "bogus" })
        )
        .is_err()
    );
    assert!(exec(s, "proof.setHyphenation", json!({ "minWordLength": 99 })).is_err());
    assert!(
        exec(
            s,
            "proof.setHyphenation",
            json!({ "wordSpacing": { "minPct": 70, "min_pct": 80 } })
        )
        .is_err()
    );

    exec(
        s,
        "proof.setHyphenation",
        json!({ "autoHyphenation": true }),
    )
    .unwrap();
    exec(s, "edit.undo", json!({})).unwrap();
    assert_eq!(
        exec(s, "proof.getHyphenation", json!({})).unwrap().data["auto_hyphenation"],
        false
    );
    exec(s, "edit.redo", json!({})).unwrap();
    assert_eq!(
        exec(s, "proof.getHyphenation", json!({})).unwrap().data["auto_hyphenation"],
        true
    );

    exec(s, "edit.insertText", json!({ "text": "   HAPPY" })).unwrap();
    let pid = s.store().body().index().paragraphs()[0];
    let part_id = s.package().main_part_id().clone();
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: pid,
            utf16_offset: 1,
        },
    ))
    .unwrap();
    assert!(exec(s, "proof.thesaurusLookup", json!({})).is_err());
    let not_found = exec(
        s,
        "proof.thesaurusLookup",
        json!({ "word": "zzzznotaword", "language": "en-US" }),
    )
    .unwrap();
    assert_eq!(not_found.data["found"], false);
    assert!(
        exec(
            s,
            "proof.thesaurusLookup",
            json!({ "word": "happy", "language": "bad!" })
        )
        .is_err()
    );

    // Caret run w:lang fallback (de-DE).
    exec(
        s,
        "proof.setRunLanguage",
        json!({ "lang": "de-DE", "paragraphId": pid.0, "start": 3, "end": 8 }),
    )
    .unwrap();
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id,
            paragraph_id: pid,
            utf16_offset: 5,
        },
    ))
    .unwrap();
    let lang_fallback = exec(s, "proof.thesaurusLookup", json!({})).unwrap();
    assert_eq!(lang_fallback.data["language"], "de-DE");

    assert!(
        exec(
            s,
            "proof.replaceWithSynonym",
            json!({ "synonym": "glad", "start": 3 })
        )
        .is_err()
    );
    assert!(
        exec(
            s,
            "proof.replaceWithSynonym",
            json!({ "synonym": "glad", "start": 5, "end": 3 })
        )
        .is_err()
    );
    exec(
        s,
        "proof.replaceWithSynonym",
        json!({ "synonym": "glad", "paragraphId": pid.0, "start": 3, "end": 8 }),
    )
    .expect("explicit range preserves ALL CAPS");
    let para = rocx_store::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
    assert_eq!(project_final_paragraph_text(para), "   GLAD");
}

mod proofing_commands_suggest;
