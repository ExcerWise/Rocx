use super::{
    FieldEvalCtx, FieldKind, GeneralFieldSwitches, LegacyFormField, LegacyFormKind, NumberFormat,
    RefEvalState, SimpleFieldInput, TableFormulaGrid, eval_compare_condition,
    evaluate_autonumlgl_field, evaluate_autonumout_field, evaluate_citation_field,
    evaluate_filesize_field, evaluate_listnum_field, evaluate_mail_merge_field,
    evaluate_noteref_field, evaluate_pageref_field, evaluate_ref_field,
    evaluate_table_cell_formula, evaluate_useraddress_field, evaluate_userinitials_field,
    evaluate_username_field, extract_seq_raw_label, format_datetime, format_number_or_picture,
    parse_iso8601_datetime, resolve_styleref, tokens_plain_text, truncate_utf8_bytes_local,
};

pub(super) fn evaluate_dynamic_field(
    kind: &FieldKind,
    switches: &GeneralFieldSwitches,
    input: &SimpleFieldInput<'_>,
    ctx: &mut FieldEvalCtx<'_>,
    ref_state: &mut RefEvalState,
) -> Option<String> {
    match kind {
        FieldKind::Page { format, picture } => {
            let base = format_number_or_picture(
                ctx.page_info.display_page_number,
                (*format).unwrap_or(ctx.page_info.page_number_format),
                picture.as_deref(),
            );
            Some(if let Some(prefix) = &ctx.page_info.chapter_prefix {
                format!("{prefix}{base}")
            } else {
                base
            })
        }
        FieldKind::NumPages { format, picture } => {
            let val = if ctx.is_pass_two {
                ctx.settlement.total_pages.max(1) as u32
            } else {
                1
            };
            Some(format_number_or_picture(
                val,
                (*format).unwrap_or(NumberFormat::Decimal),
                picture.as_deref(),
            ))
        }
        FieldKind::SectionPages { format, picture } => {
            let val = if ctx.is_pass_two {
                ctx.page_info.section_page_count.max(1) as u32
            } else {
                1
            };
            Some(format_number_or_picture(
                val,
                (*format).unwrap_or(NumberFormat::Decimal),
                picture.as_deref(),
            ))
        }
        FieldKind::Section { format, picture } => Some(format_number_or_picture(
            (ctx.page_info.section_index + 1) as u32,
            (*format).unwrap_or(NumberFormat::Decimal),
            picture.as_deref(),
        )),
        FieldKind::Date { picture } => ctx
            .reference_datetime
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("yyyy-MM-dd"))),
        FieldKind::CreateDate { picture } => ctx
            .metadata
            .created
            .as_deref()
            .and_then(parse_iso8601_datetime)
            .or(ctx.reference_datetime)
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("yyyy-MM-dd"))),
        FieldKind::SaveDate { picture } => ctx
            .metadata
            .modified
            .as_deref()
            .and_then(parse_iso8601_datetime)
            .or(ctx.reference_datetime)
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("yyyy-MM-dd"))),
        FieldKind::PrintDate { picture } => ctx
            .metadata
            .last_printed
            .as_deref()
            .and_then(parse_iso8601_datetime)
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("yyyy-MM-dd"))),
        FieldKind::Time { picture } => ctx
            .reference_datetime
            .map(|dt| format_datetime(dt, picture.as_deref().unwrap_or("HH:mm"))),
        FieldKind::DocProperty { name } => ctx.metadata.get_property(name).map(str::to_owned),
        FieldKind::DocVariable { name } => ctx.metadata.get_doc_variable(name).map(str::to_owned),
        FieldKind::FileName { include_path } => ctx.document_filename.map(|name| {
            if *include_path {
                name.to_owned()
            } else {
                name.rsplit(['/', '\\']).next().unwrap_or(name).to_owned()
            }
        }),
        FieldKind::Template { include_path } => {
            let target = ctx
                .metadata
                .attached_template
                .as_deref()
                .unwrap_or("Normal.dotm");
            Some(if *include_path {
                target.to_owned()
            } else {
                target
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(target)
                    .to_owned()
            })
        }
        FieldKind::NumWords { format, picture } => {
            let val = if ctx.is_pass_two {
                ctx.settlement.total_words.min(u64::from(u32::MAX)) as u32
            } else {
                0
            };
            Some(format_number_or_picture(
                val,
                (*format).unwrap_or(NumberFormat::Decimal),
                picture.as_deref(),
            ))
        }
        FieldKind::NumChars { format, picture } => {
            let val = if ctx.is_pass_two {
                ctx.settlement.total_chars.min(u64::from(u32::MAX)) as u32
            } else {
                0
            };
            Some(format_number_or_picture(
                val,
                (*format).unwrap_or(NumberFormat::Decimal),
                picture.as_deref(),
            ))
        }
        FieldKind::EditTime { format, picture } => ctx
            .metadata
            .custom_properties
            .get("totaltime")
            .and_then(|s| s.trim().parse::<u32>().ok())
            .map(|val| {
                format_number_or_picture(
                    val,
                    (*format).unwrap_or(NumberFormat::Decimal),
                    picture.as_deref(),
                )
            }),
        FieldKind::RevNum { format, picture } => ctx
            .metadata
            .revision
            .as_deref()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .map(|val| {
                format_number_or_picture(
                    val,
                    (*format).unwrap_or(NumberFormat::Decimal),
                    picture.as_deref(),
                )
            }),
        FieldKind::FileSize {
            kilobytes,
            megabytes,
            format,
            picture,
        } => evaluate_filesize_field(*kilobytes, *megabytes, *format, picture.as_deref(), ctx),
        FieldKind::UserName { override_name } => {
            evaluate_username_field(override_name.as_deref(), input.cached_tokens, ctx)
        }
        FieldKind::UserInitials { override_initials } => {
            evaluate_userinitials_field(override_initials.as_deref(), input.cached_tokens, ctx)
        }
        FieldKind::UserAddress { override_address } => {
            evaluate_useraddress_field(override_address.as_deref(), input.cached_tokens, ctx)
        }
        FieldKind::If {
            expr1,
            op,
            expr2,
            true_text,
            false_text,
        } => eval_compare_condition(expr1, op, expr2).map(|cond| {
            if cond {
                true_text.clone()
            } else {
                false_text.clone()
            }
        }),
        FieldKind::Compare { expr1, op, expr2 } => {
            eval_compare_condition(expr1, op, expr2).map(|c| if c { "1" } else { "0" }.to_owned())
        }
        FieldKind::Set { bookmark, value } => {
            if ctx.runtime.set_variables.len() < 4_096 {
                let bounded =
                    truncate_utf8_bytes_local(value, crate::limits::MAX_BOOKMARK_TEXT_BYTES);
                ctx.runtime
                    .set_variables
                    .insert(bookmark.clone(), bounded.to_owned());
            }
            Some(String::new())
        }
        FieldKind::Quote { text } => Some(text.clone()),
        FieldKind::ListNum {
            name,
            level,
            start_at,
        } => Some(evaluate_listnum_field(name, *level, *start_at, ctx)),
        FieldKind::AutoNum => {
            let cnt = &mut ctx.runtime.autonum_counters[0];
            *cnt = cnt.saturating_add(1);
            Some(format!("{cnt}."))
        }
        FieldKind::AutoNumLgl { no_trailing_period } => {
            Some(evaluate_autonumlgl_field(*no_trailing_period, ctx))
        }
        FieldKind::AutoNumOut => Some(evaluate_autonumout_field(ctx)),
        FieldKind::Seq {
            identifier,
            repeat_current,
            reset_to,
            hide,
            format,
            picture,
        } => {
            let counter = ctx.seq_counters.entry(identifier.clone()).or_insert(0);
            if let Some(r) = reset_to {
                *counter = *r;
            } else if !repeat_current {
                *counter = counter.saturating_add(1);
            } else if *counter == 0 {
                *counter = 1;
            }
            if *hide {
                Some(String::new())
            } else {
                let raw_label = extract_seq_raw_label(input.instr, identifier);
                ctx.extra_seq_entries.push((raw_label, *counter));
                Some(format_number_or_picture(
                    *counter,
                    (*format).unwrap_or(NumberFormat::Decimal),
                    picture.as_deref(),
                ))
            }
        }
        FieldKind::Ref {
            bookmark,
            relative_position,
            ..
        } => evaluate_ref_field(bookmark, *relative_position, ctx, ref_state),
        FieldKind::PageRef {
            bookmark,
            format,
            relative_position,
            ..
        } => evaluate_pageref_field(bookmark, *format, *relative_position, ctx),
        FieldKind::NoteRef {
            bookmark,
            relative_position,
            ..
        } => evaluate_noteref_field(bookmark, *relative_position, input, ctx),
        FieldKind::StyleRef {
            style_name,
            last_on_page,
            number_only,
        } => resolve_styleref(style_name, *last_on_page, *number_only, ctx),
        FieldKind::FormCheckBox => {
            if let Some(LegacyFormField {
                kind: LegacyFormKind::CheckBox { checked },
                ..
            }) = input.legacy_form
            {
                Some(if *checked {
                    "\u{2612}".to_owned()
                } else {
                    "\u{2610}".to_owned()
                })
            } else {
                None
            }
        }
        FieldKind::FormDropDown => {
            if let Some(LegacyFormField {
                kind: LegacyFormKind::DropDown { selected },
                ..
            }) = input.legacy_form
            {
                selected.clone()
            } else {
                None
            }
        }
        FieldKind::FormText => {
            let cached = tokens_plain_text(input.cached_tokens);
            if !cached.is_empty() {
                Some(cached)
            } else if let Some(LegacyFormField {
                kind: LegacyFormKind::TextInput { default_text },
                ..
            }) = input.legacy_form
            {
                Some(default_text.clone())
            } else {
                None
            }
        }
        FieldKind::Formula {
            expr,
            number_format,
        } => ctx
            .table_formula_results
            .and_then(|results| results.get(&input.node_id))
            .cloned()
            .or_else(|| {
                let res = evaluate_table_cell_formula(
                    &TableFormulaGrid::default(),
                    0,
                    0,
                    expr,
                    number_format.as_deref(),
                );
                (!res.starts_with('!')).then_some(res)
            }),
        FieldKind::Citation {
            tag,
            pages,
            suppress_author,
            suppress_year,
            suppress_title,
        } => evaluate_citation_field(
            tag,
            pages.as_deref(),
            *suppress_author,
            *suppress_year,
            *suppress_title,
            ctx,
        ),
        FieldKind::MergeField(_)
        | FieldKind::Next
        | FieldKind::NextIf { .. }
        | FieldKind::SkipIf { .. }
        | FieldKind::MergeRec { .. }
        | FieldKind::MergeSeq { .. }
        | FieldKind::AddressBlock(_)
        | FieldKind::GreetingLine(_) => evaluate_mail_merge_field(kind, switches, ctx),
        _ => None,
    }
}
