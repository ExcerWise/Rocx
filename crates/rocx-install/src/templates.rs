#![forbid(unsafe_code)]

//! Deterministic generators and safe updaters for macOS `Info.plist`, Linux `.desktop` /
//! Shared MIME XML / `mimeapps.list`, and `PATH` environment strings.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use crate::catalog::{
    ASSOCIATION_CATALOG, AssociationSelection, InstallIdentity, MACOS_IMPORTED_UTIS,
};

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn desktop_exec_escape(path: &Path) -> String {
    let s = path.to_string_lossy();
    let needs_quotes = s.chars().any(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '\\'
                    | '$'
                    | '`'
                    | '>'
                    | '<'
                    | '~'
                    | '|'
                    | '&'
                    | ';'
                    | '*'
                    | '?'
                    | '#'
                    | '('
                    | ')'
            )
    });
    if !needs_quotes {
        return s.into_owned();
    }
    let mut escaped = String::with_capacity(s.len() + 4);
    escaped.push('"');
    for ch in s.chars() {
        match ch {
            '"' | '$' | '`' | '\\' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            '%' => escaped.push_str("%%"),
            _ => escaped.push(ch),
        }
    }
    escaped.push('"');
    escaped
}

/// Generates a complete macOS `Contents/Info.plist` declaring `CFBundleDocumentTypes` for all
/// 15 supported document formats (`LSHandlerRank = Alternate`) and `UTImportedTypeDeclarations`.
#[must_use]
pub fn render_macos_info_plist(identity: &InstallIdentity) -> String {
    let mut out = String::with_capacity(8192);
    out.push_str(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n",
    );
    push_plist_kv(&mut out, 1, "CFBundleDevelopmentRegion", "en");
    push_plist_kv(
        &mut out,
        1,
        "CFBundleDisplayName",
        identity.edition.display_name,
    );
    push_plist_kv(
        &mut out,
        1,
        "CFBundleExecutable",
        identity.edition.binary_name,
    );
    push_plist_kv(
        &mut out,
        1,
        "CFBundleIconFile",
        &identity.macos_icns_filename(),
    );
    push_plist_kv(&mut out, 1, "CFBundleIdentifier", &identity.bundle_id);
    push_plist_kv(&mut out, 1, "CFBundleInfoDictionaryVersion", "6.0");
    push_plist_kv(
        &mut out,
        1,
        "CFBundleName",
        identity.app_folder_name.as_str(),
    );
    push_plist_kv(&mut out, 1, "CFBundlePackageType", "APPL");
    push_plist_kv(&mut out, 1, "CFBundleShortVersionString", &identity.version);
    push_plist_kv(&mut out, 1, "CFBundleVersion", &identity.version);
    out.push_str("\t<key>NSHighResolutionCapable</key>\n\t<true/>\n");

    out.push_str("\t<key>CFBundleDocumentTypes</key>\n\t<array>\n");
    for spec in ASSOCIATION_CATALOG {
        out.push_str("\t\t<dict>\n");
        push_plist_kv(&mut out, 3, "CFBundleTypeName", spec.display_name);
        push_plist_kv(
            &mut out,
            3,
            "CFBundleTypeRole",
            spec.macos_role.as_plist_str(),
        );
        push_plist_kv(&mut out, 3, "LSHandlerRank", "Alternate");
        push_plist_array(&mut out, 3, "CFBundleTypeExtensions", spec.extensions);
        push_plist_array(&mut out, 3, "LSItemContentTypes", spec.macos_utis);
        out.push_str("\t\t</dict>\n");
    }
    for extra in &identity.extra_associations {
        let uti_id = format!("{}.{}", identity.bundle_id, extra.prog_id_suffix);
        out.push_str("\t\t<dict>\n");
        push_plist_kv(&mut out, 3, "CFBundleTypeName", extra.display_name);
        push_plist_kv(&mut out, 3, "CFBundleTypeRole", "Editor");
        push_plist_kv(&mut out, 3, "LSHandlerRank", "Owner");
        push_plist_array(&mut out, 3, "CFBundleTypeExtensions", &[extra.extension]);
        push_plist_array(&mut out, 3, "LSItemContentTypes", &[uti_id.as_str()]);
        out.push_str("\t\t</dict>\n");
    }
    out.push_str("\t</array>\n");

    out.push_str("\t<key>UTImportedTypeDeclarations</key>\n\t<array>\n");
    for uti in MACOS_IMPORTED_UTIS {
        out.push_str("\t\t<dict>\n");
        push_plist_kv(&mut out, 3, "UTTypeIdentifier", uti.identifier);
        push_plist_kv(&mut out, 3, "UTTypeDescription", uti.description);
        push_plist_array(&mut out, 3, "UTTypeConformsTo", uti.conforms_to);
        out.push_str("\t\t\t<key>UTTypeTagSpecification</key>\n\t\t\t<dict>\n");
        push_plist_array(&mut out, 4, "public.filename-extension", uti.extensions);
        push_plist_array(&mut out, 4, "public.mime-type", uti.mime_types);
        out.push_str("\t\t\t</dict>\n");
        out.push_str("\t\t</dict>\n");
    }
    for extra in &identity.extra_associations {
        let uti_id = format!("{}.{}", identity.bundle_id, extra.prog_id_suffix);
        out.push_str("\t\t<dict>\n");
        push_plist_kv(&mut out, 3, "UTTypeIdentifier", &uti_id);
        push_plist_kv(&mut out, 3, "UTTypeDescription", extra.display_name);
        push_plist_array(&mut out, 3, "UTTypeConformsTo", &["public.json"]);
        out.push_str("\t\t\t<key>UTTypeTagSpecification</key>\n\t\t\t<dict>\n");
        push_plist_array(&mut out, 4, "public.filename-extension", &[extra.extension]);
        push_plist_array(&mut out, 4, "public.mime-type", &[extra.mime_type]);
        out.push_str("\t\t\t</dict>\n");
        out.push_str("\t\t</dict>\n");
    }
    out.push_str("\t</array>\n");

    out.push_str("</dict>\n</plist>\n");
    out
}

