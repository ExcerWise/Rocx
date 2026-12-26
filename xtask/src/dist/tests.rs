use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_install::{PlatformKind, read_embedded_payload_zip};

use super::{DistOptions, parse_dist_args, run_dist_in_repo};

#[test]
fn packaged_proof_notice_includes_its_local_references() {
    let files = super::notice_files(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap());
    let notice = include_str!("../../../crates/rocx-proof/NOTICE.md");
    for link in notice.split("](").skip(1) {
        let target = link.split_once(')').unwrap().0;
        if !target.starts_with("https://") {
            assert!(files.iter().any(|(name, _)| *name == target), "{target}");
        }
    }
}

#[test]
fn parses_dist_flags_and_packages_all_three_platforms_with_synthetic_bins() {
    let parsed = parse_dist_args(
        [
            "--target-os",
            "linux",
            "--skip-build",
            "--out-dir",
            "/tmp/d",
        ]
        .into_iter(),
    )
    .unwrap();
    assert_eq!(parsed.target_os, PlatformKind::Linux);
    assert!(parsed.skip_build);

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let temp = std::env::temp_dir().join(format!("rocx-xtask-dist-{nanos}"));
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();

    // Windows artifacts
    let win_bins = temp.join("win-bins");
    let win_out = temp.join("win-out");
    std::fs::create_dir_all(&win_bins).unwrap();
    for name in [
        "rocx.exe",
        "rocx-cli.exe",
        "rocx-sandbox-worker.exe",
        "rocx-installer.exe",
    ] {
        std::fs::write(win_bins.join(name), format!("MZ-{name}")).unwrap();
    }
    let win_artifacts = run_dist_in_repo(
        repo_root,
        &DistOptions {
            target_os: PlatformKind::Windows,
            skip_build: true,
            bin_dir: Some(win_bins),
            out_dir: Some(win_out.clone()),
        },
    )
    .expect("windows dist");
    assert_eq!(win_artifacts.len(), 2);
    assert!(
        read_embedded_payload_zip(&win_artifacts[0])
            .unwrap()
            .is_some()
    );
    assert!(win_out.join("SHA256SUMS.txt").is_file());

    // Linux artifacts
    let lin_bins = temp.join("lin-bins");
    let lin_out = temp.join("lin-out");
    std::fs::create_dir_all(&lin_bins).unwrap();
    for name in ["rocx", "rocx-cli", "rocx-sandbox-worker", "rocx-installer"] {
        std::fs::write(lin_bins.join(name), format!("ELF-{name}")).unwrap();
    }
    let lin_artifacts = run_dist_in_repo(
        repo_root,
        &DistOptions {
            target_os: PlatformKind::Linux,
            skip_build: true,
            bin_dir: Some(lin_bins.clone()),
            out_dir: Some(lin_out.clone()),
        },
    )
    .expect("linux dist");
    assert_eq!(lin_artifacts.len(), 2);
    assert!(lin_artifacts[1].extension().is_some_and(|e| e == "deb"));
    assert!(lin_out.join("SHA256SUMS.txt").is_file());

    // macOS bundle artifact
    let mac_out = temp.join("mac-out");
    let mac_artifacts = run_dist_in_repo(
        repo_root,
        &DistOptions {
            target_os: PlatformKind::Macos,
            skip_build: true,
            bin_dir: Some(lin_bins),
            out_dir: Some(mac_out.clone()),
        },
    )
    .expect("macos dist");
    assert_eq!(mac_artifacts.len(), 1);
    assert!(
        mac_out
            .join("Rocx.app")
            .join("Contents")
            .join("Info.plist")
            .is_file()
    );

    let sample = temp.join("size-check");
    std::fs::create_dir_all(sample.join("Contents")).unwrap();
    std::fs::write(sample.join("root"), b"abc").unwrap();
    std::fs::write(sample.join("Contents/app"), b"12345").unwrap();
    assert_eq!(super::bundle_bytes(&sample).unwrap(), 8);

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn classifies_transient_hdiutil_errors() {
    assert!(super::is_transient_hdiutil_error(
        "hdiutil: create failed - Resource busy"
    ));
    assert!(super::is_transient_hdiutil_error("RESOURCE BUSY"));
    assert!(super::is_transient_hdiutil_error(
        "disk image temporarily unavailable"
    ));
    assert!(!super::is_transient_hdiutil_error(
        "hdiutil: create failed - No such file or directory"
    ));
    assert!(!super::is_transient_hdiutil_error(""));
}

#[test]
fn retries_transient_failures_with_linear_backoff_until_success() {
    use std::time::Duration;

    let mut attempts = 0usize;
    let mut sleeps = Vec::new();
    let res = super::run_with_retry(
        5,
        Duration::from_secs(5),
        || {
            attempts += 1;
            if attempts < 3 {
                super::RetryOutcome::Transient(format!("busy #{attempts}"))
            } else {
                super::RetryOutcome::Ok
            }
        },
        |d| sleeps.push(d),
    );

    assert_eq!(res, Ok(()));
    assert_eq!(attempts, 3);
    assert_eq!(
        sleeps,
        vec![Duration::from_secs(5), Duration::from_secs(10)]
    );
}

#[test]
fn stops_immediately_on_fatal_error_and_exhausts_transient_retries() {
    use std::time::Duration;

    let mut fatal_attempts = 0usize;
    let mut fatal_sleeps = Vec::new();
    let fatal_res = super::run_with_retry(
        5,
        Duration::from_secs(5),
        || {
            fatal_attempts += 1;
            super::RetryOutcome::Fatal("bad arguments".to_owned())
        },
        |d| fatal_sleeps.push(d),
    );
    assert_eq!(fatal_res, Err("bad arguments".to_owned()));
    assert_eq!(fatal_attempts, 1);
    assert!(fatal_sleeps.is_empty());

    let mut exhausted_attempts = 0usize;
    let mut exhausted_sleeps = Vec::new();
    let exhausted_res = super::run_with_retry(
        3,
        Duration::from_secs(2),
        || {
            exhausted_attempts += 1;
            super::RetryOutcome::Transient(format!("busy #{exhausted_attempts}"))
        },
        |d| exhausted_sleeps.push(d),
    );
    assert_eq!(exhausted_res, Err("busy #3".to_owned()));
    assert_eq!(exhausted_attempts, 3);
    assert_eq!(
        exhausted_sleeps,
        vec![Duration::from_secs(2), Duration::from_secs(4)]
    );

    let mut zero_max_attempts = 0usize;
    let zero_res = super::run_with_retry(
        0,
        Duration::from_secs(1),
        || {
            zero_max_attempts += 1;
            super::RetryOutcome::Transient("still busy".to_owned())
        },
        |_| panic!("must not sleep when max_attempts clamps to 1"),
    );
    assert_eq!(zero_res, Err("still busy".to_owned()));
    assert_eq!(zero_max_attempts, 1);
}

#[test]
fn parse_dist_args_and_missing_binaries_handle_edge_cases() {
    assert!(parse_dist_args(["--help"].into_iter()).is_err());
    assert!(parse_dist_args(["-h"].into_iter()).is_err());
    assert!(parse_dist_args(["--target-os"].into_iter()).is_err());
    assert!(parse_dist_args(["--bin-dir"].into_iter()).is_err());
    assert!(parse_dist_args(["--out-dir"].into_iter()).is_err());
    assert!(parse_dist_args(["--target-os", "freebsd"].into_iter()).is_err());
    assert!(parse_dist_args(["--bogus"].into_iter()).is_err());

    let mac = parse_dist_args(["--target-os", "darwin", "--bin-dir", "bins"].into_iter()).unwrap();
    assert_eq!(mac.target_os, PlatformKind::Macos);
    assert_eq!(mac.bin_dir.as_deref(), Some(Path::new("bins")));

    let win = parse_dist_args(["--target-os", "WINDOWS"].into_iter()).unwrap();
    assert_eq!(win.target_os, PlatformKind::Windows);

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let missing_dir = std::env::temp_dir().join("rocx-dist-missing-bins-xyz");
    let err = run_dist_in_repo(
        repo_root,
        &DistOptions {
            target_os: PlatformKind::Windows,
            skip_build: true,
            bin_dir: Some(missing_dir),
            out_dir: Some(std::env::temp_dir().join("rocx-dist-missing-out-xyz")),
        },
    )
    .expect_err("missing built binaries must fail");
    assert!(err.contains("missing built binary"));
}
