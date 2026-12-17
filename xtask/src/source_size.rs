//! Advisory workspace source-size report. Keep generated and static data separate.
use std::io;
use std::path::Path;
use std::process::Command;

use serde::Serialize;

#[derive(Serialize)]
struct FileSize {
    path: String,
    category: &'static str,
    lines: usize,
    limit: Option<usize>,
    inline_tests: bool,
}

impl FileSize {
    fn needs_review(&self) -> bool {
        self.inline_tests || self.limit.is_some_and(|limit| self.lines > limit)
    }
}

fn classify(path: &str, source: &str) -> (&'static str, Option<usize>) {
    if path.split('/').any(|component| component == "tests")
        || path.ends_with("/tests.rs")
        || path.ends_with("_tests.rs")
    {
        ("tests", Some(1000))
    } else if source
        .lines()
        .take(5)
        .any(|line| line.contains("@generated"))
        || matches!(
            path,
            "crates/rocx-i18n/src/desktop_keys/english.rs"
                | "crates/rocx-i18n/src/desktop_keys/localized.rs"
                | "crates/rocx-commands/src/slots/registry.rs"
        )
    {
        ("data", None)
    } else if path.ends_with("/mod.rs") {
        ("module", Some(300))
    } else {
        ("production", Some(1000))
    }
}

pub(super) fn report(json: bool) -> io::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let output = Command::new("git")
        .current_dir(&root)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "*.rs",
        ])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    let paths = String::from_utf8(output.stdout).map_err(io::Error::other)?;
    let mut files = Vec::new();
    for path in paths.split_terminator('\0') {
        let file = root.join(path);
        if !file.try_exists()? {
            continue;
        }
        let source = std::fs::read_to_string(file)?;
        let (category, limit) = classify(path, &source);
        let inline_tests = source.lines().any(|line| {
            let line = line.trim();
            line.starts_with("mod tests {") || line.starts_with("pub(crate) mod tests {")
        });
        files.push(FileSize {
            path: path.to_owned(),
            category,
            lines: source.lines().count(),
            limit,
            inline_tests,
        });
    }
    files.sort_by_key(|file| std::cmp::Reverse(file.lines));
    if json {
        serde_json::to_writer(io::stdout().lock(), &files)?;
    } else {
        for category in ["production", "module", "tests", "data"] {
            let lines: usize = files
                .iter()
                .filter(|file| file.category == category)
                .map(|file| file.lines)
                .sum();
            println!("{category:12} {lines:8} lines");
        }
        for file in files.iter().filter(|file| file.needs_review()) {
            let note = if file.inline_tests {
                " (inline tests)"
            } else {
                ""
            };
            println!("{:6}  {:12} {}{note}", file.lines, file.category, file.path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
