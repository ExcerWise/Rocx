use super::*;

#[test]
fn mixed_languages_and_unknown_families() {
    let mut langs = Languages::default();
    langs.tag("en-US");
    assert!(langs.accepts("Calibri"));
    assert!(langs.accepts("My Japanese Notes"));
    assert!(!langs.accepts("Yu Gothic UI"));
    assert!(!langs.accepts("Noto Sans Arabic"));
    langs.tag("JA-jp");
    langs.tag("fa");
    assert!(langs.accepts("Yu Gothic UI"));
    assert!(langs.accepts("Noto Sans Arabic"));
    assert!(!langs.accepts("Malgun Gothic"));
    langs.tag("ko-KR");
    assert!(langs.accepts("Malgun Gothic"));
}

#[test]
fn untagged_han_is_ambiguous_until_language_is_known() {
    let mut langs = Languages::default();
    langs
        .scripts
        .insert(CodePointMapData::<Script>::new().get('字'));
    assert!(langs.accepts("Meiryo"));
    assert!(langs.accepts("Microsoft YaHei"));
    langs.tag("zh-Hans");
    assert!(!langs.accepts("Meiryo"));
    assert!(langs.accepts("Microsoft YaHei"));
}

#[test]
fn blank_document_keeps_declared_and_general_families() {
    let mut families = vec!["Arial".into(), "Yu Gothic".into(), "SimSun".into()];
    filter_families(
        &OoxmlPackage::new_blank(),
        &mut families,
        &["simsun".into()],
    );
    assert_eq!(families, ["Arial", "SimSun"]);
}

#[test]
fn actual_document_text_enables_matching_families() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({"text": "Hello 日本語です العربية"}),
        ))
        .unwrap();
    let mut families = vec![
        "Arial".into(),
        "Yu Gothic".into(),
        "SimSun".into(),
        "Noto Sans Arabic".into(),
    ];
    filter_families(session.package(), &mut families, &[]);
    assert_eq!(families, ["Arial", "Yu Gothic", "Noto Sans Arabic"]);
    assert!(
        Languages::default()
            .scan(&session.package().main_part().root, &mut 0, 0)
            .is_none()
    );
}
