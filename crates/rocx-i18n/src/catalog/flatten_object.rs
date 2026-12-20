use super::{
    Arc, BTreeMap, Catalog, I18nError, Locale, LocaleOverlay, MAX_CATALOG_KEYS,
    MAX_INTERPOLATED_BYTES, MAX_INTERPOLATION_PARAMS, MAX_KEY_BYTES, MAX_LOCALE_JSON_DEPTH,
    MAX_PLACEHOLDER_VALUE_BYTES, MAX_TEMPLATE_BRACE_DEPTH, RUNTIME_OVERLAYS, Value,
};

pub(super) fn is_valid_posix_suffix(suffix: &str) -> bool {
    !suffix.is_empty()
        && suffix.len() <= 32
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(super) fn strip_posix_suffixes(trimmed: &str) -> Option<&str> {
    let before_mod = match trimmed.split_once('@') {
        Some((prefix, modifier)) => {
            if !is_valid_posix_suffix(modifier) {
                return None;
            }
            prefix
        }
        None => trimmed,
    };

    match before_mod.split_once('.') {
        Some((base, codeset)) => is_valid_posix_suffix(codeset).then_some(base),
        None => Some(before_mod),
    }
}

pub(super) fn match_primary_language(lang: &str) -> Locale {
    if lang.eq_ignore_ascii_case("iw") {
        return Locale::He;
    }
    if lang.eq_ignore_ascii_case("in") {
        return Locale::Id;
    }
    Locale::ALL
        .into_iter()
        .find(|l| {
            l.bcp47_tag()
                .split('-')
                .next()
                .is_some_and(|code| code.eq_ignore_ascii_case(lang))
        })
        .unwrap_or_default()
}

pub(super) fn flatten_overlay_object(
    object: &serde_json::Map<String, Value>,
    prefix: &str,
    depth: usize,
    overlay: &mut LocaleOverlay,
) -> Result<(), I18nError> {
    if depth > MAX_LOCALE_JSON_DEPTH {
        return Err(I18nError::InvalidCatalog {
            locale: "overlay",
            reason: format!("JSON nesting depth exceeded {MAX_LOCALE_JSON_DEPTH}"),
        });
    }

    for (raw_key, val) in object {
        if raw_key.starts_with('_') {
            continue;
        }
        let full_key = if prefix.is_empty() {
            raw_key.clone()
        } else {
            format!("{prefix}.{raw_key}")
        };
        if full_key.len() > MAX_KEY_BYTES {
            return Err(I18nError::LimitExceeded(format!(
                "overlay key `{full_key}` exceeds {MAX_KEY_BYTES} bytes"
            )));
        }
        match val {
            Value::Object(child) => flatten_overlay_object(child, &full_key, depth + 1, overlay)?,
            Value::String(text) => overlay.insert(full_key, text.clone())?,
            other => {
                return Err(I18nError::InvalidCatalog {
                    locale: "overlay",
                    reason: format!("unsupported leaf value for `{full_key}`: {other}"),
                });
            }
        }
    }
    Ok(())
}

/// Returns the static parsed [`Catalog`] for `locale`.
#[must_use]
pub fn catalog(locale: Locale) -> &'static Catalog {
    Catalog::for_locale(locale)
}

/// Registers or replaces the process-wide runtime [`LocaleOverlay`] for `locale`.
pub fn set_runtime_locale_overlay(locale: Locale, overlay: Arc<LocaleOverlay>) {
    if let Ok(mut guard) = RUNTIME_OVERLAYS.write() {
        guard.insert(locale, overlay);
    }
}

/// Removes any process-wide runtime [`LocaleOverlay`] registered for `locale`.
pub fn clear_runtime_locale_overlay(locale: Locale) {
    if let Ok(mut guard) = RUNTIME_OVERLAYS.write() {
        guard.remove(&locale);
    }
}

/// Removes all process-wide runtime [`LocaleOverlay`] entries.
pub fn clear_all_runtime_locale_overlays() {
    if let Ok(mut guard) = RUNTIME_OVERLAYS.write() {
        guard.clear();
    }
}

/// Returns the active process-wide runtime [`LocaleOverlay`] for `locale`, if registered.
#[must_use]
pub fn runtime_locale_overlay(locale: Locale) -> Option<Arc<LocaleOverlay>> {
    RUNTIME_OVERLAYS
        .read()
        .ok()
        .and_then(|guard| guard.get(&locale).cloned())
}

pub(super) fn missing_key_sentinel(key: &str) -> String {
    if key.len() > MAX_KEY_BYTES {
        "??<key-too-long>??".to_owned()
    } else {
        format!("??{key}??")
    }
}

