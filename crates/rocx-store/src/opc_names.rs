use rocx_contracts::PartId;

use crate::errors::StoreError;

fn has_forbidden_path_chars(raw: &str) -> bool {
    raw.chars()
        .any(|c| c.is_control() || (c.is_whitespace() && c != ' ') || c == '\\')
}

fn has_encoded_traversal(raw: &str) -> bool {
    raw.as_bytes().windows(3).any(|win| {
        win[0] == b'%'
            && (win.eq_ignore_ascii_case(b"%2f")
                || win.eq_ignore_ascii_case(b"%5c")
                || win.eq_ignore_ascii_case(b"%2e"))
    })
}

fn is_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_poisoned_segment(segment: &str) -> bool {
    matches!(segment, "__proto__" | "constructor" | "prototype")
}

fn validate_segment(segment: &str, raw: &str) -> Result<(), StoreError> {
    if segment.is_empty() || segment == "." || segment == ".." || segment.ends_with('.') {
        return Err(StoreError::BadPartName(raw.to_owned()));
    }
    if is_poisoned_segment(segment) {
        return Err(StoreError::BadPartName(raw.to_owned()));
    }
    Ok(())
}

/// Validates and canonicalizes an OPC package part name into a [`PartId`].
///
/// Strips an optional single leading `/`, percent-encodes ASCII spaces as `%20`,
/// and rejects control characters, backslashes, drive/UNC prefixes, encoded traversal
/// (`%2f`/`%5c`/`%2e`), `.`/`..`/empty/trailing-dot segments, and prototype keys.
pub fn normalize_part_name(raw: &str) -> Result<PartId, StoreError> {
    if raw.is_empty()
        || raw.starts_with("//")
        || has_forbidden_path_chars(raw)
        || has_encoded_traversal(raw)
    {
        return Err(StoreError::BadPartName(raw.to_owned()));
    }

    let trimmed = raw.strip_prefix('/').unwrap_or(raw);
    if trimmed.is_empty() || is_windows_drive_prefix(trimmed) {
        return Err(StoreError::BadPartName(raw.to_owned()));
    }

    for segment in trimmed.split('/') {
        validate_segment(segment, raw)?;
    }

    let encoded = if trimmed.contains(' ') {
        trimmed.replace(' ', "%20")
    } else {
        trimmed.to_owned()
    };

    PartId::new(encoded).map_err(|_| StoreError::BadPartName(raw.to_owned()))
}

/// Returns the ASCII-lowercased canonical lookup key for an OPC part name.
#[must_use]
pub fn part_name_key(name: &str) -> String {
    match normalize_part_name(name) {
        Ok(part_id) => part_id.as_str().to_ascii_lowercase(),
        Err(_) => name.to_ascii_lowercase(),
    }
}

fn has_uri_scheme(s: &str) -> bool {
    match s.find(':') {
        Some(colon_idx) => match s.find('/') {
            Some(slash_idx) => colon_idx < slash_idx,
            None => true,
        },
        None => false,
    }
}

/// Resolves an internal OPC relationship `target` relative to `source_part` (or package root).
///
/// Returns `StoreError::BadPartName` when `target` is malformed, uses a URI scheme or drive/UNC
/// prefix, or traverses above the package root.
pub fn resolve_internal_target(
    source_part: Option<&PartId>,
    target: &str,
) -> Result<PartId, StoreError> {
    if target.is_empty()
        || target.starts_with("//")
        || has_forbidden_path_chars(target)
        || has_encoded_traversal(target)
        || is_windows_drive_prefix(target)
        || has_uri_scheme(target)
    {
        return Err(StoreError::BadPartName(target.to_owned()));
    }

    let (mut segments, rel_path) = if let Some(rooted) = target.strip_prefix('/') {
        (Vec::new(), rooted)
    } else if let Some(source) = source_part {
        let base = match source.as_str().rsplit_once('/') {
            Some((dir, _)) => dir.split('/').collect(),
            None => Vec::new(),
        };
        (base, target)
    } else {
        (Vec::new(), target)
    };

    if rel_path.is_empty() || is_windows_drive_prefix(rel_path) {
        return Err(StoreError::BadPartName(target.to_owned()));
    }

    for seg in rel_path.split('/') {
        if seg.is_empty() || is_poisoned_segment(seg) {
            return Err(StoreError::BadPartName(target.to_owned()));
        }
        if seg == "." {
            continue;
        }
        if seg == ".." {
            if segments.pop().is_none() {
                return Err(StoreError::BadPartName(target.to_owned()));
            }
            continue;
        }
        if seg.ends_with('.') {
            return Err(StoreError::BadPartName(target.to_owned()));
        }
        segments.push(seg);
    }

    if segments.is_empty() {
        return Err(StoreError::BadPartName(target.to_owned()));
    }

    normalize_part_name(&segments.join("/"))
}

