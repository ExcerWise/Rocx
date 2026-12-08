#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use rocx_commands::{CommandError, CommandRequest, EditorSession, PathSandbox, SessionConfig};
use rocx_contracts::CommandId;
use rocx_store::ops::media_ole::MAX_EMBEDDED_OBJECT_BYTES;
use serde_json::json;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rocx-media-ole-cmd-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
fn create_dir_junction(target: &Path, link: &Path) {
    let status = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link.to_string_lossy(),
            &target.to_string_lossy(),
        ])
        .output()
        .expect("invoke mklink /J");
    assert!(
        status.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
}

#[cfg(unix)]
fn create_dir_junction(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("create dir symlink");
}

fn try_create_file_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
}

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid command id")
}

#[test]
fn ole_and_media_commands_enforce_path_sandbox() {
    let root = TempDirGuard::new("sandbox");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    let outside_dir = root.path().join("outside");
    fs::create_dir_all(&read_dir).unwrap();
    fs::create_dir_all(&write_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();

    let pdf_in = read_dir.join("spec.pdf");
    let mp4_in = read_dir.join("clip.mp4");
    let outside_pdf = outside_dir.join("secret.pdf");
    let outside_mp4 = outside_dir.join("secret.mp4");
    let pdf_bytes = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n";
    let mp4_bytes = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";
    fs::write(&pdf_in, pdf_bytes).unwrap();
    fs::write(&mp4_in, mp4_bytes).unwrap();
    fs::write(&outside_pdf, pdf_bytes).unwrap();
    fs::write(&outside_mp4, mp4_bytes).unwrap();

    create_dir_junction(&outside_dir, &read_dir.join("junc_out"));
    create_dir_junction(&outside_dir, &write_dir.join("junc_out"));

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("confined session");

    // 1. In-sandbox insert.oleObject, insert.media, and media.extract succeed.
    let ole_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.oleObject"),
            json!({ "path": pdf_in.to_string_lossy() }),
        ))
        .expect("insert.oleObject inside sandbox");
    let ole_id = ole_out.data["nodeId"].as_u64().expect("nodeId");

    let media_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.media"),
            json!({ "path": mp4_in.to_string_lossy(), "label": "Demo" }),
        ))
        .expect("insert.media inside sandbox");
    let media_id = media_out.data["nodeId"].as_u64().expect("media nodeId");

    let b64_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.oleObject"),
            json!({
                "filename": "notes.txt",
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(b"hello ole"),
            }),
        ))
        .expect("insert.oleObject via bytesBase64");
    assert_eq!(b64_out.data["label"], "notes.txt");

    let extracted_pdf = write_dir.join("out.pdf");
    session
        .execute_command(CommandRequest::new(
            cmd("media.extract"),
            json!({ "nodeId": ole_id, "outputPath": extracted_pdf.to_string_lossy() }),
        ))
        .expect("extract pdf to sandbox");
    assert_eq!(fs::read(&extracted_pdf).unwrap(), pdf_bytes);

    let extracted_mp4 = write_dir.join("out.mp4");
    session
        .execute_command(CommandRequest::new(
            cmd("media.extract"),
            json!({ "nodeId": media_id, "outputPath": extracted_mp4.to_string_lossy() }),
        ))
        .expect("extract mp4 to sandbox");
    assert_eq!(fs::read(&extracted_mp4).unwrap(), mp4_bytes);

    // 2. UNC paths, .. traversal, out-of-sandbox paths, and junction/symlink escapes are rejected.
    let traversal_read = format!("{}\\..\\outside\\secret.pdf", read_dir.display());
    let traversal_write = format!("{}\\..\\outside\\escape.pdf", write_dir.display());
    let junc_read = read_dir.join("junc_out").join("secret.pdf");
    let junc_write = write_dir.join("junc_out").join("escape.pdf");

    for hostile_read in [
        r"\\evil-server\share\payload.pdf".to_owned(),
        traversal_read,
        outside_pdf.to_string_lossy().into_owned(),
        junc_read.to_string_lossy().into_owned(),
    ] {
        assert!(
            matches!(
                session.execute_command(CommandRequest::new(
                    cmd("insert.oleObject"),
                    json!({ "path": hostile_read }),
                )),
                Err(CommandError::SandboxViolation(_))
            ),
            "insert.oleObject must reject `{hostile_read}`"
        );
        assert!(
            matches!(
                session.execute_command(CommandRequest::new(
                    cmd("insert.media"),
                    json!({ "path": hostile_read }),
                )),
                Err(CommandError::SandboxViolation(_))
            ),
            "insert.media must reject `{hostile_read}`"
        );
    }

    for hostile_write in [
        r"\\evil-server\share\out.pdf".to_owned(),
        traversal_write,
        outside_dir
            .join("escape.pdf")
            .to_string_lossy()
            .into_owned(),
        junc_write.to_string_lossy().into_owned(),
    ] {
        assert!(
            matches!(
                session.execute_command(CommandRequest::new(
                    cmd("media.extract"),
                    json!({ "nodeId": ole_id, "outputPath": hostile_write }),
                )),
                Err(CommandError::SandboxViolation(_))
            ),
            "media.extract must reject `{hostile_write}`"
        );
    }

    let read_symlink = read_dir.join("sym_secret.pdf");
    if try_create_file_symlink(&outside_pdf, &read_symlink) {
        assert!(matches!(
            session.execute_command(CommandRequest::new(
                cmd("insert.oleObject"),
                json!({ "path": read_symlink.to_string_lossy() }),
            )),
            Err(CommandError::SandboxViolation(_))
        ));
    }

    let write_symlink = write_dir.join("sym_out.pdf");
    if try_create_file_symlink(&outside_pdf, &write_symlink) {
        assert!(matches!(
            session.execute_command(CommandRequest::new(
                cmd("media.extract"),
                json!({ "nodeId": ole_id, "outputPath": write_symlink.to_string_lossy() }),
            )),
            Err(CommandError::SandboxViolation(_))
        ));
    }

    // 3. Oversized base64 rejected cleanly before decoding >16 MiB.
    let huge_b64_len = (MAX_EMBEDDED_OBJECT_BYTES + 4).div_ceil(3) * 4;
    let huge_b64 = "A".repeat(huge_b64_len);
    assert!(
        session
            .execute_command(CommandRequest::new(
                cmd("insert.oleObject"),
                json!({ "filename": "huge.txt", "bytesBase64": huge_b64 }),
            ))
            .is_err()
    );
}