pub(super) fn missing_key_result(key: &str) -> Result<String, I18nError> {
    if 4usize.saturating_add(key.len()) > MAX_INTERPOLATED_BYTES {
        return Err(I18nError::LimitExceeded(format!(
            "missing-key sentinel exceeds {MAX_INTERPOLATED_BYTES} bytes"
        )));
    }
    Ok(format!("??{key}??"))
}

pub(super) fn validate_format_inputs(key: &str, params: &[(&str, &str)]) -> Result<(), I18nError> {
    if key.len() > MAX_KEY_BYTES {
        return Err(I18nError::LimitExceeded(format!(
            "key length {} exceeds {MAX_KEY_BYTES} bytes",
            key.len()
        )));
    }
    if params.len() > MAX_INTERPOLATION_PARAMS {
        return Err(I18nError::LimitExceeded(format!(
            "parameter count {} exceeds {MAX_INTERPOLATION_PARAMS}",
            params.len()
        )));
    }
    for (name, value) in params {
        if name.len() > MAX_KEY_BYTES {
            return Err(I18nError::LimitExceeded(format!(
                "parameter name length {} exceeds {MAX_KEY_BYTES} bytes",
                name.len()
            )));
        }
        if value.len() > MAX_PLACEHOLDER_VALUE_BYTES {
            return Err(I18nError::LimitExceeded(format!(
                "placeholder `{name}` length {} exceeds {MAX_PLACEHOLDER_VALUE_BYTES} bytes",
                value.len()
            )));
        }
    }
    Ok(())
}

pub(crate) fn interpolate_template(
    template: &str,
    locale: Locale,
    params: &[(&str, &str)],
    max_bytes: usize,
) -> Result<String, I18nError> {
    let mut out = String::with_capacity(template.len().min(max_bytes));
    interpolate_into(&mut out, template, locale, params, max_bytes, 0, None)?;
    Ok(out)
}

pub(super) fn interpolate_into(
    out: &mut String,
    template: &str,
    locale: Locale,
    params: &[(&str, &str)],
    max_bytes: usize,
    depth: usize,
    count_text: Option<&str>,
) -> Result<(), I18nError> {
    let bytes = template.as_bytes();
    let mut cursor = 0usize;

    while cursor < bytes.len() {
        let Some(rel_special) = find_next_special(&bytes[cursor..], count_text.is_some()) else {
            push_checked(out, &template[cursor..], max_bytes)?;
            break;
        };
        let special_idx = cursor + rel_special;
        push_checked(out, &template[cursor..special_idx], max_bytes)?;

        if bytes[special_idx] == b'#' {
            if let Some(count) = count_text {
                push_checked(out, count, max_bytes)?;
            }
            cursor = special_idx + 1;
            continue;
        }

        let Some(brace_end) = find_matching_brace(bytes, special_idx) else {
            push_checked(out, "{", max_bytes)?;
            cursor = special_idx + 1;
            continue;
        };

        let inner = &template[special_idx + 1..brace_end];
        let full = &template[special_idx..=brace_end];
        append_placeholder_or_plural(out, inner, full, locale, params, max_bytes, depth)?;
        cursor = brace_end + 1;
    }

    Ok(())
}

pub(super) fn find_next_special(slice: &[u8], expand_hash: bool) -> Option<usize> {
    slice
        .iter()
        .position(|&b| b == b'{' || (expand_hash && b == b'#'))
}

pub(super) fn append_placeholder_or_plural(
    out: &mut String,
    inner: &str,
    full: &str,
    locale: Locale,
    params: &[(&str, &str)],
    max_bytes: usize,
    depth: usize,
) -> Result<(), I18nError> {
    if !inner.contains(',') && !inner.contains('{') {
        if let Some(value) = lookup_param(params, inner) {
            return push_checked(out, value, max_bytes);
        }
        return push_checked(out, full, max_bytes);
    }

    if depth < MAX_TEMPLATE_BRACE_DEPTH
        && try_append_plural(out, inner, locale, params, max_bytes, depth)?
    {
        return Ok(());
    }
    push_checked(out, full, max_bytes)
}

pub(super) fn push_checked(
    out: &mut String,
    piece: &str,
    max_bytes: usize,
) -> Result<(), I18nError> {
    if out.len().saturating_add(piece.len()) > max_bytes {
        return Err(I18nError::LimitExceeded(format!(
            "interpolated output exceeds {max_bytes} bytes"
        )));
    }
    out.push_str(piece);
    Ok(())
}

