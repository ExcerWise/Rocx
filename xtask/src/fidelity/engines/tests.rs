use super::*;

#[test]
fn run_with_timeout_drains_large_stdout_without_pipe_deadlock() {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args([
            "-NoProfile",
            "-Command",
            "[Console]::Out.Write('x' * 131072)",
        ]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", "head -c 131072 /dev/zero | tr '\\0' 'x'"]);
        c
    };

    let out = run_with_timeout(&mut cmd, Duration::from_secs(10))
        .expect("large stdout should drain without timing out");
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout.len() >= 131_072);
}
