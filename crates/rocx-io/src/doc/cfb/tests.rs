use super::*;

fn make_raw_dir_entry(
    name: &str,
    obj_type: u8,
    left_id: u32,
    right_id: u32,
    child_id: u32,
    start_sector: u32,
    stream_size: u32,
) -> [u8; DIR_ENTRY_SIZE] {
    let mut raw = [0u8; DIR_ENTRY_SIZE];
    let units: Vec<u16> = name.encode_utf16().collect();
    for (i, u) in units.iter().enumerate() {
        raw[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
    }
    raw[64..66].copy_from_slice(&(((units.len() + 1) * 2) as u16).to_le_bytes());
    raw[66] = obj_type;
    raw[68..72].copy_from_slice(&left_id.to_le_bytes());
    raw[72..76].copy_from_slice(&right_id.to_le_bytes());
    raw[76..80].copy_from_slice(&child_id.to_le_bytes());
    raw[116..120].copy_from_slice(&start_sector.to_le_bytes());
    raw[120..124].copy_from_slice(&stream_size.to_le_bytes());
    raw
}

#[test]
fn parse_directory_walks_root_siblings_only_and_falls_back_when_zeroed() {
    // Slot 0: Root Entry (child = 2, i.e. ObjectPool)
    // Slot 1: unused
    // Slot 2: ObjectPool storage (left = 4 WordDocument, right = 5 1Table, child = 3 embedded 1Table)
    // Slot 3: nested 1Table inside ObjectPool (small 4096 bytes; MUST NOT override slot 5)
    // Slot 4: root WordDocument (8760 bytes)
    // Slot 5: root 1Table (19697 bytes)
    let entries = [
        make_raw_dir_entry(
            "Root Entry",
            ENTRY_TYPE_ROOT,
            FREESECT,
            FREESECT,
            2,
            ENDOFCHAIN,
            0,
        ),
        [0u8; DIR_ENTRY_SIZE],
        make_raw_dir_entry("ObjectPool", 1, 4, 5, 3, ENDOFCHAIN, 0),
        make_raw_dir_entry(
            "1Table",
            ENTRY_TYPE_STREAM,
            FREESECT,
            FREESECT,
            FREESECT,
            93,
            4096,
        ),
        make_raw_dir_entry(
            "WordDocument",
            ENTRY_TYPE_STREAM,
            FREESECT,
            FREESECT,
            FREESECT,
            0,
            8760,
        ),
        make_raw_dir_entry(
            "1Table",
            ENTRY_TYPE_STREAM,
            FREESECT,
            FREESECT,
            FREESECT,
            199,
            19697,
        ),
    ];
    let dir_bytes: Vec<u8> = entries.into_iter().flatten().collect();
    let (streams, root) = parse_directory(&dir_bytes, 3).expect("parse nested dir");
    assert!(root.is_some());
    assert_eq!(streams.get("worddocument").map(|e| e.start_sector), Some(0));
    assert_eq!(streams.get("1table").map(|e| e.start_sector), Some(199));
    assert_eq!(streams.get("1table").map(|e| e.stream_size), Some(19697));

    // Zeroed sibling/child pointers (synthetic flat CFB) fall back cleanly.
    let flat = [
        make_raw_dir_entry("Root Entry", ENTRY_TYPE_ROOT, 0, 0, 0, ENDOFCHAIN, 0),
        make_raw_dir_entry("WordDocument", ENTRY_TYPE_STREAM, 0, 0, 0, 10, 512),
    ];
    let flat_bytes: Vec<u8> = flat.into_iter().flatten().collect();
    let (flat_streams, _) = parse_directory(&flat_bytes, 3).expect("parse flat dir");
    assert_eq!(
        flat_streams.get("worddocument").map(|e| e.start_sector),
        Some(10)
    );
}

#[test]
fn read_sector_chain_allows_unpadded_final_sector_and_rejects_short_or_oob() {
    let cancel = CancellationToken::new();
    let sec_sz = 512usize;
    // Header sector (512B) + sector 0 (512B) + partial sector 1 (42B) = 1066 bytes.
    let mut bytes = vec![0xABu8; 512 + 512 + 42];
    bytes[512..516].copy_from_slice(b"SEC0");
    bytes[1024..1028].copy_from_slice(b"END1");
    let fat = vec![1u32, ENDOFCHAIN];

    // Full chain fits 554 bytes (`512 + 42`): requesting 554 bytes succeeds cleanly.
    let ok =
        read_sector_chain(&bytes, &fat, 0, sec_sz, 554, &cancel).expect("unpadded final sector");
    assert_eq!(ok.len(), 554);
    assert_eq!(&ok[..4], b"SEC0");
    assert_eq!(&ok[512..516], b"END1");

    // If stream declares 600 bytes (> 554 available), read_sector_chain returns 554 (< 600) so caller rejects truncation.
    let short = read_sector_chain(&bytes, &fat, 0, sec_sz, 600, &cancel).expect("partial read");
    assert_eq!(short.len(), 554);

    // Sector starting completely past EOF still fails with "past end of file".
    let oob = read_sector_chain(&bytes, &fat, 2, sec_sz, 16, &cancel).unwrap_err();
    assert!(
        oob.to_string().contains("past end of file"),
        "unexpected error: {oob}"
    );
}
