mod android;
#[cfg(feature = "bench")]
mod bench;
mod deb;
mod dict_pack;
mod dist;
mod fidelity;
mod icons;
mod layers;
mod source_size;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some(command @ ("i18n" | "verify")) => {
            let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../tools/{command}.py"));
            let mut python =
                std::process::Command::new(if cfg!(windows) { "python" } else { "python3" });
            if command == "verify"
                && let Ok(exe) = std::env::current_exe()
            {
                python.env("ROCX_XTASK_EXE", exe);
            }
            match python.arg(script).args(&args[1..]).status() {
                Ok(status) if status.success() => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => {
                    eprintln!("Could not run Python 3: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("android") => match android::run_android_cli(args[1..].iter().map(String::as_str)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        },
        Some("source-size") if args.len() == 1 || (args.len() == 2 && args[1] == "--json") => {
            match source_size::report(args.len() == 2) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("source-size failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("layers") if args.len() == 1 => match layers::run_layers_check() {
            Ok(()) => {
                println!("layers: OK");
                ExitCode::SUCCESS
            }
            Err(errors) => {
                for err in errors {
                    eprintln!("{err}");
                }
                ExitCode::FAILURE
            }
        },
        Some("dist") => match dist::parse_dist_args(args[1..].iter().map(String::as_str)) {
            Ok(opts) => match dist::run_dist(&opts) {
                Ok(artifacts) => {
                    for p in artifacts {
                        println!("dist: {}", p.display());
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("{err}");
                    ExitCode::FAILURE
                }
            },
            Err(msg) => {
                eprintln!("{msg}");
                ExitCode::FAILURE
            }
        },
        Some("fidelity") => {
            match fidelity::run_fidelity_cli(args[1..].iter().map(String::as_str)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("{err}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("dict-pack") => {
            match dict_pack::run_dict_pack_cli(args[1..].iter().map(String::as_str)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("{err}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("bench") => run_bench_subcommand(&args[1..]),
        Some(other) => {
            eprintln!("unknown xtask command or extra arguments: `{other}`");
            eprintln!(
                "usage: cargo xtask <verify|i18n|android|layers|source-size|dist|fidelity|dict-pack|bench>"
            );
            ExitCode::FAILURE
        }
        None => {
            eprintln!(
                "usage: cargo xtask <verify|i18n|android|layers|source-size|dist|fidelity|dict-pack|bench>"
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(feature = "bench")]
fn run_bench_subcommand(args: &[String]) -> ExitCode {
    match bench::run_bench_cli(args.iter().map(String::as_str)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("bench: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(feature = "bench"))]
fn run_bench_subcommand(_args: &[String]) -> ExitCode {
    eprintln!(
        "bench requires `--features bench` (e.g. `cargo run --release --locked -p xtask --features bench -- bench ...`)"
    );
    ExitCode::FAILURE
}
