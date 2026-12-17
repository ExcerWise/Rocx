mod android;
mod deb;
mod dict_pack;
mod dist;
mod fidelity;
mod icons;
mod layers;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("android") => match android::run_android_cli(args[1..].iter().map(String::as_str)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        },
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
        Some("fidelity") => match fidelity::run_fidelity_cli(args[1..].iter().map(String::as_str)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        },
        Some("dict-pack") => match dict_pack::run_dict_pack_cli(args[1..].iter().map(String::as_str)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        },
        Some(other) => {
            eprintln!("unknown xtask command or extra arguments: `{other}`");
            eprintln!("usage: cargo xtask <android|layers|dist|fidelity|dict-pack>");
            ExitCode::FAILURE
        }
        None => {
            eprintln!("usage: cargo xtask <android|layers|dist|fidelity|dict-pack>");
            ExitCode::FAILURE
        }
    }
}
