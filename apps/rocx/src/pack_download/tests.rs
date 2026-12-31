use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;

use rocx_proof::{
    BundleMemberSpec, DownloadablePackFile, DownloadablePackSpec, PackFileRole, PackKind,
};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::{
    DownloadedPackPayload, PackDownloadError, PackHttpFetcher, UreqPackFetcher,
    download_and_prepare_pack, download_and_prepare_pack_filtered,
};

struct MockFetcher {
    responses: BTreeMap<String, Result<Vec<u8>, PackDownloadError>>,
}

impl MockFetcher {
    fn new() -> Self {
        Self {
            responses: BTreeMap::new(),
        }
    }

    fn insert(&mut self, url: &str, bytes: &[u8]) {
        self.responses.insert(url.to_owned(), Ok(bytes.to_vec()));
    }

    fn insert_err(&mut self, url: &str, err: PackDownloadError) {
        self.responses.insert(url.to_owned(), Err(err));
    }
}

impl PackHttpFetcher for MockFetcher {
    fn fetch_bounded(&self, url: &str, max_bytes: usize) -> Result<Vec<u8>, PackDownloadError> {
        match self.responses.get(url) {
            Some(Ok(bytes)) if bytes.len() > max_bytes => Err(PackDownloadError::SizeLimit(
                format!("exceeded {max_bytes}"),
            )),
            Some(Ok(bytes)) => Ok(bytes.clone()),
            Some(Err(PackDownloadError::Http(msg))) => Err(PackDownloadError::Http(msg.clone())),
            Some(Err(PackDownloadError::SizeLimit(msg))) => {
                Err(PackDownloadError::SizeLimit(msg.clone()))
            }
            Some(Err(PackDownloadError::UntrustedUrl(msg))) => {
                Err(PackDownloadError::UntrustedUrl(msg.clone()))
            }
            Some(Err(PackDownloadError::IntegrityMismatch {
                url,
                expected,
                actual,
            })) => Err(PackDownloadError::IntegrityMismatch {
                url: url.clone(),
                expected: expected.clone(),
                actual: actual.clone(),
            }),
            Some(Err(PackDownloadError::InvalidPack(msg))) => {
                Err(PackDownloadError::InvalidPack(msg.clone()))
            }
            None => Err(PackDownloadError::Http(format!("missing mock for {url}"))),
        }
    }
}

fn sha256_leak(bytes: &[u8]) -> &'static str {
    Box::leak(const_hex::encode(Sha256::digest(bytes)).into_boxed_str())
}

#[test]
fn download_and_prepare_pack_handles_valid_dictionary_and_iso_thesaurus() {
    let aff_bytes = b"SET UTF-8\nTRY aeiou\n";
    let dic_bytes = b"2\ndom\nszybki\n";
    let aff_url = "https://raw.githubusercontent.com/wooorm/dictionaries/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/pl/index.aff";
    let dic_url = "https://raw.githubusercontent.com/wooorm/dictionaries/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/pl/index.dic";

    let dict_spec = DownloadablePackSpec {
        id: "dict-pl-PL",
        language: "pl-PL",
        display_name: "Polish",
        kind: PackKind::Dictionary,
        license: "MPL-2.0",
        upstream: "sjp.pl",
        approx_size_kb: 1,
        files: Box::leak(
            vec![
                DownloadablePackFile {
                    role: PackFileRole::Aff,
                    url: aff_url,
                    sha256: sha256_leak(aff_bytes),
                },
                DownloadablePackFile {
                    role: PackFileRole::Dic,
                    url: dic_url,
                    sha256: sha256_leak(dic_bytes),
                },
            ]
            .into_boxed_slice(),
        ),
        members: &[],
    };
    let mut fetcher = MockFetcher::new();
    fetcher.insert(aff_url, aff_bytes);
    fetcher.insert(dic_url, dic_bytes);

    let payload = download_and_prepare_pack(&fetcher, &dict_spec).expect("valid dict");
    match payload {
        DownloadedPackPayload::Dictionary {
            language,
            aff,
            dic,
            word_count,
        } => {
            assert_eq!(language.as_str(), "pl-PL");
            assert!(aff.contains("SET UTF-8"));
            assert!(dic.contains("szybki"));
            assert_eq!(word_count, 2);
        }
        _ => panic!("expected dictionary payload"),
    }

    let dat_bytes = b"ISO8859-1\nr\xE1pido|1\n(-)|veloz|lento (antonym)\n";
    let dat_url = "https://raw.githubusercontent.com/LibreOffice/dictionaries/79195b017e6d70151337856c59e7d13d311d6630/es/th_es_v2.dat";
    let thes_spec = DownloadablePackSpec {
        id: "thes-es",
        language: "es",
        display_name: "Spanish Thesaurus",
        kind: PackKind::Thesaurus,
        license: "LGPL-2.1",
        upstream: "OpenThesaurus-es",
        approx_size_kb: 1,
        files: Box::leak(
            vec![DownloadablePackFile {
                role: PackFileRole::ThesaurusDat,
                url: dat_url,
                sha256: sha256_leak(dat_bytes),
            }]
            .into_boxed_slice(),
        ),
        members: &[],
    };
    fetcher.insert(dat_url, dat_bytes);
    let thes_payload = download_and_prepare_pack(&fetcher, &thes_spec).expect("valid iso thes");
    match thes_payload {
        DownloadedPackPayload::Thesaurus {
            language,
            dat,
            headword_count,
        } => {
            assert_eq!(language.as_str(), "es");
            assert!(dat.starts_with("UTF-8\n"));
            assert!(dat.contains("rápido|1"));
            assert_eq!(headword_count, 1);
        }
        _ => panic!("expected thesaurus payload"),
    }
}

