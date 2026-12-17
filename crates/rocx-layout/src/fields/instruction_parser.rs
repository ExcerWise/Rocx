use super::{
    DISALLOWED_FIELD_KEYWORDS, FieldKind, MAX_FIELD_INSTR_LEN, TocSpec, extract_switch_arg,
    first_positional_arg, has_switch_flag, parse_address_block_args, parse_citation_field,
    parse_compare_field, parse_display_barcode_field, parse_eq_field, parse_greeting_line_args,
    parse_hyperlink_field, parse_if_field, parse_index_switches, parse_level_range,
    parse_listnum_field, parse_mail_merge_cond_field, parse_mergefield_args,
    parse_num_format_switches, parse_quote_field, parse_seq_field, parse_set_field,
    parse_symbol_field, parse_ta_field, parse_tc_field, parse_toa_switches, parse_toc_style_map,
    parse_toc_switches, parse_xe_field, strip_trailing_eq_preserve_switches,
    tokenize_field_args_raw,
};

/// Parses an OOXML field instruction string cleanly without backtracking regexes.
#[must_use]
pub fn parse_field_instruction(raw: &str) -> FieldKind {
    if raw.len() > MAX_FIELD_INSTR_LEN {
        return FieldKind::Inert;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return FieldKind::Inert;
    }
    if trimmed.starts_with('=') {
        if rocx_store::is_allowed_formula_instruction(trimmed) {
            return FieldKind::Formula {
                expr: rocx_store::strip_formula_picture(trimmed),
                number_format: rocx_store::extract_formula_picture(trimmed),
            };
        }
        return FieldKind::Inert;
    }
    if let Some((head_kw, rest)) = trimmed.split_once(char::is_whitespace)
        && head_kw.eq_ignore_ascii_case("EQ")
    {
        let cleaned = strip_trailing_eq_preserve_switches(rest);
        return parse_eq_field(cleaned).map_or(FieldKind::Inert, |nodes| FieldKind::Eq { nodes });
    }
    let Some(raw_tokens) = tokenize_field_args_raw(trimmed) else {
        return FieldKind::Inert;
    };
    let Some(kw_raw) = raw_tokens.first().map(|t| &t.value) else {
        return FieldKind::Inert;
    };
    let kw = kw_raw.to_ascii_uppercase();
    if DISALLOWED_FIELD_KEYWORDS.contains(&kw.as_str()) {
        return FieldKind::Inert;
    }
    let raw_args = &raw_tokens[1..];
    let tokens: Vec<String> = raw_tokens.iter().map(|t| t.value.clone()).collect();
    let args = &tokens[1..];
    match kw.as_str() {
        "PAGE" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::Page { format, picture }
        }
        "NUMPAGES" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::NumPages { format, picture }
        }
        "SECTIONPAGES" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::SectionPages { format, picture }
        }
        "SECTION" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::Section { format, picture }
        }
        "DATE" => FieldKind::Date {
            picture: extract_switch_arg(args, "\\@"),
        },
        "CREATEDATE" => FieldKind::CreateDate {
            picture: extract_switch_arg(args, "\\@"),
        },
        "SAVEDATE" => FieldKind::SaveDate {
            picture: extract_switch_arg(args, "\\@"),
        },
        "PRINTDATE" => FieldKind::PrintDate {
            picture: extract_switch_arg(args, "\\@"),
        },
        "TIME" => FieldKind::Time {
            picture: extract_switch_arg(args, "\\@"),
        },
        "TITLE" | "AUTHOR" | "SUBJECT" | "KEYWORDS" | "LASTSAVEDBY" | "COMMENTS" => {
            FieldKind::DocProperty { name: kw }
        }
        "DOCPROPERTY" => first_positional_arg("DOCPROPERTY", args)
            .map_or(FieldKind::Inert, |name| FieldKind::DocProperty { name }),
        "DOCVARIABLE" => first_positional_arg("DOCVARIABLE", args)
            .map_or(FieldKind::Inert, |name| FieldKind::DocVariable { name }),
        "FILENAME" => FieldKind::FileName {
            include_path: has_switch_flag(args, "\\p"),
        },
        "TEMPLATE" => FieldKind::Template {
            include_path: has_switch_flag(args, "\\p"),
        },
        "NUMWORDS" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::NumWords { format, picture }
        }
        "NUMCHARS" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::NumChars { format, picture }
        }
        "EDITTIME" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::EditTime { format, picture }
        }
        "REVNUM" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::RevNum { format, picture }
        }
        "FILESIZE" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::FileSize {
                kilobytes: has_switch_flag(args, "\\k"),
                megabytes: has_switch_flag(args, "\\m"),
                format,
                picture,
            }
        }
        "USERNAME" => FieldKind::UserName {
            override_name: first_positional_arg("USERNAME", args),
        },
        "USERINITIALS" => FieldKind::UserInitials {
            override_initials: first_positional_arg("USERINITIALS", args),
        },
        "USERADDRESS" => FieldKind::UserAddress {
            override_address: first_positional_arg("USERADDRESS", args),
        },
        "IF" => parse_if_field(raw_args),
        "COMPARE" => parse_compare_field(raw_args),
        "SET" => parse_set_field(args),
        "QUOTE" => parse_quote_field(args),
        "LISTNUM" => parse_listnum_field(args),
        "AUTONUM" => FieldKind::AutoNum,
        "AUTONUMLGL" => FieldKind::AutoNumLgl {
            no_trailing_period: has_switch_flag(args, "\\e"),
        },
        "AUTONUMOUT" => FieldKind::AutoNumOut,
        "SYMBOL" => parse_symbol_field(args),
        "DISPLAYBARCODE" | "BARCODE" => parse_display_barcode_field(&kw, args),
        "SEQ" => parse_seq_field(args),
        "REF" => {
            first_positional_arg("REF", args).map_or(FieldKind::Inert, |bookmark| FieldKind::Ref {
                bookmark,
                hyperlink: has_switch_flag(args, "\\h"),
                relative_position: has_switch_flag(args, "\\p"),
            })
        }
        "PAGEREF" => {
            let (format, _) = parse_num_format_switches(args);
            first_positional_arg("PAGEREF", args).map_or(FieldKind::Inert, |bookmark| {
                FieldKind::PageRef {
                    bookmark,
                    format,
                    hyperlink: has_switch_flag(args, "\\h"),
                    relative_position: has_switch_flag(args, "\\p"),
                }
            })
        }
        "NOTEREF" => first_positional_arg("NOTEREF", args).map_or(FieldKind::Inert, |bookmark| {
            FieldKind::NoteRef {
                bookmark,
                hyperlink: has_switch_flag(args, "\\h"),
                relative_position: has_switch_flag(args, "\\p"),
            }
        }),
        "STYLEREF" => {
            first_positional_arg("STYLEREF", args).map_or(FieldKind::Inert, |style_name| {
                FieldKind::StyleRef {
                    style_name,
                    last_on_page: has_switch_flag(args, "\\l"),
                    number_only: has_switch_flag(args, "\\s") || has_switch_flag(args, "\\n"),
                }
            })
        }
        "TOC" => FieldKind::Toc(parse_toc_switches(args)),
        "INDEX" => FieldKind::Index(parse_index_switches(args)),
        "TC" => parse_tc_field(args),
        "XE" => parse_xe_field(raw_args, args),
        "TA" => parse_ta_field(args),
        "TOA" => FieldKind::Toa(parse_toa_switches(args)),
        "FORMCHECKBOX" => FieldKind::FormCheckBox,
        "FORMDROPDOWN" => FieldKind::FormDropDown,
        "FORMTEXT" => FieldKind::FormText,
        "HYPERLINK" => parse_hyperlink_field(args),
        "CITATION" => parse_citation_field(args),
        "BIBLIOGRAPHY" => FieldKind::Bibliography,
        "MERGEFIELD" => parse_mergefield_args(args).map_or(FieldKind::Inert, FieldKind::MergeField),
        "NEXT" => FieldKind::Next,
        "NEXTIF" => parse_mail_merge_cond_field(raw_args, true),
        "SKIPIF" => parse_mail_merge_cond_field(raw_args, false),
        "MERGEREC" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::MergeRec { format, picture }
        }
        "MERGESEQ" => {
            let (format, picture) = parse_num_format_switches(args);
            FieldKind::MergeSeq { format, picture }
        }
        "ADDRESSBLOCK" => FieldKind::AddressBlock(parse_address_block_args(args)),
        "GREETINGLINE" => FieldKind::GreetingLine(parse_greeting_line_args(args)),
        _ => FieldKind::Inert,
    }
}

