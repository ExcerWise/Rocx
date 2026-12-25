#![forbid(unsafe_code)]

//! PowerToys-style batch rename engine with instant preview, safe regex captures,
//! enumeration tokens, file-timestamp variables, text casing, collision checks,
//! and two-phase rollback-safe execution.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use rocx_commands::PathSandbox;
use rocx_commands::regex_engine::{CompiledRegex, RegexSpanMatch};
use rocx_contracts::FindMatchMode;

const MAX_FILENAME_LEN: usize = 200;
const MAX_REPLACE_MATCHES: usize = 256;

/// Target portion of each filename transformed by search/replace and text formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenameApplyTo {
    #[default]
    FilenameOnly,
    ExtensionOnly,
    FilenameAndExtension,
}

impl RenameApplyTo {
    pub const ALL: [Self; 3] = [
        Self::FilenameOnly,
        Self::ExtensionOnly,
        Self::FilenameAndExtension,
    ];

    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::FilenameOnly => "documentLibrary.rename.applyFilenameOnly",
            Self::ExtensionOnly => "documentLibrary.rename.applyExtensionOnly",
            Self::FilenameAndExtension => "documentLibrary.rename.applyBoth",
        }
    }
}

/// Optional case transformation applied to the targeted filename segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenameTextFormat {
    #[default]
    None,
    Lowercase,
    Uppercase,
    TitleCase,
    CapitalizeEachWord,
}

impl RenameTextFormat {
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Lowercase,
        Self::Uppercase,
        Self::TitleCase,
        Self::CapitalizeEachWord,
    ];

    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::None => "documentLibrary.rename.formatNone",
            Self::Lowercase => "documentLibrary.rename.formatLower",
            Self::Uppercase => "documentLibrary.rename.formatUpper",
            Self::TitleCase => "documentLibrary.rename.formatTitle",
            Self::CapitalizeEachWord => "documentLibrary.rename.formatCapitalizeWords",
        }
    }
}

/// User-controlled options matching Microsoft PowerToys PowerRename.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BatchRenameOptions {
    pub search: String,
    pub replace: String,
    pub use_regex: bool,
    pub match_all: bool,
    pub case_sensitive: bool,
    pub apply_to: RenameApplyTo,
    pub formatting: RenameTextFormat,
    pub enumerate_items: bool,
}

/// Single candidate file shown in the batch rename dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRenameEntry {
    pub path: PathBuf,
    pub original_name: String,
    pub modified_secs: Option<i64>,
    pub included: bool,
}

/// Preview conflict category for an included file row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameConflict {
    InvalidName,
    AlreadyExists,
    DuplicateInBatch,
}

impl RenameConflict {
    #[must_use]
    pub const fn label_key(&self) -> &'static str {
        match self {
            Self::InvalidName => "documentLibrary.rename.conflictInvalid",
            Self::AlreadyExists => "documentLibrary.rename.conflictExists",
            Self::DuplicateInBatch => "documentLibrary.rename.conflictDuplicate",
        }
    }
}

/// Computed preview line for one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRenamePreviewRow {
    pub from: PathBuf,
    pub to: PathBuf,
    pub original_name: String,
    pub new_name: String,
    pub included: bool,
    pub changed: bool,
    pub conflict: Option<RenameConflict>,
    pub broken_references: Vec<PathBuf>,
}

/// Full instant-preview computation result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchRenamePreview {
    pub rows: Vec<BatchRenamePreviewRow>,
    pub regex_error: Option<String>,
    pub changed_count: usize,
    pub conflict_count: usize,
}

impl BatchRenamePreview {
    /// Returns `true` when at least one included file changes and zero conflicts exist.
    #[must_use]
    pub fn can_execute(&self) -> bool {
        self.regex_error.is_none() && self.changed_count > 0 && self.conflict_count == 0
    }
}

fn split_name_ext(name: &str) -> (&str, Option<&str>) {
    // Preserve leading-dot names without treating them purely as extensions.
    if let Some(dot) = name.rfind('.')
        && dot > 0
        && dot + 1 < name.len()
    {
        return (&name[..dot], Some(&name[dot + 1..]));
    }
    (name, None)
}

fn join_name_ext(stem: &str, ext: Option<&str>) -> String {
    match ext {
        Some(ext) if !ext.is_empty() => format!("{stem}.{ext}"),
        _ => stem.to_owned(),
    }
}

