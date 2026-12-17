use rocx_commands::{EditorSession, SessionConfig};
use rocx_contracts::DocumentViewMode;
use rocx_io::FormatId;

use super::{
    AndroidDocumentHandle, AndroidTileRequest, parse_format_id, parse_view_mode, view_mode_to_str,
};
use crate::error::AndroidFfiError;

#[test]
fn parses_and_formats_view_modes_and_format_ids() {
    for (raw, expected) in [
        ("print_layout", DocumentViewMode::PrintLayout),
        ("PrintLayout", DocumentViewMode::PrintLayout),
        ("web_layout", DocumentViewMode::WebLayout),
        ("draft", DocumentViewMode::Draft),
        ("outline", DocumentViewMode::Outline),
        ("read_mode", DocumentViewMode::ReadMode),
        ("print_preview", DocumentViewMode::PrintPreview),
    ] {
        assert_eq!(parse_view_mode(raw).expect("valid mode"), expected);
    }
    assert!(parse_view_mode("invalid").is_err());

    assert_eq!(
        view_mode_to_str(DocumentViewMode::PrintLayout),
        "print_layout"
    );
    assert_eq!(view_mode_to_str(DocumentViewMode::WebLayout), "web_layout");
    assert_eq!(view_mode_to_str(DocumentViewMode::Draft), "draft");
    assert_eq!(view_mode_to_str(DocumentViewMode::Outline), "outline");
    assert_eq!(view_mode_to_str(DocumentViewMode::ReadMode), "read_mode");
    assert_eq!(
        view_mode_to_str(DocumentViewMode::PrintPreview),
        "print_preview"
    );

    for (raw, expected) in [
        (".docx", FormatId::Docx),
        ("dotx", FormatId::Dotx),
        ("doc", FormatId::Doc),
        ("odt", FormatId::Odt),
        ("fodt", FormatId::Fodt),
        ("md", FormatId::Markdown),
        ("pdf", FormatId::Pdf),
        ("rtf", FormatId::Rtf),
        ("txt", FormatId::PlainText),
        ("html", FormatId::Html),
        ("epub", FormatId::Epub),
        ("wpd", FormatId::Wpd),
        ("hwpx", FormatId::Hwpx),
    ] {
        assert_eq!(parse_format_id(raw).expect("valid format"), expected);
    }
    assert!(matches!(
        parse_format_id("customfmt").expect("custom format"),
        FormatId::Custom(_)
    ));
    assert!(parse_format_id("  ").is_err());
}

#[test]
fn document_handle_rejects_invalid_inputs_cleanly() {
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let handle = AndroidDocumentHandle::new(session);

    assert!(matches!(
        handle.set_viewport_width_pt(Some(f64::NAN)),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(matches!(
        handle.set_viewport_width_pt(Some(-10.0)),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(matches!(
        handle.execute_command("not valid!".to_owned(), "{}".to_owned()),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(matches!(
        handle.execute_command("edit.insertText".to_owned(), "{bad-json".to_owned()),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(
        handle
            .execute_command("edit.undo".to_owned(), String::new())
            .is_ok()
    );
    assert!(matches!(
        handle.render_tile_rgba(AndroidTileRequest {
            page_index: 0,
            scale_factor: 0.0,
            origin_x_px: 0,
            origin_y_px: 0,
            width_px: 64,
            height_px: 64,
        }),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(matches!(
        handle.render_tile_rgba(AndroidTileRequest {
            page_index: 0,
            scale_factor: 1.0,
            origin_x_px: 0,
            origin_y_px: 0,
            width_px: 0,
            height_px: 64,
        }),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(matches!(
        handle.render_tile_rgba(AndroidTileRequest {
            page_index: 99,
            scale_factor: 1.0,
            origin_x_px: 0,
            origin_y_px: 0,
            width_px: 64,
            height_px: 64,
        }),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(matches!(
        handle.hit_test(0, f64::INFINITY, 10.0),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(matches!(
        handle.flush_recovery_draft("  ".to_owned()),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
}