#[test]
fn ole_display_as_icon_media_update_and_picture_action_gating() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    let pdf_b64 = base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.4\n%test\n");

    let ole_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.oleObject"),
            json!({
                "filename": "report.pdf",
                "bytesBase64": pdf_b64,
                "displayAsIcon": false,
            }),
        ))
        .expect("insert OLE with displayAsIcon=false");
    let ole_id = ole_out.data["nodeId"].as_u64().expect("ole nodeId");
    assert_eq!(ole_out.data["displayAsIcon"], json!(false));

    // Selecting <w:object> must keep ContextKind::Picture inactive and disable Picture actions.
    assert!(!rocx_commands::context_is_active(
        &session,
        rocx_commands::ContextKind::Picture
    ));
    for disabled_cmd in [
        "image.resize",
        "image.transform",
        "image.crop",
        "image.replace",
        "image.compress",
    ] {
        assert!(
            !session.can_execute(&cmd(disabled_cmd)).enabled,
            "{disabled_cmd} must be disabled when <w:object> is selected"
        );
    }

    // media.update flips displayAsIcon in place and rejects cross-type parameters.
    let upd_ole = session
        .execute_command(CommandRequest::new(
            cmd("media.update"),
            json!({ "nodeId": ole_id, "displayAsIcon": true }),
        ))
        .expect("update OLE displayAsIcon");
    assert_eq!(upd_ole.data["nodeId"], json!(ole_id));
    assert_eq!(upd_ole.data["displayAsIcon"], json!(true));
    assert_eq!(
        rocx_store::list_embedded_objects(session.package()).len(),
        1
    );
    assert!(
        session
            .execute_command(CommandRequest::new(
                cmd("media.update"),
                json!({ "nodeId": ole_id, "url": "https://example.com" }),
            ))
            .is_err()
    );

    // Local media: media.update updates label in place; Picture crop/replace/compress are blocked.
    let mp4_b64 = base64::engine::general_purpose::STANDARD.encode(b"\x00\x00\x00\x18ftypmp42");
    let media_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.media"),
            json!({ "filename": "clip.mp4", "bytesBase64": mp4_b64, "label": "Intro Clip" }),
        ))
        .expect("insert local media");
    let media_id = media_out.data["nodeId"].as_u64().expect("media nodeId");
    assert!(!rocx_commands::context_is_active(
        &session,
        rocx_commands::ContextKind::Picture
    ));
    for blocked in ["image.crop", "image.replace", "image.compress"] {
        assert!(
            !session.can_execute(&cmd(blocked)).enabled,
            "{blocked} must be disabled on media card"
        );
        assert!(
            session
                .execute_command(CommandRequest::new(
                    cmd(blocked),
                    match blocked {
                        "image.crop" => json!({ "drawingId": media_id, "left": 5000, "top": 0, "right": 0, "bottom": 0 }),
                        "image.replace" => json!({ "drawingId": media_id, "bytes": [137, 80, 78, 71], "contentType": "image/png" }),
                        _ => json!({ "drawingId": media_id, "applyToAll": false }),
                    },
                ))
                .is_err(),
            "{blocked} execution must reject media card"
        );
    }
    let upd_media = session
        .execute_command(CommandRequest::new(
            cmd("media.update"),
            json!({ "nodeId": media_id, "label": "Renamed Intro" }),
        ))
        .expect("update local media label");
    assert_eq!(upd_media.data["nodeId"], json!(media_id));
    assert_eq!(upd_media.data["label"], json!("Renamed Intro"));

    // Online media: media.update edits URL & title without duplicating cards.
    let online_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.media"),
            json!({ "url": "https://example.com/a.mp4", "title": "Initial Talk" }),
        ))
        .expect("insert online media");
    let online_id = online_out.data["nodeId"].as_u64().expect("online nodeId");
    let upd_online = session
        .execute_command(CommandRequest::new(
            cmd("media.update"),
            json!({
                "nodeId": online_id,
                "url": "https://media.example.org/b.mp4",
                "title": "Updated Talk"
            }),
        ))
        .expect("update online media");
    assert_eq!(upd_online.data["nodeId"], json!(online_id));
    assert_eq!(
        upd_online.data["onlineUrl"],
        json!("https://media.example.org/b.mp4")
    );
    assert_eq!(upd_online.data["label"], json!("Updated Talk"));
    assert_eq!(
        rocx_store::list_embedded_objects(session.package()).len(),
        3
    );
}