fn path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if cfg!(windows) {
        raw.replace('/', "\\").to_lowercase()
    } else {
        raw.into_owned()
    }
}

fn is_windows_reserved_name(name: &str) -> bool {
    let (stem, _) = split_name_ext(name);
    let upper = stem.trim_end_matches([' ', '.']).to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn is_valid_target_filename(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.ends_with([' ', '.'])
        && name.len() <= MAX_FILENAME_LEN
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
        && !is_windows_reserved_name(name)
}

#[derive(Clone, Copy)]
struct CounterSpec {
    padding: usize,
    start: i64,
    increment: i64,
}

impl Default for CounterSpec {
    fn default() -> Self {
        Self {
            padding: 1,
            start: 1,
            increment: 1,
        }
    }
}

fn parse_counter_spec(inner: &str) -> CounterSpec {
    let mut spec = CounterSpec::default();
    for part in inner.split(',') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let val = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "padding" => {
                if let Ok(p) = val.parse::<usize>() {
                    spec.padding = p.clamp(1, 16);
                }
            }
            "start" => {
                if let Ok(s) = val.parse::<i64>() {
                    spec.start = s;
                }
            }
            "increment" => {
                if let Ok(inc) = val.parse::<i64>() {
                    spec.increment = inc;
                }
            }
            _ => {}
        }
    }
    spec
}

fn expand_counter_tokens(template: &str, index: usize) -> (String, bool) {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    let mut used = false;
    while let Some(pos) = rest.find("${") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        if let Some(close) = after.find('}') {
            let spec = parse_counter_spec(&after[..close]);
            let value = spec
                .start
                .saturating_add((index as i64).saturating_mul(spec.increment));
            out.push_str(&format!("{value:0width$}", width = spec.padding));
            used = true;
            rest = &after[close + 1..];
        } else {
            out.push_str("${");
            rest = after;
        }
    }
    out.push_str(rest);
    (out, used)
}

fn unix_secs_to_ymdhms(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400) as u32;
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;
    // Howard Hinnant civil_from_days algorithm (UTC, pure std).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y + i64::from(month <= 2);
    (year, month, day, hour, minute, second)
}

fn expand_date_tokens(template: &str, modified_secs: Option<i64>) -> String {
    let Some(secs) = modified_secs else {
        return template.to_owned();
    };
    let (y, mo, d, h, mi, s) = unix_secs_to_ymdhms(secs);
    let yy = y.rem_euclid(100);
    template
        .replace("$YYYY", &format!("{y:04}"))
        .replace("$YY", &format!("{yy:02}"))
        .replace("$MM", &format!("{mo:02}"))
        .replace("$M", &mo.to_string())
        .replace("$DD", &format!("{d:02}"))
        .replace("$D", &d.to_string())
        .replace("$hh", &format!("{h:02}"))
        .replace("$mm", &format!("{mi:02}"))
        .replace("$ss", &format!("{s:02}"))
}