fn push_plist_kv(out: &mut String, indent: usize, key: &str, value: &str) {
    let tabs = "\t".repeat(indent);
    let _ = writeln!(
        out,
        "{tabs}<key>{}</key>\n{tabs}<string>{}</string>",
        xml_escape(key),
        xml_escape(value)
    );
}

fn push_plist_array(out: &mut String, indent: usize, key: &str, values: &[&str]) {
    let tabs = "\t".repeat(indent);
    let child_tabs = "\t".repeat(indent + 1);
    let _ = writeln!(out, "{tabs}<key>{}</key>\n{tabs}<array>", xml_escape(key));
    for v in values {
        let _ = writeln!(out, "{child_tabs}<string>{}</string>", xml_escape(v));
    }
    let _ = writeln!(out, "{tabs}</array>");
}

/// Generates a Freedesktop `.desktop` file for Linux.
#[must_use]
pub fn render_linux_desktop_entry(
    identity: &InstallIdentity,
    exec_path: &Path,
    icon_name: &str,
    selection: &AssociationSelection,
) -> String {
    let mut mimes = selection.mime_types();
    for extra in &identity.extra_associations {
        if !mimes.contains(&extra.mime_type) {
            mimes.push(extra.mime_type);
        }
    }
    let mime_line = if mimes.is_empty() {
        String::new()
    } else {
        let mut joined = mimes.join(";");
        joined.push(';');
        joined
    };
    let escaped_exec = desktop_exec_escape(exec_path);
    let mut out = String::new();
    let _ = writeln!(out, "[Desktop Entry]");
    let _ = writeln!(out, "Type=Application");
    let _ = writeln!(out, "Name={}", identity.edition.display_name);
    let _ = writeln!(out, "GenericName=Word Processor");
    let _ = writeln!(out, "Comment={}", identity.description);
    let _ = writeln!(out, "Exec={escaped_exec} -- %U");
    let _ = writeln!(out, "Icon={icon_name}");
    let _ = writeln!(out, "Terminal=false");
    let _ = writeln!(out, "Categories=Office;WordProcessor;");
    let _ = writeln!(out, "StartupNotify=true");
    let _ = writeln!(out, "StartupWMClass={}", identity.edition.binary_name);
    if !mime_line.is_empty() {
        let _ = writeln!(out, "MimeType={mime_line}");
    }
    out
}

/// Generates a Freedesktop Shared MIME-info XML package for formats often absent from base distros.
#[must_use]
pub fn render_linux_shared_mime_xml(identity: &InstallIdentity) -> String {
    let mut extra_xml = String::new();
    for extra in &identity.extra_associations {
        let _ = writeln!(
            extra_xml,
            "  <mime-type type=\"{}\">\n    <comment>{}</comment>\n    <glob pattern=\"*.{}\"/>\n  </mime-type>",
            xml_escape(extra.mime_type),
            xml_escape(extra.display_name),
            xml_escape(extra.extension),
        );
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!-- Generated for {} ({}) -->\n\
         <mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\">\n\
         \x20\x20<mime-type type=\"application/vnd.openxmlformats-officedocument.wordprocessingml.template\">\n\
         \x20\x20\x20\x20<comment>Word Template</comment>\n\
         \x20\x20\x20\x20<glob pattern=\"*.dotx\"/>\n\
         \x20\x20</mime-type>\n\
         \x20\x20<mime-type type=\"application/vnd.oasis.opendocument.text-flat-xml\">\n\
         \x20\x20\x20\x20<comment>Flat OpenDocument Text</comment>\n\
         \x20\x20\x20\x20<glob pattern=\"*.fodt\"/>\n\
         \x20\x20</mime-type>\n\
         \x20\x20<mime-type type=\"application/vnd.wordperfect\">\n\
         \x20\x20\x20\x20<comment>WordPerfect Document</comment>\n\
         \x20\x20\x20\x20<glob pattern=\"*.wpd\"/>\n\
         \x20\x20\x20\x20<glob pattern=\"*.wp\"/>\n\
         \x20\x20\x20\x20<glob pattern=\"*.wp5\"/>\n\
         \x20\x20\x20\x20<glob pattern=\"*.wp6\"/>\n\
         \x20\x20</mime-type>\n\
         \x20\x20<mime-type type=\"text/markdown\">\n\
         \x20\x20\x20\x20<comment>Markdown Document</comment>\n\
         \x20\x20\x20\x20<glob pattern=\"*.md\"/>\n\
         \x20\x20\x20\x20<glob pattern=\"*.markdown\"/>\n\
         \x20\x20</mime-type>\n\
         {extra_xml}\
         </mime-info>\n",
        identity.edition.display_name, identity.bundle_id
    )
}

