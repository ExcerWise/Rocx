//! Compile per-language catalogs to sorted static slices for allocation-free lookups.
use std::{collections::BTreeMap, env, fmt::Write, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=desktop");
    let mut output = String::new();
    let mut arms = String::new();
    let mut paths: Vec<_> = fs::read_dir("desktop")
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.sort();
    for path in paths {
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let tag = path.file_stem().unwrap().to_str().unwrap();
        let name = format!(
            "DESKTOP_{}_KEYS",
            tag.replace('-', "_").to_ascii_uppercase()
        );
        let entries: BTreeMap<String, String> =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        writeln!(
            output,
            "/// Desktop messages sorted by key for {tag}.\npub const {name}: &[(&str,&str)] = &["
        )
        .unwrap();
        for (key, value) in entries {
            writeln!(output, "({key:?},{value:?}),").unwrap();
        }
        output.push_str("];\n");
        writeln!(arms, "{tag:?} => {name},").unwrap();
    }
    writeln!(output,"pub(super) fn entries(tag:&str)-> &'static [(&'static str,&'static str)] {{ match tag {{ {arms} _=> &[] }} }}").unwrap();
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("desktop.rs"),
        output,
    )
    .unwrap();
}
