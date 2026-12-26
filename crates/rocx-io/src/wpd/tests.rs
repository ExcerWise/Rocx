use rocx_contracts::ResourceLimits;
use rocx_store::{OoxmlElement, OoxmlNode, read_core_properties};

use super::{WpdImporter, import_wpd_to_package, sniff_wpd_magic};
use crate::{CancellationToken, DocumentImporter, FormatId, ImportOptions, IoError};

fn collect_text(el: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &el.children {
        match ch {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(ce) => out.push_str(&collect_text(ce)),
        }
    }
    out
}

fn build_wp6_fixture(encrypted: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\xFFWPC");
    let doc_offset_pos = out.len();
    out.extend_from_slice(&0u32.to_le_bytes()); // placeholder
    out.push(1); // WordPerfect product
    out.push(10); // WP document
    out.push(2); // major 2 (WP6+)
    out.push(1); // minor
    out.extend_from_slice(&(if encrypted { 0x1234u16 } else { 0u16 }).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // 2 prefix packets

    // Packet 0 index + Packet 1 index (14 bytes each)
    let summary_payload = {
        let mut p = Vec::new();
        let title = b"WP Title";
        p.extend_from_slice(&2u16.to_le_bytes());
        p.extend_from_slice(&((4 + title.len()) as u16).to_le_bytes());
        p.extend_from_slice(title);
        p
    };
    let note_payload = b"Footnote Body".to_vec();
    let pkt0_off = 16 + 2 * 14;
    let pkt1_off = pkt0_off + summary_payload.len();
    let doc_off = pkt1_off + note_payload.len();

    out.extend_from_slice(&[0x13, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&(summary_payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&(pkt0_off as u32).to_le_bytes());

    out.extend_from_slice(&[0x11, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&(note_payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&(pkt1_off as u32).to_le_bytes());

    out[doc_offset_pos..doc_offset_pos + 4].copy_from_slice(&(doc_off as u32).to_le_bytes());
    out.extend_from_slice(&summary_payload);
    out.extend_from_slice(&note_payload);

    // Body stream: Bold "Hello" + em-dash (charset 4, char 34) + Center para + Footnote ref + Table
    out.extend_from_slice(&[0xF2, 12, 0]); // bold on
    out.extend_from_slice(b"Hello");
    out.extend_from_slice(&[0xF3, 12, 0]); // bold off
    out.extend_from_slice(&[0xF0, 34, 4, 0]); // em-dash
    out.extend_from_slice(b"World");
    out.push(0xCC); // hard return

    // Center alignment (group 0xD3, subgroup 5, size 11)
    out.extend_from_slice(&[0xD3, 5, 11, 0, 0, 0, 0, 0, 0, 0, 2]);
    out.extend_from_slice(b"Centered");
    // Footnote link (group 0xD7, subgroup 0, size 8, num_pids=1, pid=1)
    out.extend_from_slice(&[0xD7, 0, 8, 0, 0, 1, 1, 0]);
    out.push(0xCC);

    // Table def (group 0xE3, subgroup 0, size 16, 2 cols)
    out.extend_from_slice(&[0xE3, 0, 16, 0, 0, 0, 0, 0, 0, 0, 2, 0]);
    out.extend_from_slice(&2000u16.to_le_bytes());
    out.extend_from_slice(&2000u16.to_le_bytes());
    out.extend_from_slice(b"C1");
    out.extend_from_slice(&[0xD0, 16, 4, 0]); // next cell
    out.extend_from_slice(b"C2");
    out.extend_from_slice(&[0xD0, 20, 4, 0]); // end table
    out
}

#[test]
fn imports_wp6_document_with_formatting_charsets_tables_notes_and_metadata() {
    let bytes = build_wp6_fixture(false);
    assert!(sniff_wpd_magic(&bytes));

    let imp = WpdImporter;
    assert_eq!(imp.format(), FormatId::Wpd);
    assert!(imp.is_lossy());

    let res = imp
        .import(&bytes, &ImportOptions::default())
        .expect("import wp6");
    assert_eq!(res.format, FormatId::Wpd);
    assert!(res.lossy_source);

    let body = collect_text(&res.package.main_part().root);
    assert!(body.contains("Hello\u{2014}World"));
    assert!(body.contains("Centered"));
    assert!(body.contains("C1"));
    assert!(body.contains("C2"));

    let core = read_core_properties(&res.package);
    assert_eq!(core.title.as_deref(), Some("WP Title"));
    let ftn = res
        .package
        .parts()
        .iter()
        .find(|(id, _)| id.as_str() == "word/footnotes.xml")
        .expect("footnotes.xml");
    assert!(collect_text(&ftn.1.root).contains("Footnote Body"));
}

#[test]
fn imports_wp5_and_rejects_encrypted_bad_size_and_malformed_groups() {
    let mut wp5 = Vec::new();
    wp5.extend_from_slice(b"\xFFWPC");
    wp5.extend_from_slice(&16u32.to_le_bytes());
    wp5.extend_from_slice(&[1, 10, 0, 0, 0, 0, 0, 0]); // major 0 = WP5
    wp5.extend_from_slice(&[0xC3, 8, 0]); // italic on
    wp5.extend_from_slice(b"WP5 Text");
    wp5.extend_from_slice(&[0xC4, 8, 0]); // italic off
    wp5.push(0x0A);
    // Malformed zero-size variable group must terminate cleanly without infinite loop
    wp5.extend_from_slice(&[0xD0, 5, 0, 0]);

    let res = import_wpd_to_package(&wp5, &ImportOptions::default()).expect("wp5");
    assert!(collect_text(&res.package.main_part().root).contains("WP5 Text"));

    let enc = build_wp6_fixture(true);
    assert!(
        import_wpd_to_package(&enc, &ImportOptions::default())
            .unwrap_err()
            .is_encrypted_document()
    );
    assert!(matches!(
        import_wpd_to_package(b"", &ImportOptions::default()),
        Err(IoError::InvalidInput(_))
    ));
    assert!(matches!(
        import_wpd_to_package(b"not-wpd-at-all-1234", &ImportOptions::default()),
        Err(IoError::UnsupportedFormat(_))
    ));

    let tiny = ResourceLimits {
        max_package_bytes: 24,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        import_wpd_to_package(
            &wp5,
            &ImportOptions {
                limits: tiny,
                ..ImportOptions::default()
            }
        ),
        Err(IoError::LimitExceeded(_))
    ));

    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        import_wpd_to_package(
            &wp5,
            &ImportOptions {
                cancel,
                ..ImportOptions::default()
            }
        )
        .unwrap_err(),
        IoError::Cancelled
    );
}

fn build_wp6_with_text_packets(packets: &[Vec<u8>], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\xFFWPC");
    let doc_offset_pos = out.len();
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[1, 10, 2, 1, 0, 0]);
    out.extend_from_slice(&(packets.len() as u16).to_le_bytes());

    let mut cur_off = 16 + packets.len() * 14;
    for pkt in packets {
        out.extend_from_slice(&[0x11, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&(pkt.len() as u32).to_le_bytes());
        out.extend_from_slice(&(cur_off as u32).to_le_bytes());
        cur_off += pkt.len();
    }
    out[doc_offset_pos..doc_offset_pos + 4].copy_from_slice(&(cur_off as u32).to_le_bytes());
    for pkt in packets {
        out.extend_from_slice(pkt);
    }
    out.extend_from_slice(body);
    out
}

#[test]
fn wp6_rejects_cyclic_and_exponential_dag_packet_bombs() {
    // 1. Self-referential text packet (pid 0 -> pid 0 twice) would be 2^64 without cycle guard.
    let self_ref_pkt = vec![0xD7, 0, 8, 0, 0, 1, 0, 0, 0xD7, 0, 8, 0, 0, 1, 0, 0];
    let body_ref_0 = [0xD7u8, 0, 8, 0, 0, 1, 0, 0];
    let cyclic = build_wp6_with_text_packets(&[self_ref_pkt], &body_ref_0);
    assert!(matches!(
        import_wpd_to_package(&cyclic, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    // 2. Acyclic 20-level binary DAG (pid i -> 2x pid i+1) = 2^20 > MAX_WPD_PACKETS expansions.
    let mut dag_pkts = Vec::new();
    for i in 0u16..20 {
        let next = (i + 1).to_le_bytes();
        dag_pkts.push(vec![
            0xD7, 0, 8, 0, 0, 1, next[0], next[1], 0xD7, 0, 8, 0, 0, 1, next[0], next[1],
        ]);
    }
    dag_pkts.push(b"leaf".to_vec());
    let dag_bomb = build_wp6_with_text_packets(&dag_pkts, &body_ref_0);
    assert!(matches!(
        import_wpd_to_package(&dag_bomb, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));
}