fn ends_with_ignore_ascii_case(s: &str, suffix: &[u8]) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= suffix.len() && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// Returns the `.rels` part path associated with `owner` (`None` -> `_rels/.rels`).
pub fn rels_part_for(owner: Option<&PartId>) -> Result<PartId, StoreError> {
    let Some(part) = owner else {
        return PartId::new("_rels/.rels").map_err(|err| StoreError::BadPartName(err.to_string()));
    };

    let raw = part.as_str();
    if ends_with_ignore_ascii_case(raw, b".rels")
        || raw.split('/').any(|seg| seg.eq_ignore_ascii_case("_rels"))
    {
        return Err(StoreError::BadPartName(raw.to_owned()));
    }

    let rels_path = match raw.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{raw}.rels"),
    };
    PartId::new(rels_path).map_err(|err| StoreError::BadPartName(err.to_string()))
}

/// Extracts the owning [`PartId`] from a `.rels` part path.
///
/// Returns `Some(None)` for the package relationships part `_rels/.rels`,
/// `Some(Some(owner))` for part-level relationships such as `word/_rels/document.xml.rels`,
/// or `None` if `rels_part` is not a valid `.rels` path.
#[must_use]
pub fn rels_owner_of(rels_part: &PartId) -> Option<Option<PartId>> {
    let s = rels_part.as_str();
    if s.eq_ignore_ascii_case("_rels/.rels") {
        return Some(None);
    }

    let (dir, file) = s.rsplit_once('/')?;
    if file.len() <= ".rels".len() || !ends_with_ignore_ascii_case(file, b".rels") {
        return None;
    }
    let stem = &file[..file.len() - ".rels".len()];

    if dir.eq_ignore_ascii_case("_rels") {
        return PartId::new(stem).ok().map(Some);
    }

    let (parent, rels_dir) = dir.rsplit_once('/')?;
    if !rels_dir.eq_ignore_ascii_case("_rels") {
        return None;
    }

    PartId::new(format!("{parent}/{stem}")).ok().map(Some)
}

#[cfg(test)]
mod tests {
    use rocx_contracts::PartId;

    use super::{
        normalize_part_name, part_name_key, rels_owner_of, rels_part_for, resolve_internal_target,
    };

    #[test]
    fn normalizes_and_resolves_opc_paths_and_rejects_traversal() {
        assert_eq!(
            normalize_part_name("/word/document.xml").unwrap().as_str(),
            "word/document.xml"
        );
        assert_eq!(
            normalize_part_name("word/media/My Image.png")
                .unwrap()
                .as_str(),
            "word/media/My%20Image.png"
        );
        assert_eq!(part_name_key("word/Document.XML"), "word/document.xml");
        assert_eq!(
            resolve_internal_target(
                Some(&PartId::new("word/document.xml").unwrap()),
                "../docProps/core.xml"
            )
            .unwrap()
            .as_str(),
            "docProps/core.xml"
        );
        assert_eq!(rels_part_for(None).unwrap().as_str(), "_rels/.rels");
        assert_eq!(
            rels_part_for(Some(&PartId::new("word/document.xml").unwrap()))
                .unwrap()
                .as_str(),
            "word/_rels/document.xml.rels"
        );
        assert_eq!(
            rels_part_for(Some(&PartId::new("document.xml").unwrap()))
                .unwrap()
                .as_str(),
            "_rels/document.xml.rels"
        );
        assert_eq!(
            rels_owner_of(&PartId::new("_rels/.rels").unwrap()),
            Some(None)
        );
        assert_eq!(
            rels_owner_of(&PartId::new("word/_rels/document.xml.rels").unwrap()),
            Some(Some(PartId::new("word/document.xml").unwrap()))
        );
        assert_eq!(
            rels_owner_of(&PartId::new("_rels/document.xml.rels").unwrap()),
            Some(Some(PartId::new("document.xml").unwrap()))
        );
        assert_eq!(
            rels_owner_of(&PartId::new("word/document.xml").unwrap()),
            None
        );
        assert!(rels_part_for(Some(&PartId::new("word/foo.RELS").unwrap())).is_err());
        assert_eq!(
            rels_owner_of(&PartId::new("word/_rels/doc.xml.RELS").unwrap()),
            Some(Some(PartId::new("word/doc.xml").unwrap()))
        );
        assert_eq!(rels_owner_of(&PartId::new("word/doc😀").unwrap()), None);

        for hostile in [
            "",
            "word/../evil.xml",
            "word/./a.xml",
            "word\\a.xml",
            "C:/win.ini",
            "//srv/s",
            "word/%2e%2e/a.xml",
            "word/a%2fb.xml",
            "word/a%5cb.xml",
            "word/trail./a.xml",
            "word/__proto__/a.xml",
            "word/constructor/a.xml",
            "word/prototype/a.xml",
            "word/a\x00.xml",
            "word/a\x7f.xml",
            "word/a\tb.xml",
        ] {
            assert!(
                normalize_part_name(hostile).is_err(),
                "expected reject: {hostile}"
            );
        }

        assert!(
            resolve_internal_target(
                Some(&PartId::new("word/document.xml").unwrap()),
                "../../escape.xml"
            )
            .is_err()
        );
        assert!(
            resolve_internal_target(
                Some(&PartId::new("word/document.xml").unwrap()),
                "https://evil.example/a.xml"
            )
            .is_err()
        );
        assert!(
            resolve_internal_target(None, "/word/styles.xml")
                .unwrap()
                .as_str()
                == "word/styles.xml"
        );
    }
}