pub(super) fn lookup_param<'a>(params: &[(&str, &'a str)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .rev()
        .find(|(param_name, _)| *param_name == name)
        .map(|(_, value)| *value)
}

pub(super) fn find_matching_brace(bytes: &[u8], open_idx: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut idx = open_idx + 1;
    while idx < bytes.len() {
        match bytes[idx] {
            b'{' => {
                depth += 1;
                if depth > MAX_TEMPLATE_BRACE_DEPTH {
                    return None;
                }
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
        idx += 1;
    }
    None
}

pub(super) fn try_append_plural(
    out: &mut String,
    inner: &str,
    locale: Locale,
    params: &[(&str, &str)],
    max_bytes: usize,
    depth: usize,
) -> Result<bool, I18nError> {
    let Some((var_raw, rest)) = inner.split_once(',') else {
        return Ok(false);
    };
    let Some((kind_raw, branches_raw)) = rest.split_once(',') else {
        return Ok(false);
    };
    if kind_raw.trim() != "plural" {
        return Ok(false);
    }

    let Some(val_raw) = lookup_param(params, var_raw.trim()) else {
        return Ok(false);
    };
    let Ok(count) = val_raw.trim().parse::<i64>() else {
        return Ok(false);
    };
    let Some(branches) = parse_plural_branches(branches_raw) else {
        return Ok(false);
    };
    let Some(selected) = select_plural_branch(&branches, locale, count) else {
        return Ok(false);
    };

    let count_text = count.to_string();
    interpolate_into(
        out,
        selected,
        locale,
        params,
        max_bytes,
        depth + 1,
        Some(&count_text),
    )?;
    Ok(true)
}

pub(super) fn parse_plural_branches(branches_raw: &str) -> Option<Vec<(&str, &str)>> {
    let mut branches = Vec::new();
    let bytes = branches_raw.as_bytes();
    let mut cursor = 0usize;

    while cursor < bytes.len() {
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            break;
        }

        let selector_start = cursor;
        while cursor < bytes.len() && !bytes[cursor].is_ascii_whitespace() && bytes[cursor] != b'{'
        {
            cursor += 1;
        }
        let selector = branches_raw[selector_start..cursor].trim();
        if selector.is_empty() {
            return None;
        }

        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || bytes[cursor] != b'{' {
            return None;
        }

        let body_start = cursor + 1;
        let body_end = find_matching_brace(bytes, cursor)?;
        branches.push((selector, &branches_raw[body_start..body_end]));
        cursor = body_end + 1;
    }

    Some(branches)
}

pub(super) fn select_plural_branch<'a>(
    branches: &[(&'a str, &'a str)],
    locale: Locale,
    count: i64,
) -> Option<&'a str> {
    let exact = format!("={count}");
    if let Some((_, text)) = branches.iter().find(|(sel, _)| *sel == exact) {
        return Some(*text);
    }

    let category = cldr_plural_category(locale, count);
    if let Some((_, text)) = branches.iter().find(|(sel, _)| *sel == category) {
        return Some(*text);
    }

    branches
        .iter()
        .find(|(sel, _)| *sel == "other")
        .map(|(_, text)| *text)
}

pub(super) fn cldr_plural_category(locale: Locale, count: i64) -> &'static str {
    let n = count.unsigned_abs();
    match locale {
        Locale::Ar => arabic_plural_category(n),
        Locale::He => hebrew_plural_category(n),
        Locale::Pl => polish_plural_category(n),
        Locale::Ru => russian_plural_category(n),
        Locale::Fr | Locale::Hi | Locale::PtBr => {
            if n <= 1 {
                "one"
            } else {
                "other"
            }
        }
        Locale::Id | Locale::Ja | Locale::Ko | Locale::ZhCn => "other",
        Locale::Cs | Locale::Sk if (2..=4).contains(&n) => "few",
        Locale::Ga => match n {
            1 => "one",
            2 => "two",
            3..=6 => "few",
            7..=10 => "many",
            _ => "other",
        },
        Locale::Mt => match n {
            1 => "one",
            2 => "two",
            0 => "few",
            _ => match n % 100 {
                3..=10 => "few",
                11..=19 => "many",
                _ => "other",
            },
        },
        Locale::Sl => match n % 100 {
            1 => "one",
            2 => "two",
            3 | 4 => "few",
            _ => "other",
        },
        Locale::Ro if n != 1 && (n == 0 || (1..=19).contains(&(n % 100))) => "few",
        Locale::Hr | Locale::Lt | Locale::Lv => match (n % 10, n % 100) {
            (0, _) | (_, 11..=19) if locale == Locale::Lv => "zero",
            (_, 11..=19) => "other",
            (1, _) => "one",
            (2..=4, _) if locale == Locale::Hr => "few",
            (2..=9, _) if locale == Locale::Lt => "few",
            _ => "other",
        },
        _ => {
            if n == 1 {
                "one"
            } else {
                "other"
            }
        }
    }
}