#[test]
fn download_and_prepare_pack_rejects_integrity_network_size_and_malformed_failures() {
    let aff_bytes = b"SET UTF-8\n";
    let bad_dic_bytes: &[u8] = &[0xFF, 0xFE, 0xFD];
    let aff_url = "https://raw.githubusercontent.com/wooorm/dictionaries/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/de/index.aff";
    let dic_url = "https://raw.githubusercontent.com/wooorm/dictionaries/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/de/index.dic";

    let dict_spec = DownloadablePackSpec {
        id: "dict-de-DE",
        language: "de-DE",
        display_name: "German",
        kind: PackKind::Dictionary,
        license: "GPL-2.0 / GPL-3.0",
        upstream: "igerman98",
        approx_size_kb: 1,
        files: Box::leak(
            vec![
                DownloadablePackFile {
                    role: PackFileRole::Aff,
                    url: aff_url,
                    sha256: sha256_leak(aff_bytes),
                },
                DownloadablePackFile {
                    role: PackFileRole::Dic,
                    url: dic_url,
                    sha256: sha256_leak(bad_dic_bytes),
                },
            ]
            .into_boxed_slice(),
        ),
        members: &[],
    };

    let mut fetcher = MockFetcher::new();
    fetcher.insert_err(aff_url, PackDownloadError::Http("timeout".to_owned()));
    assert!(matches!(
        download_and_prepare_pack(&fetcher, &dict_spec),
        Err(PackDownloadError::Http(_))
    ));

    // Corrupted or truncated .aff fails integrity check before decoding.
    fetcher.insert(aff_url, b"SET UTF-8");
    fetcher.insert(dic_url, bad_dic_bytes);
    assert!(matches!(
        download_and_prepare_pack(&fetcher, &dict_spec),
        Err(PackDownloadError::IntegrityMismatch { .. })
    ));

    // Size limit error bubbles up.
    fetcher.insert(aff_url, aff_bytes);
    fetcher.insert_err(
        dic_url,
        PackDownloadError::SizeLimit("too large".to_owned()),
    );
    assert!(matches!(
        download_and_prepare_pack(&fetcher, &dict_spec),
        Err(PackDownloadError::SizeLimit(_))
    ));

    // Matching digest with invalid UTF-8 .dic still fails Hunspell decoding.
    fetcher.insert(dic_url, bad_dic_bytes);
    assert!(matches!(
        download_and_prepare_pack(&fetcher, &dict_spec),
        Err(PackDownloadError::InvalidPack(_))
    ));

    // Valid-looking truncated thesaurus fails integrity mismatch before parsing.
    let dat_url = "https://raw.githubusercontent.com/LibreOffice/dictionaries/79195b017e6d70151337856c59e7d13d311d6630/de/th_de_DE_v2.dat";
    let expected_dat = b"UTF-8\nschnell|1\n(adj)|rasch\n";
    let thes_spec = DownloadablePackSpec {
        id: "thes-de",
        language: "de",
        display_name: "German Thesaurus",
        kind: PackKind::Thesaurus,
        license: "LGPL-2.1+ / CC-BY-SA",
        upstream: "OpenThesaurus",
        approx_size_kb: 1,
        files: Box::leak(
            vec![DownloadablePackFile {
                role: PackFileRole::ThesaurusDat,
                url: dat_url,
                sha256: sha256_leak(expected_dat),
            }]
            .into_boxed_slice(),
        ),
        members: &[],
    };
    fetcher.insert(dat_url, b"UTF-8\n");
    assert!(matches!(
        download_and_prepare_pack(&fetcher, &thes_spec),
        Err(PackDownloadError::IntegrityMismatch { .. })
    ));

    let bad_url_spec = DownloadablePackSpec {
        id: "bad-url",
        language: "de",
        display_name: "Bad",
        kind: PackKind::Thesaurus,
        license: "MIT",
        upstream: "Test",
        approx_size_kb: 1,
        files: &[DownloadablePackFile {
            role: PackFileRole::ThesaurusDat,
            url: "https://evil.example.com/bad.dat",
            sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        }],
        members: &[],
    };
    let real = UreqPackFetcher::new();
    assert!(matches!(
        download_and_prepare_pack(&real, &bad_url_spec),
        Err(PackDownloadError::UntrustedUrl(_))
    ));
}