#[test]
fn edit_cut_exports_and_deletes_ole_and_svg_media_and_copy_preserves_utf16_offsets() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    session
        .execute_command(CommandRequest::new(
            cmd("edit.insertText"),
            json!({ "text": "ABCD" }),
        ))
        .expect("insert text");
    let ordered = session.ordered_selection();
    let part_id = ordered.start.part_id.clone();
    let para_id = ordered.start.paragraph_id;
    let story = session.selection().story().clone();

    let pdf_b64 = base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.4\n%ole\n");
    let ole_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.oleObject"),
            json!({
                "filename": "memo.pdf",
                "bytesBase64": pdf_b64,
                "paragraphId": para_id.0,
                "offset": 2
            }),
        ))
        .expect("insert OLE at utf16 offset 2");
    let ole_id = rocx_contracts::NodeId(ole_out.data["nodeId"].as_u64().expect("ole id"));

    // Paragraph now contains: "AB" (0..2) + <w:object> (2..3) + "CD" (3..5).
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                story.clone(),
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: para_id,
                    utf16_offset: 3,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: para_id,
                    utf16_offset: 5,
                },
            )
            .expect("valid range selection"),
        )
        .expect("select CD after <w:object>");
    let copied = session
        .execute_command(CommandRequest::new(cmd("edit.copy"), json!({})))
        .expect("copy CD after <w:object>");
    assert_eq!(copied.data["plainText"], json!("CD"));

    // Cut selected <w:object> must export text fallback and remove the node cleanly.
    let mut ole_sel = rocx_commands::DocumentSelection::collapsed(
        story.clone(),
        rocx_layout::CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: para_id,
            utf16_offset: 2,
        },
    );
    ole_sel.set_selected_drawing(Some(ole_id));
    session.set_selection(ole_sel).expect("select <w:object>");
    let cut_ole = session
        .execute_command(CommandRequest::new(cmd("edit.cut"), json!({})))
        .expect("edit.cut on <w:object>");
    assert!(
        cut_ole.data["plainText"]
            .as_str()
            .is_some_and(|s| s.contains("memo.pdf"))
    );
    assert!(rocx_store::list_embedded_objects(session.package()).is_empty());

    // Insert default SVG-poster local media card and edit.cut it as well.
    let wav_b64 = base64::engine::general_purpose::STANDARD.encode(b"RIFF\x24\x00\x00\x00WAVEfmt ");
    let media_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.media"),
            json!({ "filename": "voice.wav", "bytesBase64": wav_b64, "label": "Voice Memo" }),
        ))
        .expect("insert SVG-poster media");
    let media_id = rocx_contracts::NodeId(media_out.data["nodeId"].as_u64().expect("media id"));
    let mut media_sel = session.selection().clone();
    media_sel.set_selected_drawing(Some(media_id));
    session.set_selection(media_sel).expect("select media card");
    let cut_media = session
        .execute_command(CommandRequest::new(cmd("edit.cut"), json!({})))
        .expect("edit.cut on SVG-poster media card");
    assert!(
        cut_media.data["plainText"]
            .as_str()
            .is_some_and(|s| s.contains("Voice Memo"))
    );
    assert!(rocx_store::list_embedded_objects(session.package()).is_empty());
}

