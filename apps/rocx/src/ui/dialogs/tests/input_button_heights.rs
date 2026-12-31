use std::path::{Path, PathBuf};

use gpui_kit::Styled as _;

use super::super::{
    DIALOG_INPUT_HEIGHT_REM, dialog_input_height, dialog_single_line_input_metrics,
    input_adjacent_button,
};

fn strip_comments_and_strings(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    let mut block_depth = 0usize;

    while i < bytes.len() {
        if block_depth > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth += 1;
                out.push_str("  ");
                i += 2;
            } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                out.push_str("  ");
                i += 2;
            } else {
                out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_depth = 1;
            out.push_str("  ");
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            out.push('"');
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    out.push_str("  ");
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    out.push('"');
                    i += 1;
                    break;
                }
                out.push(if bytes[i] == b'\n' { '\n' } else { ' ' });
                i += 1;
            }
            continue;
        }
        let ch = src[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_test_source(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "tests.rs")
        || path.components().any(|comp| comp.as_os_str() == "tests")
}

fn collect_ui_non_test_rs_files(root: &Path) -> Vec<PathBuf> {
    let mut stack = vec![root.to_path_buf()];
    let mut files = Vec::new();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != "tests") {
                    stack.push(path);
                }
            } else if path.extension().is_some_and(|ext| ext == "rs") && !is_test_source(&path) {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn direct_child_args(chain: &str) -> Vec<&str> {
    let mut children = Vec::new();
    let bytes = chain.as_bytes();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'.' if depth == 0 && chain[i..].starts_with(".child(") => {
                let start = i + ".child(".len();
                let mut inner_depth = 1i32;
                let mut j = start;
                while j < bytes.len() && inner_depth > 0 {
                    match bytes[j] {
                        b'(' | b'[' | b'{' => inner_depth += 1,
                        b')' | b']' | b'}' => inner_depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                if inner_depth == 0 {
                    children.push(&chain[start..j.saturating_sub(1)]);
                    i = j;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    children
}

fn has_input_control_call(snippet: &str) -> bool {
    [
        "input_control(",
        "input_control_disabled(",
        "input_control_full_width(",
        "input_control_full_width_disabled(",
    ]
    .iter()
    .any(|needle| snippet.contains(needle))
}

fn find_h_flex_input_button_mismatches(path: &Path, src: &str) -> Vec<String> {
    let clean = strip_comments_and_strings(src);
    let mut violations = Vec::new();
    let mut search_from = 0usize;
    while let Some(rel) = clean[search_from..].find("h_flex()") {
        let start = search_from + rel;
        search_from = start + "h_flex()".len();
        let tail = &clean[search_from..];
        let mut depth = 0i32;
        let mut end = tail.len();
        for (idx, b) in tail.bytes().enumerate() {
            match b {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    if depth == 0 {
                        end = idx;
                        break;
                    }
                    depth -= 1;
                }
                b';' | b',' if depth == 0 => {
                    end = idx;
                    break;
                }
                _ => {}
            }
        }
        let chain = &tail[..end];
        let children = direct_child_args(chain);
        let has_input = children.iter().any(|c| has_input_control_call(c));
        let has_raw_button = children.iter().any(|c| c.contains("Button::new("));
        if has_input && has_raw_button {
            let line = clean[..start].bytes().filter(|&b| b == b'\n').count() + 1;
            violations.push(format!("{}:{line}", path.display()));
        }
    }
    violations
}

fn extract_fn_body<'a>(src: &'a str, fn_marker: &str) -> &'a str {
    let start = src
        .find(fn_marker)
        .unwrap_or_else(|| panic!("missing function marker: {fn_marker}"));
    let rest = &src[start..];
    let end = rest.find("\n}").map_or(rest.len(), |off| off + 2);
    &rest[..end]
}

#[test]
fn dialog_input_and_adjacent_button_share_canonical_height() {
    let expected = gpui_kit::rems(DIALOG_INPUT_HEIGHT_REM);
    assert_eq!(dialog_input_height(), expected);
    assert_eq!(
        dialog_single_line_input_metrics(false).0,
        DIALOG_INPUT_HEIGHT_REM
    );
    assert_eq!(
        dialog_single_line_input_metrics(true).0,
        DIALOG_INPUT_HEIGHT_REM
    );

    let mut btn = input_adjacent_button("height-parity-check");
    assert_eq!(btn.style().size.height, Some(expected.into()));
    assert_eq!(btn.style().flex_shrink, Some(0.0));
}

#[test]
fn no_h_flex_row_pairs_input_control_with_raw_button_new() {
    let ui_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
    let files = collect_ui_non_test_rs_files(&ui_root);
    assert!(!files.is_empty(), "expected non-test UI source files");

    let mut violations = Vec::new();
    for path in files {
        let src = std::fs::read_to_string(&path).unwrap();
        violations.extend(find_h_flex_input_button_mismatches(&path, &src));
    }
    assert!(
        violations.is_empty(),
        "found h_flex rows pairing input_control* with raw Button::new(): {violations:#?}"
    );
}

#[test]
fn shared_and_variable_bound_input_adjacent_buttons_use_height_helper() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |rel: &str| std::fs::read_to_string(manifest_dir.join(rel)).unwrap();

    let replace_src = read("src/ui/dialogs/find_replace/replace_dialog.rs");
    let hist_body = extract_fn_body(&replace_src, "fn build_history_input_row(");
    assert!(hist_body.contains("input_adjacent_button("));
    assert!(!hist_body.contains("Button::new("));
    assert!(!hist_body.contains("rems(2.45)"));

    let stepper_src = read("src/ui/dialogs/steppers_previews/preview.rs");
    let stepper_body = extract_fn_body(&stepper_src, "fn render_numeric_stepper(");
    assert_eq!(stepper_body.matches("input_adjacent_button(").count(), 2);
    assert!(!stepper_body.contains("Button::new("));
    assert!(!stepper_body.contains("rems(2.0)"));

    let color_src = read("src/ui/dialogs/color_picker/color.rs");
    let color_body = extract_fn_body(&color_src, "fn render_dialog_color_selector(");
    assert!(color_body.contains("input_adjacent_button("));
    assert!(!color_body.contains("Button::new("));

    let compare_src = read("src/ui/dialogs/compare_dialog.rs");
    for marker in ["fn path_picker_row(", "fn merge_browse_row("] {
        let body = extract_fn_body(&compare_src, marker);
        assert!(body.contains("input_adjacent_button("), "{marker}");
        assert!(!body.contains("Button::new("), "{marker}");
    }

    let edition_src = read("src/ui/dialogs/edition_action_dialog.rs");
    for marker in [
        "fn render_text_field_row(",
        "fn render_file_or_directory_field(",
        "fn render_text_with_action_field(",
        "fn build_edition_action_dialog_for_slot(",
    ] {
        let body = extract_fn_body(&edition_src, marker);
        assert!(body.contains("input_adjacent_button("), "{marker}");
    }
    for id_prefix in [
        "ed-regex-help-",
        "ed-file-",
        "ed-dir-",
        "ed-act-",
        "ed-browse-",
        "ed-folder-",
    ] {
        let needle = format!("Button::new(SharedString::from(format!(\"{id_prefix}");
        assert!(!edition_src.contains(&needle), "raw button for {id_prefix}");
    }

    let lib_src = read("src/ui/document_library/library.rs");
    assert!(lib_src.contains("configure_dialog_single_line_input(Input::new(props.search_input)"));
    assert!(lib_src.contains("input_adjacent_button(\"doc-lib-clear-search\")"));
    assert!(lib_src.contains("input_adjacent_button(\"doc-lib-regex-toggle\")"));

    let redact_src = read("src/ui/redaction_pane.rs");
    assert!(redact_src.contains("input_adjacent_button(\"pane-redact-find-mark\")"));

    let adjust_src = read("src/ui/image_pane/adjust_section.rs");
    assert!(adjust_src.contains("SIDEBAR_STEPPER_INPUT_HEIGHT_REM"));
    for marker in ["fn render_opacity_section(", "fn render_rotation_section("] {
        let body = extract_fn_body(&adjust_src, marker);
        assert!(body.contains("sidebar_stepper_input("), "{marker}");
        assert!(
            body.contains("SIDEBAR_STEPPER_INPUT_HEIGHT_REM * 0.5"),
            "{marker}"
        );
        assert!(!body.contains(".h(px(12.0))"), "{marker}");
    }
}