pub(super) fn hebrew_plural_category(n: u64) -> &'static str {
    match n {
        1 => "one",
        2 => "two",
        _ => "other",
    }
}

pub(super) fn arabic_plural_category(n: u64) -> &'static str {
    match n {
        0 => "zero",
        1 => "one",
        2 => "two",
        _ => {
            let mod100 = n % 100;
            if (3..=10).contains(&mod100) {
                "few"
            } else if (11..=99).contains(&mod100) {
                "many"
            } else {
                "other"
            }
        }
    }
}

pub(super) fn polish_plural_category(n: u64) -> &'static str {
    if n == 1 {
        return "one";
    }
    let mod10 = n % 10;
    let mod100 = n % 100;
    if (2..=4).contains(&mod10) && !(12..=14).contains(&mod100) {
        "few"
    } else {
        "many"
    }
}

pub(super) fn russian_plural_category(n: u64) -> &'static str {
    let mod10 = n % 10;
    let mod100 = n % 100;
    if mod10 == 1 && mod100 != 11 {
        "one"
    } else if (2..=4).contains(&mod10) && !(12..=14).contains(&mod100) {
        "few"
    } else {
        "many"
    }
}

pub(super) fn parse_flattened_catalog(
    locale: Locale,
    json_src: &str,
) -> Result<BTreeMap<String, Option<String>>, I18nError> {
    let value: Value = serde_json::from_str(json_src).map_err(|err| I18nError::InvalidCatalog {
        locale: locale.bcp47_tag(),
        reason: err.to_string(),
    })?;

    let Value::Object(root) = value else {
        return Err(I18nError::InvalidCatalog {
            locale: locale.bcp47_tag(),
            reason: "root JSON value must be an object".to_owned(),
        });
    };

    let mut out = BTreeMap::new();
    flatten_object(locale, &root, "", 1, &mut out)?;
    Ok(out)
}

pub(super) fn flatten_object(
    locale: Locale,
    object: &serde_json::Map<String, Value>,
    prefix: &str,
    depth: usize,
    out: &mut BTreeMap<String, Option<String>>,
) -> Result<(), I18nError> {
    if depth > MAX_LOCALE_JSON_DEPTH {
        return Err(I18nError::InvalidCatalog {
            locale: locale.bcp47_tag(),
            reason: format!("JSON nesting depth exceeded {MAX_LOCALE_JSON_DEPTH}"),
        });
    }

    for (raw_key, val) in object {
        if raw_key.starts_with('_') {
            continue;
        }
        let full_key = if prefix.is_empty() {
            raw_key.clone()
        } else {
            format!("{prefix}.{raw_key}")
        };
        if full_key.len() > MAX_KEY_BYTES {
            return Err(I18nError::InvalidCatalog {
                locale: locale.bcp47_tag(),
                reason: format!("key `{full_key}` exceeds {MAX_KEY_BYTES} bytes"),
            });
        }

        match val {
            Value::Object(child) => flatten_object(locale, child, &full_key, depth + 1, out)?,
            Value::String(text) => {
                insert_leaf_checked(locale, out, full_key, Some(text.clone()))?;
            }
            Value::Null => insert_leaf_checked(locale, out, full_key, None)?,
            other => {
                return Err(I18nError::InvalidCatalog {
                    locale: locale.bcp47_tag(),
                    reason: format!("unsupported leaf value for `{full_key}`: {other}"),
                });
            }
        }
    }

    Ok(())
}

pub(super) fn insert_leaf_checked(
    locale: Locale,
    out: &mut BTreeMap<String, Option<String>>,
    key: String,
    value: Option<String>,
) -> Result<(), I18nError> {
    if out.len() >= MAX_CATALOG_KEYS && !out.contains_key(&key) {
        return Err(I18nError::InvalidCatalog {
            locale: locale.bcp47_tag(),
            reason: format!("catalog key count exceeds {MAX_CATALOG_KEYS}"),
        });
    }
    if let Some(ref text) = value
        && text.len() > MAX_INTERPOLATED_BYTES
    {
        return Err(I18nError::InvalidCatalog {
            locale: locale.bcp47_tag(),
            reason: format!("value for `{key}` exceeds {MAX_INTERPOLATED_BYTES} bytes"),
        });
    }
    out.insert(key, value);
    Ok(())
}