fn make_test_noisy_png(w: u32, h: u32, seed: u32) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFF_u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc_in = Vec::with_capacity(4 + data.len());
        crc_in.extend_from_slice(tag);
        crc_in.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
    }
    let mut raw = Vec::with_capacity((h * (1 + w * 4)) as usize);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            let r = ((x.wrapping_mul(37 + seed) ^ y.wrapping_mul(73)) & 0xFF) as u8;
            let g = ((x.wrapping_mul(19) + y.wrapping_mul(59 + seed)) & 0xFF) as u8;
            raw.extend_from_slice(&[r, g, r ^ g, 255]);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (idx, ch) in chunks.iter().enumerate() {
        zlib.push(u8::from(idx + 1 == chunks.len()));
        let len = ch.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(ch);
    }
    let (mut s1, mut s2) = (1_u32, 0_u32);
    for &b in &raw {
        s1 = (s1 + u32::from(b)) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    zlib.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &zlib);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

#[test]
fn cross_story_media_inspect_extract_update_and_protection_checks() {
    let temp = TempDirGuard::new("cross-story");
    let sandbox = PathSandbox::confined(
        vec![temp.path().to_path_buf()],
        vec![temp.path().to_path_buf()],
    );
    let cfg = SessionConfig {
        sandbox,
        ..SessionConfig::default()
    };
    let mut session = EditorSession::new_blank(cfg).expect("session");

    // Insert an embedded OLE object + local media card inside the default Header story, then switch back to Body.
    let hdr_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.headerFooter"),
            json!({ "action": "create", "kind": "header", "type": "default" }),
        ))
        .expect("create header");
    let _ = hdr_out;
    session
        .execute_command(CommandRequest::new(
            cmd("insert.headerFooter"),
            json!({ "action": "enter", "kind": "header", "type": "default" }),
        ))
        .expect("enter header");
    assert!(matches!(
        session.selection().story(),
        rocx_store::StoryScope::HeaderFooter { .. }
    ));
    let payload_bytes = b"%PDF-1.4\n%header-ole\n";
    let ole_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.oleObject"),
            json!({
                "filename": "hdr.pdf",
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(payload_bytes),
                "displayAsIcon": false
            }),
        ))
        .expect("insert OLE in header");
    assert_eq!(ole_out.data["partId"], json!("word/header1.xml"));
    let hdr_ole_id = ole_out.data["nodeId"].as_u64().expect("header ole nodeId");
    let mp4_bytes = b"\x00\x00\x00\x18ftypmp42hdr";
    let media_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.media"),
            json!({
                "filename": "hdr-clip.mp4",
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(mp4_bytes),
                "label": "Header Clip"
            }),
        ))
        .expect("insert media in header");
    let hdr_media_id = media_out.data["nodeId"]
        .as_u64()
        .expect("header media nodeId");

    session
        .execute_command(CommandRequest::new(
            cmd("insert.headerFooter"),
            json!({ "action": "close" }),
        ))
        .expect("close header back to body");
    assert_eq!(session.selection().story(), &rocx_store::StoryScope::Body);

    // media.inspect, media.extract, and media.update with explicit header nodeId must work from Body!
    let insp = session
        .execute_command(CommandRequest::new(
            cmd("media.inspect"),
            json!({ "nodeId": hdr_ole_id }),
        ))
        .expect("media.inspect header nodeId from Body");
    assert_eq!(insp.data["filename"], json!("hdr.pdf"));

    let out_file = temp.path().join("extracted-hdr.pdf");
    let ext = session
        .execute_command(CommandRequest::new(
            cmd("media.extract"),
            json!({ "nodeId": hdr_ole_id, "outputPath": out_file.to_string_lossy() }),
        ))
        .expect("media.extract header nodeId from Body");
    assert_eq!(ext.data["bytesWritten"], json!(payload_bytes.len()));
    assert_eq!(fs::read(&out_file).expect("read extracted"), payload_bytes);

    let upd = session
        .execute_command(CommandRequest::new(
            cmd("media.update"),
            json!({ "nodeId": hdr_media_id, "label": "Renamed Header Clip" }),
        ))
        .expect("media.update header nodeId from Body");
    assert_eq!(upd.data["label"], json!("Renamed Header Clip"));

    // media.remove on header nodeId from Body must also succeed.
    session
        .execute_command(CommandRequest::new(
            cmd("media.remove"),
            json!({ "nodeId": hdr_ole_id }),
        ))
        .expect("media.remove header nodeId from Body");
    assert!(
        session
            .execute_command(CommandRequest::new(
                cmd("media.inspect"),
                json!({ "nodeId": hdr_ole_id }),
            ))
            .is_err()
    );

    // Also test a Body media object inside a Forms-protected section rejects media.update via ensure_paragraph_unprotected.
    let body_media_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.media"),
            json!({
                "filename": "body-clip.mp4",
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(b"\x00\x00\x00\x18ftypmp42body"),
                "label": "Body Clip"
            }),
        ))
        .expect("insert body media");
    let body_media_id = body_media_out.data["nodeId"]
        .as_u64()
        .expect("body media id");
    session
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::SetDocumentProtection {
                edit: rocx_store::DocumentProtectionEdit::Forms,
                enforced: true,
                formatting_restrictions: None,
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("enable forms protection");
    let upd_err = session.execute_command(CommandRequest::new(
        cmd("media.update"),
        json!({ "nodeId": body_media_id, "label": "Should Fail" }),
    ));
    assert!(
        matches!(
            upd_err,
            Err(CommandError::Rejected(
                rocx_store::StoreRejection::DocumentProtected
            ))
        ),
        "expected DocumentProtected for media.update inside protected paragraph, got {upd_err:?}"
    );
}