pub(super) struct FieldToken {
    pub(super) value: String,
    pub(super) raw_quoted: String,
    pub(super) was_quoted: bool,
}

pub(super) fn apply_toc_switch(
    args: &[String],
    i: usize,
    spec: &mut TocSpec,
    explicit_outline: &mut bool,
    explicit_u: &mut bool,
) -> usize {
    match args[i].to_ascii_lowercase().as_str() {
        "\\o" => {
            if let Some(range) = args.get(i + 1)
                && let Some(parsed) = parse_level_range(range)
            {
                spec.outline_range = Some(parsed);
                *explicit_outline = true;
            }
            2
        }
        "\\u" => {
            spec.use_outline_levels = true;
            *explicit_u = true;
            1
        }
        "\\h" => {
            spec.hyperlinked = true;
            1
        }
        "\\z" => {
            spec.hide_tab_in_web = true;
            1
        }
        "\\n" => {
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('\\')
                && let Some(range) = parse_level_range(next)
            {
                spec.omit_page_levels = Some(range);
                2
            } else {
                spec.omit_page_levels = Some((1, 9));
                1
            }
        }
        "\\t" => {
            if let Some(mapping) = args.get(i + 1) {
                parse_toc_style_map(mapping, &mut spec.custom_styles);
            }
            2
        }
        "\\f" => {
            spec.include_tc = true;
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('\\')
            {
                spec.tc_identifier = Some(next.clone());
                2
            } else {
                1
            }
        }
        "\\c" => {
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('\\')
            {
                spec.caption_label = Some(next.clone());
                spec.include_caption_label_and_number = true;
                2
            } else {
                1
            }
        }
        "\\a" => {
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('\\')
            {
                spec.caption_label = Some(next.clone());
                spec.include_caption_label_and_number = false;
                2
            } else {
                1
            }
        }
        _ => 1,
    }
}

#[derive(Clone, Copy)]
pub(super) enum RefDfsState {
    Gray,
    Black { blocked: bool, max_depth: usize },
}
