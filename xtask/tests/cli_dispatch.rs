use std::process::Command;

#[test]
fn xtask_binary_dispatches_help_layers_source_size_and_rejects_unknown_commands() {
    let exe = env!("CARGO_BIN_EXE_xtask");

    // No args and unknown subcommand exit non-zero with usage message.
    let empty = Command::new(exe).output().expect("run xtask no args");
    assert!(!empty.status.success());
    assert!(String::from_utf8_lossy(&empty.stderr).contains("usage:"));

    let unknown = Command::new(exe)
        .arg("not-a-subcommand")
        .output()
        .expect("run xtask unknown");
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown xtask command"));

    // Help / read-only subcommands execute cleanly.
    let layers = Command::new(exe)
        .arg("layers")
        .output()
        .expect("run xtask layers");
    assert!(layers.status.success());
    assert!(String::from_utf8_lossy(&layers.stdout).contains("layers: OK"));

    let src_size = Command::new(exe)
        .arg("source-size")
        .output()
        .expect("run xtask source-size");
    assert!(src_size.status.success());
    assert!(String::from_utf8_lossy(&src_size.stdout).contains("production"));

    let fid_help = Command::new(exe)
        .args(["fidelity", "--help"])
        .output()
        .expect("run xtask fidelity --help");
    assert!(fid_help.status.success());

    let dict_help = Command::new(exe)
        .args(["dict-pack", "--help"])
        .output()
        .expect("run xtask dict-pack --help");
    assert!(dict_help.status.success());

    let android_help = Command::new(exe)
        .args(["android", "--help"])
        .output()
        .expect("run xtask android --help");
    assert!(!android_help.status.success());
    assert!(String::from_utf8_lossy(&android_help.stderr).contains("usage:"));

    let dist_help = Command::new(exe)
        .args(["dist", "--help"])
        .output()
        .expect("run xtask dist --help");
    assert!(!dist_help.status.success());
    assert!(String::from_utf8_lossy(&dist_help.stderr).contains("usage:"));
}