#[test]
fn media_cards_reject_image_opacity_and_effects_and_skip_apply_to_all_compress() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    let poster_png = make_test_noisy_png(240, 240, 3);
    let pic_png = make_test_noisy_png(240, 240, 17);

    let media_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.media"),
            json!({
                "filename": "poster-clip.mp4",
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(b"\x00\x00\x00\x18ftypmp42"),
                "label": "Poster Clip",
                "posterBytesBase64": base64::engine::general_purpose::STANDARD.encode(&poster_png),
                "posterContentType": "image/png"
            }),
        ))
        .expect("insert local media with raster poster");
    let media_id = media_out.data["nodeId"].as_u64().expect("media id");

    assert!(!session.can_execute(&cmd("image.opacity")).enabled);
    assert!(!session.can_execute(&cmd("image.effects")).enabled);
    assert!(
        session
            .execute_command(CommandRequest::new(
                cmd("image.opacity"),
                json!({ "drawingId": media_id, "opacityPct": 50 }),
            ))
            .is_err(),
        "image.opacity must reject media card"
    );
    assert!(
        session
            .execute_command(CommandRequest::new(
                cmd("image.effects"),
                json!({ "drawingId": media_id, "colorMode": "sepia" }),
            ))
            .is_err(),
        "image.effects must reject media card"
    );

    // Online media card must also reject image.opacity and image.effects.
    let online_out = session
        .execute_command(CommandRequest::new(
            cmd("insert.media"),
            json!({ "url": "https://example.com/video.mp4", "title": "Online Clip" }),
        ))
        .expect("insert online media");
    let online_id = online_out.data["nodeId"].as_u64().expect("online id");
    assert!(
        session
            .execute_command(CommandRequest::new(
                cmd("image.opacity"),
                json!({ "drawingId": online_id, "opacityPct": 40 }),
            ))
            .is_err()
    );
    assert!(
        session
            .execute_command(CommandRequest::new(
                cmd("image.effects"),
                json!({ "drawingId": online_id, "colorMode": "washout" }),
            ))
            .is_err()
    );

    // Insert a standalone raster image and run image.compress(applyToAll: true); media card poster must be skipped.
    session
        .execute_command(CommandRequest::new(
            cmd("image.insert"),
            json!({
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(&pic_png),
                "contentType": "image/png"
            }),
        ))
        .expect("insert picture");
    let comp = session
        .execute_command(CommandRequest::new(
            cmd("image.compress"),
            json!({ "preset": "email96", "jpegQuality": 75, "format": "jpeg", "applyToAll": true }),
        ))
        .expect("applyToAll compress");
    assert_eq!(
        comp.data["compressedCount"].as_u64(),
        Some(1),
        "applyToAll must compress only the standalone picture and skip media card posters"
    );
}
