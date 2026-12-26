use std::io::Read as _;
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;

use super::{DebPackageSpec, TarEntry, TarEntryKind, write_deb_package};

#[test]
fn builds_valid_ar_and_ustar_deb_package() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let out = std::env::temp_dir().join(format!("rocx-deb-test-{nanos}.deb"));
    let spec = DebPackageSpec {
        package_name: "rocx".to_owned(),
        version: "0.1.0".to_owned(),
        deb_arch: "amd64".to_owned(),
        maintainer: "Hefaistos68 <dev@hefaistos68.dev>".to_owned(),
        homepage: "https://rocx.dev".to_owned(),
        description: "Rocx document editor".to_owned(),
        data_entries: vec![
            TarEntry {
                path: "./usr/lib/rocx/rocx".to_owned(),
                kind: TarEntryKind::Regular {
                    mode: 0o755,
                    data: b"elf-bin".to_vec(),
                },
            },
            TarEntry {
                path: "./usr/bin/rocx".to_owned(),
                kind: TarEntryKind::Symlink {
                    target: "../lib/rocx/rocx".to_owned(),
                },
            },
        ],
    };
    write_deb_package(&spec, &out).expect("write .deb");
    let bytes = std::fs::read(&out).unwrap();
    assert!(bytes.starts_with(b"!<arch>\n"));

    // Walk `ar` members and verify order + decompressed control/data tar headers.
    let mut cursor = 8usize;
    let mut names = Vec::new();
    while cursor + 60 <= bytes.len() {
        let hdr = std::str::from_utf8(&bytes[cursor..cursor + 60]).unwrap();
        let name = hdr[..16].trim().to_owned();
        let size: usize = hdr[48..58].trim().parse().unwrap();
        let payload = &bytes[cursor + 60..cursor + 60 + size];
        names.push(name.clone());

        if name == "debian-binary" {
            assert_eq!(payload, b"2.0\n");
        } else if name == "control.tar.gz" {
            let mut dec = GzDecoder::new(payload);
            let mut tar = Vec::new();
            dec.read_to_end(&mut tar).unwrap();
            let txt = String::from_utf8_lossy(&tar);
            assert!(txt.contains("./control"));
            assert!(txt.contains("Package: rocx"));
            assert!(txt.contains("./postinst"));
        } else if name == "data.tar.gz" {
            let mut dec = GzDecoder::new(payload);
            let mut tar = Vec::new();
            dec.read_to_end(&mut tar).unwrap();
            // Verify ustar checksum on first header.
            let first_hdr = &tar[0..512];
            let expected_sum: u32 = first_hdr[..148]
                .iter()
                .chain(std::iter::repeat_n(&b' ', 8))
                .chain(first_hdr[156..512].iter())
                .map(|&b| u32::from(b))
                .sum();
            let stored_oct = std::str::from_utf8(&first_hdr[148..154]).unwrap();
            assert_eq!(u32::from_str_radix(stored_oct, 8).unwrap(), expected_sum);
            assert!(String::from_utf8_lossy(&tar).contains("elf-bin"));
        }
        cursor += 60 + size + (size % 2);
    }
    assert_eq!(
        names,
        vec!["debian-binary", "control.tar.gz", "data.tar.gz"]
    );

    let _ = std::fs::remove_file(&out);
}

#[test]
fn handles_long_ustar_paths_odd_ar_padding_and_limit_errors() {
    // Path > 100 bytes with valid slash split into prefix <= 155 and name <= 100.
    let long_prefix = format!("./usr/share/{}", "subdir/".repeat(12));
    let long_path = format!("{long_prefix}document-icon-512.png");
    assert!(long_path.len() > 100);
    let gz = super::build_tar_gz(&[TarEntry {
        path: long_path,
        kind: TarEntryKind::Regular {
            mode: 0o644,
            data: vec![b'x'; 512], // exact 512-byte multiple exercises rem == 0
        },
    }])
    .expect("build tar with ustar prefix split");
    assert!(!gz.is_empty());

    // Unsplittable > 255 byte path rejected.
    let too_long = format!("./{}", "a".repeat(260));
    assert!(
        super::build_tar_gz(&[TarEntry {
            path: too_long,
            kind: TarEntryKind::Directory { mode: 0o755 },
        }])
        .is_err()
    );

    // Symlink target > 100 bytes rejected.
    assert!(
        super::build_tar_gz(&[TarEntry {
            path: "./usr/bin/link".to_owned(),
            kind: TarEntryKind::Symlink {
                target: "x".repeat(101),
            },
        }])
        .is_err()
    );

    // ar member name > 16 bytes rejected; odd-length payload padded with '\n'.
    assert!(super::build_ar_archive(&[("more-than-sixteen-chars", b"a")]).is_err());
    let ar = super::build_ar_archive(&[("odd", b"abc")]).expect("odd ar member");
    assert!(ar.ends_with(b"abc\n"));
}