fn build_test_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, data) in entries {
            writer.start_file(*name, opts).expect("start zip file");
            writer.write_all(data).expect("write zip data");
        }
        writer.finish().expect("finish zip");
    }
    cursor.into_inner()
}

#[test]
fn download_and_prepare_pack_handles_valid_bundle_and_rejects_unsafe_archives() {
    let zip_url = "https://raw.githubusercontent.com/ExcerWise/rocx-dictionaries/0000000000000000000000000000000000000000/packs/test.zip";
    let valid_zip = build_test_zip(&[
        ("manifest.json", b"{}"),
        ("ATTRIBUTION.md", b"# Attr"),
        ("yrl-BR.aff", b"SET UTF-8\n"),
        ("yrl-BR.dic", b"1\nparana\n"),
        ("gug.aff", b"SET UTF-8\n"),
        ("gug.dic", b"1\nanduti\n"),
    ]);
    let members: &'static [BundleMemberSpec] = &[
        BundleMemberSpec {
            language: "yrl-BR",
            display_name: "Nheengatu",
        },
        BundleMemberSpec {
            language: "gug",
            display_name: "Guaraní",
        },
    ];
    let spec = DownloadablePackSpec {
        id: "pack-test-bundle",
        language: "mul",
        display_name: "Test Bundle",
        kind: PackKind::DictionaryBundle,
        license: "CC-BY-SA-4.0",
        upstream: "Test",
        approx_size_kb: 1,
        files: Box::leak(
            vec![DownloadablePackFile {
                role: PackFileRole::BundleZip,
                url: zip_url,
                sha256: sha256_leak(&valid_zip),
            }]
            .into_boxed_slice(),
        ),
        members,
    };
    let mut fetcher = MockFetcher::new();
    fetcher.insert(zip_url, &valid_zip);

    let payload = download_and_prepare_pack(&fetcher, &spec).expect("valid bundle");
    match payload {
        DownloadedPackPayload::DictionaryBundle { entries } => {
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].language.as_str(), "yrl-BR");
            assert_eq!(entries[0].word_count, 1);
            assert_eq!(entries[1].language.as_str(), "gug");
        }
        _ => panic!("expected DictionaryBundle payload"),
    }

    for bad_zip in [
        build_test_zip(&[("../evil.dic", b"1\nfoo\n")]),
        build_test_zip(&[("unexpected.txt", b"nope")]),
        build_test_zip(&[
            ("yrl-BR.aff", b"SET UTF-8\n"),
            ("yrl-BR.dic", b"1\nparana\n"),
        ]),
        build_test_zip(&[
            ("yrl-BR.aff", b"SET UTF-8\n"),
            ("yrl-BR.dic", b"1\nparana\n"),
            ("gug.aff", b"SET UTF-8\n"),
            ("gug.dic", b"1\nanduti\n"),
            ("kgp-BR.aff", b"SET UTF-8\n"),
            ("kgp-BR.dic", b"1\nvinh\n"),
        ]),
    ] {
        let bad_spec = DownloadablePackSpec {
            files: Box::leak(
                vec![DownloadablePackFile {
                    role: PackFileRole::BundleZip,
                    url: zip_url,
                    sha256: sha256_leak(&bad_zip),
                }]
                .into_boxed_slice(),
            ),
            ..spec
        };
        fetcher.insert(zip_url, &bad_zip);
        assert!(matches!(
            download_and_prepare_pack(&fetcher, &bad_spec),
            Err(PackDownloadError::InvalidPack(_))
        ));
    }

    let real_zip_path =
        std::path::Path::new(r"P:\source\Rocx-dictionaries\packs\br-indigenous-v1.zip");
    if real_zip_path.is_file() {
        let real_bytes = std::fs::read(real_zip_path).expect("read local br-indigenous-v1.zip");
        let spec_live =
            rocx_proof::find_catalog_pack("pack-br-indigenous").expect("pack-br-indigenous");
        let mut real_fetcher = MockFetcher::new();
        real_fetcher.insert(spec_live.files[0].url, &real_bytes);
        let live_payload =
            download_and_prepare_pack(&real_fetcher, spec_live).expect("real bundle valid");
        match live_payload {
            DownloadedPackPayload::DictionaryBundle { entries } => {
                assert_eq!(entries.len(), spec_live.members.len());
            }
            _ => panic!("expected DictionaryBundle"),
        }
    }

    let real_na_zip =
        std::path::Path::new(r"P:\source\Rocx-dictionaries\packs\na-indigenous-v1.zip");
    if real_na_zip.is_file() {
        let real_bytes = std::fs::read(real_na_zip).expect("read local na-indigenous-v1.zip");
        let spec_na =
            rocx_proof::find_catalog_pack("pack-na-indigenous").expect("pack-na-indigenous");
        let mut real_fetcher = MockFetcher::new();
        real_fetcher.insert(spec_na.files[0].url, &real_bytes);

        let full_payload =
            download_and_prepare_pack(&real_fetcher, spec_na).expect("real NA bundle valid");
        match full_payload {
            DownloadedPackPayload::DictionaryBundle { entries } => {
                assert_eq!(entries.len(), spec_na.members.len());
            }
            _ => panic!("expected DictionaryBundle"),
        }

        let subset: BTreeSet<String> = ["nv-US".to_owned(), "chr-US".to_owned()]
            .into_iter()
            .collect();
        let sub_payload = download_and_prepare_pack_filtered(&real_fetcher, spec_na, Some(&subset))
            .expect("filtered NA subset valid");
        match sub_payload {
            DownloadedPackPayload::DictionaryBundle { entries } => {
                let langs: Vec<&str> = entries.iter().map(|e| e.language.as_str()).collect();
                assert_eq!(langs, vec!["chr-US", "nv-US"]);
                assert!(entries.iter().all(|e| e.word_count >= 500));
            }
            _ => panic!("expected filtered DictionaryBundle"),
        }
    }
}