fn expand_regex_captures(template: &str, haystack: &str, m: &RegexSpanMatch) -> String {
    let mut out = String::with_capacity(template.len());
    let bytes = template.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'$' {
                out.push('$');
                i += 2;
                continue;
            }
            if next.is_ascii_digit() {
                let idx = (next - b'0') as usize;
                if let Some((start, end)) = m.group(idx)
                    && let Some(slice) = haystack.get(start..end)
                {
                    out.push_str(slice);
                }
                i += 2;
                continue;
            }
        }
        let ch = template[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn apply_text_format(text: &str, fmt: RenameTextFormat) -> String {
    match fmt {
        RenameTextFormat::None => text.to_owned(),
        RenameTextFormat::Lowercase => text.to_lowercase(),
        RenameTextFormat::Uppercase => text.to_uppercase(),
        RenameTextFormat::TitleCase => {
            let mut out = String::with_capacity(text.len());
            let mut first = true;
            for ch in text.chars() {
                if first && ch.is_alphabetic() {
                    for u in ch.to_uppercase() {
                        out.push(u);
                    }
                    first = false;
                } else {
                    for l in ch.to_lowercase() {
                        out.push(l);
                    }
                    if ch.is_alphabetic() {
                        first = false;
                    }
                }
            }
            out
        }
        RenameTextFormat::CapitalizeEachWord => {
            let mut out = String::with_capacity(text.len());
            let mut new_word = true;
            for ch in text.chars() {
                if ch.is_alphanumeric() {
                    if new_word {
                        for u in ch.to_uppercase() {
                            out.push(u);
                        }
                    } else {
                        for l in ch.to_lowercase() {
                            out.push(l);
                        }
                    }
                    new_word = false;
                } else {
                    out.push(ch);
                    new_word = true;
                }
            }
            out
        }
    }
}

fn replace_segment(
    segment: &str,
    matcher: Option<&CompiledRegex>,
    options: &BatchRenameOptions,
    modified_secs: Option<i64>,
    enum_index: usize,
) -> (String, bool) {
    let Some(matcher) = matcher else {
        return (segment.to_owned(), false);
    };
    let max_hits = if options.match_all {
        MAX_REPLACE_MATCHES
    } else {
        1
    };
    let mut steps = 0usize;
    let Ok((matches, _)) = matcher.find_iter_bounded(segment, max_hits, &mut steps) else {
        return (segment.to_owned(), false);
    };
    if matches.is_empty() {
        return (segment.to_owned(), false);
    }
    let mut out = String::with_capacity(segment.len());
    let mut cursor = 0usize;
    let mut used_counter = false;
    for m in matches {
        if m.start < cursor || m.end > segment.len() {
            continue;
        }
        out.push_str(&segment[cursor..m.start]);
        let mut rep = if options.use_regex {
            expand_regex_captures(&options.replace, segment, &m)
        } else {
            options.replace.clone()
        };
        rep = expand_date_tokens(&rep, modified_secs);
        if options.enumerate_items {
            let (expanded, used) = expand_counter_tokens(&rep, enum_index);
            rep = expanded;
            used_counter |= used;
        }
        out.push_str(&rep);
        cursor = m.end;
    }
    out.push_str(&segment[cursor..]);
    (out, used_counter)
}

fn transform_filename(
    original_name: &str,
    matcher: Option<&CompiledRegex>,
    options: &BatchRenameOptions,
    modified_secs: Option<i64>,
    enum_index: usize,
) -> String {
    let (stem, ext) = split_name_ext(original_name);
    let (mut next_name, used_counter) = match options.apply_to {
        RenameApplyTo::FilenameOnly => {
            let (mut s, used) = replace_segment(stem, matcher, options, modified_secs, enum_index);
            s = apply_text_format(&s, options.formatting);
            (join_name_ext(&s, ext), used)
        }
        RenameApplyTo::ExtensionOnly => {
            let next_ext = ext.map(|e| {
                let (ne, used) = replace_segment(e, matcher, options, modified_secs, enum_index);
                (apply_text_format(&ne, options.formatting), used)
            });
            match next_ext {
                Some((e, used)) => (join_name_ext(stem, Some(&e)), used),
                None => (stem.to_owned(), false),
            }
        }
        RenameApplyTo::FilenameAndExtension => {
            let (mut full, used) =
                replace_segment(original_name, matcher, options, modified_secs, enum_index);
            full = apply_text_format(&full, options.formatting);
            (full, used)
        }
    };
    // Match PowerToys: when Enumerate items is checked without an explicit `${...}` token,
    // append ` (1)`, ` (2)`, ... before the extension.
    if options.enumerate_items && !used_counter && next_name != original_name {
        let (ns, ne) = split_name_ext(&next_name);
        let suffixed = format!("{ns} ({})", enum_index + 1);
        next_name = join_name_ext(&suffixed, ne);
    }
    next_name
}

/// Computes an instant preview for all candidate rename entries without modifying disk.
#[must_use]
pub fn compute_batch_rename_preview(
    entries: &[BatchRenameEntry],
    options: &BatchRenameOptions,
    broken_refs: &BTreeMap<PathBuf, Vec<PathBuf>>,
) -> BatchRenamePreview {
    let matcher = if options.search.is_empty() {
        None
    } else {
        let mode = if options.use_regex {
            FindMatchMode::Regex
        } else {
            FindMatchMode::Literal
        };
        match CompiledRegex::compile(&options.search, mode, options.case_sensitive) {
            Ok(compiled) => Some(compiled),
            Err(err) => {
                let rows = entries
                    .iter()
                    .map(|e| BatchRenamePreviewRow {
                        from: e.path.clone(),
                        to: e.path.clone(),
                        original_name: e.original_name.clone(),
                        new_name: e.original_name.clone(),
                        included: e.included,
                        changed: false,
                        conflict: None,
                        broken_references: broken_refs.get(&e.path).cloned().unwrap_or_default(),
                    })
                    .collect();
                return BatchRenamePreview {
                    rows,
                    regex_error: Some(err.to_string()),
                    changed_count: 0,
                    conflict_count: 0,
                };
            }
        }
    };

    let mut rows = Vec::with_capacity(entries.len());
    let mut enum_index = 0usize;
    let mut vacated_sources: BTreeSet<String> = BTreeSet::new();
    for entry in entries {
        let new_name = if entry.included {
            let transformed = transform_filename(
                &entry.original_name,
                matcher.as_ref(),
                options,
                entry.modified_secs,
                enum_index,
            );
            enum_index += 1;
            transformed
        } else {
            entry.original_name.clone()
        };
        let to = entry
            .path
            .parent()
            .map_or_else(|| PathBuf::from(&new_name), |parent| parent.join(&new_name));
        let changed = entry.included && new_name != entry.original_name;
        if changed {
            vacated_sources.insert(path_key(&entry.path));
        }
        rows.push(BatchRenamePreviewRow {
            from: entry.path.clone(),
            to,
            original_name: entry.original_name.clone(),
            new_name,
            included: entry.included,
            changed,
            conflict: None,
            broken_references: broken_refs.get(&entry.path).cloned().unwrap_or_default(),
        });
    }

    let mut target_counts: HashMap<String, usize> = HashMap::new();
    for row in &rows {
        if row.included {
            *target_counts.entry(path_key(&row.to)).or_insert(0) += 1;
        }
    }

    let mut changed_count = 0usize;
    let mut conflict_count = 0usize;
    for row in &mut rows {
        if !row.changed {
            continue;
        }
        changed_count += 1;
        let to_key = path_key(&row.to);
        let from_key = path_key(&row.from);
        let conflict = if !is_valid_target_filename(&row.new_name) {
            Some(RenameConflict::InvalidName)
        } else if target_counts.get(&to_key).copied().unwrap_or(0) > 1 {
            Some(RenameConflict::DuplicateInBatch)
        } else if to_key != from_key && !vacated_sources.contains(&to_key) && row.to.exists() {
            Some(RenameConflict::AlreadyExists)
        } else {
            None
        };
        if conflict.is_some() {
            conflict_count += 1;
        }
        row.conflict = conflict;
    }

    BatchRenamePreview {
        rows,
        regex_error: None,
        changed_count,
        conflict_count,
    }
}

/// Executes a conflict-free rename preview atomically using a two-phase temporary rename
/// so Windows case-only renames and swap cycles (`a <-> b`) succeed with rollback on error.
pub fn execute_batch_rename(
    preview: &BatchRenamePreview,
    sandbox: &PathSandbox,
) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    if !preview.can_execute() {
        return Err("Cannot rename files while conflicts or regex errors exist.".to_owned());
    }
    let ops: Vec<(PathBuf, PathBuf)> = preview
        .rows
        .iter()
        .filter(|r| r.changed)
        .map(|r| (r.from.clone(), r.to.clone()))
        .collect();
    for (from, to) in &ops {
        sandbox.resolve_read_path(from).map_err(|e| e.to_string())?;
        sandbox.resolve_write_path(to).map_err(|e| e.to_string())?;
    }

    let pid = std::process::id();
    let mut staged: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::with_capacity(ops.len());
    for (idx, (from, to)) in ops.iter().enumerate() {
        let parent = from.parent().unwrap_or_else(|| Path::new("."));
        let tmp = parent.join(format!(".rocx-rename-{pid}-{idx}.tmp"));
        if let Err(err) = fs::rename(from, &tmp) {
            for (orig, tmp_path, _) in staged.into_iter().rev() {
                let _ = fs::rename(&tmp_path, &orig);
            }
            return Err(format!("Failed to rename '{}': {err}", from.display()));
        }
        staged.push((from.clone(), tmp, to.clone()));
    }

    let mut committed: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(staged.len());
    for (idx, (orig, tmp, to)) in staged.iter().enumerate() {
        if let Err(err) = fs::rename(tmp, to) {
            for (c_orig, c_to) in committed.into_iter().rev() {
                let _ = fs::rename(&c_to, &c_orig);
            }
            for (r_orig, r_tmp, _) in staged.iter().skip(idx) {
                let _ = fs::rename(r_tmp, r_orig);
            }
            return Err(format!(
                "Failed to move '{}' to '{}': {err}",
                orig.display(),
                to.display()
            ));
        }
        committed.push((orig.clone(), to.clone()));
    }
    Ok(committed)
}

#[cfg(test)]
mod tests;