/// Updates a Freedesktop `mimeapps.list` `[Default Applications]` section cleanly, preserving
/// unrelated sections/entries and recording or restoring prior default handlers.
#[must_use]
pub fn update_mimeapps_list(
    existing: &str,
    desktop_id: &str,
    selected_mimes: &[&str],
    previously_owned: &BTreeMap<String, Option<String>>,
) -> (String, BTreeMap<String, Option<String>>) {
    let selected_set: BTreeSet<&str> = selected_mimes.iter().copied().collect();
    let mut new_previous = previously_owned.clone();

    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut current_header = String::new();
    let mut current_lines: Vec<String> = Vec::new();

    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if !current_header.is_empty() || !current_lines.is_empty() {
                sections.push((current_header, current_lines));
            }
            current_header = trimmed.to_owned();
            current_lines = Vec::new();
        } else {
            current_lines.push(line.to_owned());
        }
    }
    if !current_header.is_empty() || !current_lines.is_empty() {
        sections.push((current_header, current_lines));
    }

    let mut default_idx = sections
        .iter()
        .position(|(h, _)| h == "[Default Applications]");
    if default_idx.is_none() && !selected_set.is_empty() {
        sections.push(("[Default Applications]".to_owned(), Vec::new()));
        default_idx = Some(sections.len() - 1);
    }

    if let Some(idx) = default_idx {
        let lines = &mut sections[idx].1;
        let mut updated_lines = Vec::with_capacity(lines.len() + selected_set.len());
        let mut seen_mimes = BTreeSet::new();

        for line in lines.iter() {
            let trimmed = line.trim();
            if let Some((mime, handler)) = trimmed.split_once('=')
                && !trimmed.starts_with('#')
            {
                let mime_key = mime.trim();
                let handler_val = handler.trim();
                if selected_set.contains(mime_key) {
                    if !new_previous.contains_key(mime_key) && handler_val != desktop_id {
                        new_previous.insert(mime_key.to_owned(), Some(handler_val.to_owned()));
                    }
                    updated_lines.push(format!("{mime_key}={desktop_id}"));
                    seen_mimes.insert(mime_key.to_owned());
                    continue;
                }
                if handler_val == desktop_id {
                    if let Some(prior) = new_previous.remove(mime_key) {
                        if let Some(prev_desktop) = prior {
                            updated_lines.push(format!("{mime_key}={prev_desktop}"));
                        }
                        continue;
                    }
                    continue;
                }
            }
            updated_lines.push(line.clone());
        }

        for mime in selected_mimes {
            if !seen_mimes.contains(*mime) {
                new_previous.entry((*mime).to_owned()).or_insert(None);
                updated_lines.push(format!("{mime}={desktop_id}"));
            }
        }
        *lines = updated_lines;
    }

    let mut out = String::new();
    for (i, (header, lines)) in sections.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if !header.is_empty() {
            let _ = writeln!(out, "{header}");
        }
        for line in lines {
            let _ = writeln!(out, "{line}");
        }
    }
    (out, new_previous)
}

/// Inserts or removes `entry` from a PATH-style string without duplicating or corrupting entries.
#[must_use]
pub fn update_path_env_string(
    existing: &str,
    entry: &str,
    sep: char,
    add: bool,
    case_insensitive: bool,
) -> String {
    let norm_entry = entry.trim().trim_end_matches(['/', '\\']);
    let mut parts: Vec<String> = Vec::new();
    let mut already_present = false;

    for raw in existing.split(sep) {
        let clean = raw.trim();
        if clean.is_empty() {
            continue;
        }
        let clean_cmp = clean.trim_end_matches(['/', '\\']);
        let matches = if case_insensitive {
            clean_cmp.eq_ignore_ascii_case(norm_entry)
        } else {
            clean_cmp == norm_entry
        };
        if matches {
            if add && !already_present {
                parts.push(clean.to_owned());
                already_present = true;
            }
            continue;
        }
        parts.push(clean.to_owned());
    }

    if add && !already_present && !norm_entry.is_empty() {
        parts.push(norm_entry.to_owned());
    }

    let sep_str = sep.to_string();
    parts.join(&sep_str)
}

#[cfg(test)]
mod tests;