#[test]
fn download_and_prepare_pack_filtered_validates_selection_and_integrity() {
    let zip_url = "https://raw.githubusercontent.com/ExcerWise/rocx-dictionaries/0000000000000000000000000000000000000000/packs/filter-test.zip";
    let valid_zip = build_test_zip(&[
        ("nv-US.aff", b"SET UTF-8\n"),
        ("nv-US.dic", b"1\nabid\n"),
        ("chr-US.aff", b"SET UTF-8\n"),
        ("chr-US.dic", b"1\n\xE1\x8E\xA0\xE1\x8E\xA2\n"),
    ]);
    let members: &'static [BundleMemberSpec] = &[
        BundleMemberSpec {
            language: "nv-US",
            display_name: "Navajo",
        },
        BundleMemberSpec {
            language: "chr-US",
            display_name: "Cherokee",
        },
    ];
    let spec = DownloadablePackSpec {
        id: "pack-filter-test",
        language: "mul",
        display_name: "Filter Test",
        kind: PackKind::DictionaryBundle,
        license: "CC-BY-SA-4.0",
        upstream: "Test",
        approx_size_kb: 1,
        files: Box::leak(
            vec![DownloadablePackFile {
                role: PackFileRole::BundleZip,
                url: zip_url,
                sha256: sha256_leak(&valid_zip),
            }]
            .into_boxed_slice(),
        ),
        members,
    };
    let mut fetcher = MockFetcher::new();
    fetcher.insert(zip_url, &valid_zip);

    let empty: BTreeSet<String> = BTreeSet::new();
    assert!(matches!(
        download_and_prepare_pack_filtered(&fetcher, &spec, Some(&empty)),
        Err(PackDownloadError::InvalidPack(_))
    ));

    let unknown: BTreeSet<String> = ["zz-ZZ".to_owned()].into_iter().collect();
    assert!(matches!(
        download_and_prepare_pack_filtered(&fetcher, &spec, Some(&unknown)),
        Err(PackDownloadError::InvalidPack(_))
    ));

    let one: BTreeSet<String> = ["chr-US".to_owned()].into_iter().collect();
    let ok =
        download_and_prepare_pack_filtered(&fetcher, &spec, Some(&one)).expect("single subset");
    match ok {
        DownloadedPackPayload::DictionaryBundle { entries } => {
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].language.as_str(), "chr-US");
        }
        _ => panic!("expected DictionaryBundle"),
    }

    fetcher.insert(zip_url, b"corrupted");
    assert!(matches!(
        download_and_prepare_pack_filtered(&fetcher, &spec, Some(&one)),
        Err(PackDownloadError::IntegrityMismatch { .. })
    ));
}

#[test]
fn pack_download_rejects_missing_roles_bad_zips_and_duplicate_or_incomplete_entries() {
    let fetcher = MockFetcher::new();
    let base = DownloadablePackSpec {
        id: "pack-edge",
        language: "en-US",
        display_name: "Edge",
        kind: PackKind::Dictionary,
        license: "MIT",
        upstream: "Test",
        approx_size_kb: 1,
        files: &[],
        members: &[],
    };
    // Missing .aff, missing .dic, missing .dat, empty bundle members, missing bundle zip, bad BCP-47.
    assert!(matches!(
        download_and_prepare_pack(&fetcher, &base),
        Err(PackDownloadError::InvalidPack(_))
    ));
    assert!(matches!(
        download_and_prepare_pack(
            &fetcher,
            &DownloadablePackSpec {
                language: "!!!invalid",
                ..base
            }
        ),
        Err(PackDownloadError::InvalidPack(_))
    ));
    assert!(matches!(
        download_and_prepare_pack(
            &fetcher,
            &DownloadablePackSpec {
                kind: PackKind::Thesaurus,
                ..base
            }
        ),
        Err(PackDownloadError::InvalidPack(_))
    ));
    assert!(matches!(
        download_and_prepare_pack(
            &fetcher,
            &DownloadablePackSpec {
                kind: PackKind::DictionaryBundle,
                ..base
            }
        ),
        Err(PackDownloadError::InvalidPack(_))
    ));

    let members: &'static [BundleMemberSpec] = &[BundleMemberSpec {
        language: "gug",
        display_name: "Guarani",
    }];
    assert!(matches!(
        download_and_prepare_pack(
            &fetcher,
            &DownloadablePackSpec {
                kind: PackKind::DictionaryBundle,
                members,
                ..base
            }
        ),
        Err(PackDownloadError::InvalidPack(_))
    ));

    // Direct zip helper edge cases: invalid zip, dir entry, symlink mode, duplicate component, incomplete pair.
    assert!(super::extract_bundle_pairs(b"not a zip").is_err());
    assert!(super::is_zip_symlink(Some(0o120777)));
    assert!(!super::is_zip_symlink(Some(0o100644)));

    let mut dir_cursor = std::io::Cursor::new(Vec::new());
    {
        let mut w = ZipWriter::new(&mut dir_cursor);
        let opts = SimpleFileOptions::default();
        w.add_directory("sub/", opts).expect("add dir");
        w.finish().expect("finish");
    }
    assert!(super::extract_bundle_pairs(&dir_cursor.into_inner()).is_err());

    let dup_zip = build_test_zip(&[("gug.aff", b"SET UTF-8\n"), ("GUG.aff", b"SET UTF-8\n")]);
    assert!(super::extract_bundle_pairs(&dup_zip).is_err());

    let incomplete_zip = build_test_zip(&[("gug.aff", b"SET UTF-8\n")]);
    let pairs = super::extract_bundle_pairs(&incomplete_zip).expect("extract incomplete");
    assert!(
        super::validate_bundle_entries(
            &DownloadablePackSpec {
                kind: PackKind::DictionaryBundle,
                members,
                ..base
            },
            pairs,
            None,
        )
        .is_err()
    );

    let default_real = UreqPackFetcher::default();
    assert!(matches!(
        default_real.fetch_bounded("http://evil.invalid/x", 1024),
        Err(PackDownloadError::UntrustedUrl(_))
    ));
}
