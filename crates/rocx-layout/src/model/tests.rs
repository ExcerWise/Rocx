use std::collections::BTreeMap;
use std::sync::Arc;

use rocx_contracts::{
    AuthorColorIndex, DocumentViewMode, MarkupFilter, MarkupViewMode, NodeId, PartId,
    RevisionDecoration,
};
use rocx_fonts::{
    FontKey, GlyphSynthesis, TextDirection, VerticalLayoutMode, VerticalRunOrientation,
};
use rocx_proof::{ProofCategory, ProofSeverity, ProofSpan};

use super::{
    BlockBox, DocumentLayout, FormattingMarkBox, FormattingMarkKind, LineBox, PageCommentAnchor,
    PageLayout, ParagraphBox, PositionedCommentHighlight, PositionedProofSpan, PositionedRun,
    PositionedRunKind, SdtControlBox, SectionColumnBox, SubDocumentBox, TabLeaderBox,
};
use crate::cascade::{TabStopLeader, UnderlineStyle, VerticalAlign};
use crate::theme::RgbColor;

fn sample_proof_span() -> ProofSpan {
    ProofSpan {
        paragraph_id: NodeId(10),
        utf16_start: 0,
        utf16_end: 4,
        category: ProofCategory::Spelling,
        severity: ProofSeverity::Error,
        code: "spelling.unknown_word".to_owned(),
        message: "Unknown word".to_owned(),
        suggestions: vec!["Hello".to_owned()],
        compliance: None,
    }
}

fn sample_page(para: ParagraphBox) -> PageLayout {
    PageLayout {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: Arc::from("1"),
        section_index: 0,
        section_page_index: 0,
        section_page_count: 1,
        width_pt: 612.0,
        height_pt: 792.0,
        content_rect: kurbo::Rect::new(72.0, 72.0, 540.0, 720.0),
        is_blank_filler: false,
        columns: Arc::from([SectionColumnBox {
            column_index: 0,
            rect: kurbo::Rect::new(72.0, 72.0, 540.0, 720.0),
            blocks: Arc::from([BlockBox::Paragraph(Arc::new(para))]),
        }]),
        column_separators: Arc::from([]),
        headers: Arc::from([]),
        footers: Arc::from([]),
        watermarks: Arc::from([]),
        footnotes: Arc::from([]),
        endnotes: Arc::from([]),
        note_separators: Arc::from([]),
        note_separator_blocks: Arc::from([]),
        page_borders: Arc::from([]),
        page_borders_in_front: true,
        paper_tray_id: None,
        forms_protected: false,
        floating_anchors: Arc::from([]),
        comment_highlights: Vec::new(),
        comment_anchors: Vec::new(),
        comment_balloons: Vec::new(),
        author_colors: BTreeMap::new(),
        line_numbers: Arc::from([]),
        text_direction: TextDirection::LrTb,
    }
}

fn base_paragraph() -> ParagraphBox {
    let part_id = PartId::new("word/document.xml").expect("valid part id");
    let run = PositionedRun {
        part_id: part_id.clone(),
        paragraph_id: NodeId(10),
        utf16_start: 0,
        utf16_len: 4,
        is_rtl: false,
        x_pt: 72.0,
        baseline_y_pt: 84.0,
        width_pt: 24.0,
        ascent_pt: 10.0,
        descent_pt: 3.0,
        font_key: FontKey(1),
        font_size_pt: 11.0,
        synthesis: GlyphSynthesis::default(),
        color: RgbColor::new(0, 0, 0),
        underline: UnderlineStyle::Single,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::from([]),
        extras: None,
        vertical_orientation: VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: crate::text_effects::LegacyTextEffects::default(),
    };
    let tl = TabLeaderBox {
        rect: kurbo::Rect::new(96.0, 72.0, 200.0, 86.0),
        baseline_y_pt: 84.0,
        leader: TabStopLeader::Dot,
        leader_char: '.',
        offset_pt: 2.0,
        advance_pt: 4.0,
        glyph_count: 10,
        font_key: FontKey(1),
        font_size_pt: 11.0,
        synthesis: GlyphSynthesis::default(),
        glyph_id: 17,
        color: RgbColor::new(0, 0, 0),
    };
    let line = LineBox {
        line_index: 0,
        rect: kurbo::Rect::new(72.0, 72.0, 200.0, 88.0),
        baseline_y_pt: 84.0,
        ascent_pt: 10.0,
        descent_pt: 3.0,
        is_rtl: false,
        is_last_line_of_paragraph: true,
        ended_by_manual_break: false,
        ended_by_page_break: false,
        ended_with_hyphen: false,
        utf16_start: 0,
        utf16_end: 4,
        runs: Arc::from([run]),
        spacers: Arc::from([]),
        list_bullet_image: None,
        tab_leaders: Arc::from([tl]),
        shadings: Arc::from([]),
        inline_borders: Arc::from([]),
        formatting_marks: Arc::from([]),
        proof_squiggles: Arc::from([]),
        language_spans: Arc::from([]),
        has_change_bar: false,
        change_bar_author_color: None,
        vertical_mode: VerticalLayoutMode::Horizontal,
    };
    ParagraphBox {
        part_id,
        paragraph_id: NodeId(10),
        style_id: Some(Arc::from("Normal")),
        rect: kurbo::Rect::new(72.0, 72.0, 540.0, 88.0),
        content_rect: kurbo::Rect::new(72.0, 72.0, 540.0, 88.0),
        utf16_len: 4,
        is_rtl: false,
        empty_line_height_pt: 14.0,
        empty_baseline_y_pt: 11.0,
        empty_caret_x_pt: 72.0,
        lines: Arc::from([line]),
        borders: Arc::from([]),
        shadings: Arc::from([]),
        proof_spans: Arc::from([]),
        proof_squiggles: Arc::from([]),
        space_before_collapsed_pt: 0.0,
        space_after_collapsed_pt: 0.0,
        contextual_spacing_applied: false,
        keep_next: false,
        keep_lines: false,
        page_break_before: false,
        redacted: false,
        vertical_mode: VerticalLayoutMode::Horizontal,
        sdt_controls: Arc::from([]),
    }
}

fn mutate_line(para: &mut ParagraphBox, f: impl FnOnce(&mut LineBox)) {
    let mut lines = para.lines.to_vec();
    f(&mut lines[0]);
    para.lines = Arc::from(lines);
}

#[test]
fn content_hash_is_sensitive_to_all_semantic_and_painted_fields() {
    let base_para = base_paragraph();
    let base_hash = sample_page(base_para.clone()).content_hash();

    let assert_diff = |label: &str, mutator: fn(&mut ParagraphBox)| {
        let mut mutated = base_para.clone();
        mutator(&mut mutated);
        assert_ne!(
            sample_page(mutated).content_hash(),
            base_hash,
            "mutating {label} must change PageLayout::content_hash"
        );
    };

    assert_diff("p.proof_spans", |p| {
        p.proof_spans = Arc::from([sample_proof_span()]);
    });
    assert_diff("p.sdt_controls", |p| {
        p.sdt_controls = Arc::from([SdtControlBox {
            node_id: NodeId(99),
            control_kind: Arc::from("checkbox"),
            alias: Some(Arc::from("Approve")),
            tag: Some(Arc::from("tag1")),
            display_value: Arc::from("☒"),
            checked: Some(true),
            utf16_range: Some((0, 1)),
            rect: kurbo::Rect::new(10.0, 20.0, 22.0, 32.0),
            lock: rocx_store::ContentControlLock::Unlocked,
            is_placeholder: false,
            items: Arc::from([]),
            date_format: None,
            tab_index: Some(1),
            validation_error: None,
        }]);
    });
    assert_diff("p.keep_next", |p| p.keep_next = true);
    assert_diff("p.keep_lines", |p| p.keep_lines = true);
    assert_diff("p.page_break_before", |p| p.page_break_before = true);
    assert_diff("p.space_before_collapsed_pt", |p| {
        p.space_before_collapsed_pt = 6.0;
    });
    assert_diff("p.space_after_collapsed_pt", |p| {
        p.space_after_collapsed_pt = 8.0;
    });
    assert_diff("p.contextual_spacing_applied", |p| {
        p.contextual_spacing_applied = true;
    });
    assert_diff("tl.font_size_pt", |p| {
        mutate_line(p, |l| {
            let mut leaders = l.tab_leaders.to_vec();
            leaders[0].font_size_pt = 14.0;
            l.tab_leaders = Arc::from(leaders);
        });
    });
    assert_diff("tl.synthesis", |p| {
        mutate_line(p, |l| {
            let mut leaders = l.tab_leaders.to_vec();
            leaders[0].synthesis.faux_bold = true;
            l.tab_leaders = Arc::from(leaders);
        });
    });
    assert_diff("line.proof_squiggles", |p| {
        mutate_line(p, |l| {
            l.proof_squiggles = Arc::from([PositionedProofSpan {
                span: sample_proof_span(),
                line_index: 0,
                x_pt: 72.0,
                width_pt: 24.0,
                baseline_y_pt: 84.0,
            }]);
        });
    });
    assert_diff("run.underline_color", |p| {
        mutate_line(p, |l| {
            let mut runs = l.runs.to_vec();
            runs[0].underline_color = Some(RgbColor::new(255, 0, 0));
            l.runs = Arc::from(runs);
        });
    });
    assert_diff("run.hyperlink_target", |p| {
        mutate_line(p, |l| {
            let mut runs = l.runs.to_vec();
            runs[0].hyperlink_target = Some(Arc::new("https://example.com".to_owned()));
            l.runs = Arc::from(runs);
        });
    });
    assert_diff("run.variation_coords", |p| {
        mutate_line(p, |l| {
            let mut runs = l.runs.to_vec();
            runs[0].extras = super::PositionedRunExtras::pack(
                Some(Arc::new(vec![
                    rocx_contracts::FontVariationCoord::new(*b"wght", 700.0).expect("valid coord"),
                ])),
                None,
                None,
            );
            l.runs = Arc::from(runs);
        });
    });
    assert_diff("run.revision_decoration", |p| {
        mutate_line(p, |l| {
            let mut runs = l.runs.to_vec();
            runs[0].revision_decoration = Some(RevisionDecoration {
                kind: rocx_contracts::RevisionKind::Insertion,
                author_color: AuthorColorIndex(2),
            });
            l.runs = Arc::from(runs);
        });
    });
    assert_diff("line.has_change_bar", |p| {
        mutate_line(p, |l| l.has_change_bar = true);
    });
    assert_diff("line.ended_with_hyphen", |p| {
        mutate_line(p, |l| l.ended_with_hyphen = true);
    });
    assert_diff("line.vertical_mode", |p| {
        mutate_line(p, |l| l.vertical_mode = VerticalLayoutMode::VerticalUax50Rl);
    });
    assert_diff("run.vertical_orientation", |p| {
        mutate_line(p, |l| {
            let mut runs = l.runs.to_vec();
            runs[0].vertical_orientation = VerticalRunOrientation::RotatedCcw90;
            l.runs = Arc::from(runs);
        });
    });
    assert_diff("line.change_bar_author_color", |p| {
        mutate_line(p, |l| l.change_bar_author_color = Some(AuthorColorIndex(1)));
    });
    assert_diff("line.formatting_marks", |p| {
        mutate_line(p, |l| {
            l.formatting_marks = Arc::from([FormattingMarkBox {
                kind: FormattingMarkKind::ParagraphMark,
                x_pt: 96.0,
                baseline_y_pt: 84.0,
                font_size_pt: 11.0,
                advance_pt: 0.0,
            }]);
        });
    });
    assert_diff("line.list_bullet_image", |p| {
        mutate_line(p, |l| {
            l.list_bullet_image = Some(Arc::new(super::ListMarkerImage {
                numbering_part_id: PartId::new("word/numbering.xml").expect("valid part"),
                rel_id: Arc::from("rIdPic1"),
                rect: kurbo::Rect::new(54.0, 73.0, 65.0, 84.0),
            }));
        });
    });

    let mut page_with_hl = sample_page(base_para.clone());
    page_with_hl
        .comment_highlights
        .push(PositionedCommentHighlight {
            comment_id: "c1".to_owned(),
            x_pt: 72.0,
            y_pt: 72.0,
            width_pt: 24.0,
            height_pt: 14.0,
            author_color: AuthorColorIndex(0),
        });
    assert_ne!(page_with_hl.content_hash(), base_hash);

    let mut page_with_anchor = sample_page(base_para.clone());
    page_with_anchor.comment_anchors.push(PageCommentAnchor {
        comment_id: "c1".to_owned(),
        part_id: base_para.part_id.clone(),
        paragraph_id: base_para.paragraph_id,
        anchor_y_pt: 84.0,
    });
    assert_ne!(page_with_anchor.content_hash(), base_hash);

    let mut page_with_author = sample_page(base_para.clone());
    page_with_author
        .author_colors
        .insert("Alice".to_owned(), AuthorColorIndex(0));
    assert_ne!(page_with_author.content_hash(), base_hash);

    // Signed zero canonicalization on collapsed spacing floats.
    let mut neg_zero = base_para.clone();
    neg_zero.space_before_collapsed_pt = -0.0;
    neg_zero.space_after_collapsed_pt = -0.0;
    assert_eq!(sample_page(neg_zero).content_hash(), base_hash);

    let base_doc = DocumentLayout {
        pages: Arc::from([Arc::new(sample_page(base_para))]),
        bookmarks: BTreeMap::new(),
        section_count: 1,
        style_cache_token: [0; 32],
        compat_mode_class: crate::compat::CompatibilityModeClass::Modern,
        toc_entries: Arc::from([]),
        caption_entries: Arc::from([]),
        index_entries: Arc::from([]),
        cited_tags: Arc::from([]),
        markup_mode: MarkupViewMode::NoMarkup,
        markup_filter: MarkupFilter::default(),
        view_mode: DocumentViewMode::PrintLayout,
        viewport_width_pt: None,
        paragraph_composer: super::ParagraphComposerMode::Greedy,
        page_background: None,
        mail_merge_skipped: false,
        query_index: super::LayoutQueryIndex::default(),
    };
    let mut diff_mode_doc = base_doc.clone();
    diff_mode_doc.markup_mode = MarkupViewMode::AllMarkup;
    assert_ne!(base_doc.layout_hash(), diff_mode_doc.layout_hash());

    let mut diff_filter_doc = base_doc.clone();
    diff_filter_doc.markup_filter.show_comments = false;
    assert_ne!(base_doc.layout_hash(), diff_filter_doc.layout_hash());

    let mut diff_view_doc = base_doc.clone();
    diff_view_doc.view_mode = DocumentViewMode::WebLayout;
    assert_ne!(base_doc.layout_hash(), diff_view_doc.layout_hash());

    let mut diff_vp_doc = diff_view_doc.clone();
    diff_vp_doc.viewport_width_pt = Some(900);
    assert_ne!(diff_view_doc.layout_hash(), diff_vp_doc.layout_hash());
}

#[test]
fn subdocument_content_hash_is_sensitive_to_all_fields() {
    let part_id = PartId::new("word/document.xml").expect("part id");
    let base_sub = SubDocumentBox {
        part_id: part_id.clone(),
        node_id: NodeId(77),
        rel_id: "rId10".to_owned(),
        target_path: "chapters/ch1.docx".to_owned(),
        rect: kurbo::Rect::new(72.0, 96.0, 540.0, 130.0),
        locked: false,
    };
    let make_page = |sd: SubDocumentBox| {
        let mut p = sample_page(base_paragraph());
        let mut col = p.columns[0].clone();
        let mut blocks = col.blocks.to_vec();
        blocks.push(BlockBox::SubDocument(Arc::new(sd)));
        col.blocks = Arc::from(blocks);
        p.columns = Arc::from([col]);
        p
    };
    let base_hash = make_page(base_sub.clone()).content_hash();

    let mut d_rel = base_sub.clone();
    d_rel.rel_id = "rId11".to_owned();
    assert_ne!(make_page(d_rel).content_hash(), base_hash);

    let mut d_target = base_sub.clone();
    d_target.target_path = "chapters/ch2.docx".to_owned();
    assert_ne!(make_page(d_target).content_hash(), base_hash);

    let mut d_rect = base_sub.clone();
    d_rect.rect = kurbo::Rect::new(72.0, 100.0, 540.0, 134.0);
    assert_ne!(make_page(d_rect).content_hash(), base_hash);

    let mut d_locked = base_sub.clone();
    d_locked.locked = true;
    assert_ne!(make_page(d_locked).content_hash(), base_hash);

    let mut d_node = base_sub;
    d_node.node_id = NodeId(78);
    assert_ne!(make_page(d_node).content_hash(), base_hash);
}

#[test]
fn drawing_box_image_effects_hash_is_backward_compatible_and_sensitive() {
    use rocx_contracts::{ImageColorMode, ImageEffectsSpec};

    use super::{AnchorPlacement, CropRectFraction, DrawingBox};

    let part_id = PartId::new("word/document.xml").expect("part id");
    let base_drawing = DrawingBox {
        node_id: NodeId(55),
        part_id,
        embed_rel_id: Some(Arc::from("rId5")),
        rect: kurbo::Rect::new(72.0, 96.0, 216.0, 240.0),
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: None,
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 0.0,
        textbox_blocks: Arc::from([]),
        image_effects: None,
        stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from([]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };
    let make_page = |db: DrawingBox| {
        let mut page = sample_page(base_paragraph());
        page.floating_anchors = Arc::from([AnchorPlacement {
            node_id: db.node_id,
            rect: db.rect,
            behind_doc: false,
            allow_overlap: false,
            wrap_polygon_pt: Arc::from([]),
            drawing: Some(Arc::new(db)),
        }]);
        page
    };

    let hash_none = make_page(base_drawing.clone()).content_hash();

    // Confirm zero extra bytes hashed when image_effects is None via manual LayoutHasher check.
    let mut raw_h1 = super::LayoutHasher::new();
    super::hash_drawing_box(&mut raw_h1, &base_drawing);
    let mut identity_fx = base_drawing.clone();
    identity_fx.image_effects = Some(Box::new(ImageEffectsSpec::default()));
    let mut raw_h2 = super::LayoutHasher::new();
    super::hash_drawing_box(&mut raw_h2, &identity_fx);
    assert_ne!(raw_h1.finish(), raw_h2.finish());

    // Every ImageEffectsSpec field mutates PageLayout::content_hash() deterministically.
    let fx_base = ImageEffectsSpec {
        color_mode: ImageColorMode::BlackWhite,
        brightness: 10,
        contrast: -5,
        saturation: 20,
        gamma: 1.4,
        red_offset: 3,
        green_offset: -2,
        blue_offset: 4,
        bilevel_threshold: 128,
        ..ImageEffectsSpec::default()
    };
    let mut d_fx = base_drawing.clone();
    d_fx.image_effects = Some(Box::new(fx_base));
    let h_fx = make_page(d_fx.clone()).content_hash();
    assert_ne!(h_fx, hash_none);

    for mutated in [
        ImageEffectsSpec {
            color_mode: ImageColorMode::Washout,
            ..fx_base
        },
        ImageEffectsSpec {
            brightness: 11,
            ..fx_base
        },
        ImageEffectsSpec {
            contrast: -6,
            ..fx_base
        },
        ImageEffectsSpec {
            saturation: 21,
            ..fx_base
        },
        ImageEffectsSpec {
            gamma: 1.5,
            ..fx_base
        },
        ImageEffectsSpec {
            red_offset: 4,
            ..fx_base
        },
        ImageEffectsSpec {
            green_offset: -3,
            ..fx_base
        },
        ImageEffectsSpec {
            blue_offset: 5,
            ..fx_base
        },
        ImageEffectsSpec {
            bilevel_threshold: 200,
            ..fx_base
        },
        ImageEffectsSpec {
            duotone: Some([[0, 0, 0, 255], [255, 200, 100, 255]]),
            ..fx_base
        },
        ImageEffectsSpec {
            color_change_from: Some([255, 0, 0, 255]),
            color_change_to: Some([0, 0, 0, 0]),
            ..fx_base
        },
        ImageEffectsSpec {
            color_replace: Some([10, 20, 30, 255]),
            ..fx_base
        },
        ImageEffectsSpec {
            hue_shift_deg: 45,
            ..fx_base
        },
        ImageEffectsSpec {
            lum_shift: -15,
            ..fx_base
        },
        ImageEffectsSpec {
            tint_hue_deg: 120,
            tint_amount: 35,
            ..fx_base
        },
        ImageEffectsSpec {
            blur_radius_px: 4.0,
            ..fx_base
        },
        ImageEffectsSpec {
            artistic_effect: rocx_contracts::ArtisticImageEffect::GlowEdges,
            artistic_param: 3,
            ..fx_base
        },
    ] {
        let mut d = base_drawing.clone();
        d.image_effects = Some(Box::new(mutated));
        assert_ne!(make_page(d).content_hash(), h_fx);
    }

    // Verify shape stroke_dash / linked_txbx_* / has_overflow mutations alter hash
    // while keeping default values strictly identical.
    for mutate in [
        |d: &mut DrawingBox| d.stroke_dash = rocx_contracts::ShapeStrokeDash::Dash,
        |d: &mut DrawingBox| d.stroke_dash = rocx_contracts::ShapeStrokeDash::Dot,
        |d: &mut DrawingBox| d.stroke_dash = rocx_contracts::ShapeStrokeDash::DashDot,
        |d: &mut DrawingBox| d.linked_txbx_id = Some(42),
        |d: &mut DrawingBox| {
            d.linked_txbx_id = Some(42);
            d.linked_txbx_seq = Some(1);
        },
        |d: &mut DrawingBox| d.has_overflow = true,
    ] {
        let mut d = base_drawing.clone();
        mutate(&mut d);
        assert_ne!(make_page(d).content_hash(), hash_none);
    }

    // Verify DiagramShapeBox::image fields (including unrotated_image_rect) mutate
    // PageLayout::content_hash() and DocumentLayout::layout_hash() without altering non-image shapes.
    let non_img_shape = crate::smartart::DiagramShapeBox {
        rect: kurbo::Rect::new(0.0, 0.0, 40.0, 20.0),
        vector_path: None,
        fill_color: Some(RgbColor::new(10, 20, 30)),
        stroke_color: None,
        stroke_width_pt: 0.0,
        stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
        runs: Vec::new(),
        image: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };
    let mut d_plain_shape = base_drawing.clone();
    d_plain_shape.diagram_shapes = Arc::from([non_img_shape.clone()]);
    let mut raw_plain_a = super::LayoutHasher::new();
    super::hash_diagram_shape_box(&mut raw_plain_a, &non_img_shape);
    let h_plain_shape = make_page(d_plain_shape).content_hash();

    let base_img = crate::smartart::DiagramShapeImage {
        embed_rel_id: Arc::from("rId1"),
        source_part_id: None,
        crop: crate::drawing::CropRectFraction::default(),
        opacity: 1.0,
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        image_effects: None,
        unrotated_image_rect: Some(kurbo::Rect::new(0.0, 0.0, 40.0, 20.0)),
    };
    let img_shape = crate::smartart::DiagramShapeBox {
        image: Some(Box::new(base_img.clone())),
        ..non_img_shape
    };
    let mut d_img_shape = base_drawing.clone();
    d_img_shape.diagram_shapes = Arc::from([img_shape.clone()]);
    let h_img_base = make_page(d_img_shape.clone()).content_hash();
    assert_ne!(h_img_base, h_plain_shape);
    let mut raw_plain_b = super::LayoutHasher::new();
    super::hash_diagram_shape_box(&mut raw_plain_b, &d_img_shape.diagram_shapes[0]);
    assert_ne!(raw_plain_a.finish(), raw_plain_b.finish());

    let mutated_imgs = [
        crate::smartart::DiagramShapeImage {
            embed_rel_id: Arc::from("rId2"),
            ..base_img.clone()
        },
        crate::smartart::DiagramShapeImage {
            source_part_id: Some(PartId::new("word/diagrams/drawing1.xml").unwrap()),
            ..base_img.clone()
        },
        crate::smartart::DiagramShapeImage {
            crop: crate::drawing::CropRectFraction {
                left: 0.25,
                ..base_img.crop
            },
            ..base_img.clone()
        },
        crate::smartart::DiagramShapeImage {
            opacity: 0.5,
            ..base_img.clone()
        },
        crate::smartart::DiagramShapeImage {
            rotation_deg: 45.0,
            ..base_img.clone()
        },
        crate::smartart::DiagramShapeImage {
            flip_h: true,
            ..base_img.clone()
        },
        crate::smartart::DiagramShapeImage {
            flip_v: true,
            ..base_img.clone()
        },
        crate::smartart::DiagramShapeImage {
            image_effects: Some(fx_base),
            ..base_img.clone()
        },
        crate::smartart::DiagramShapeImage {
            unrotated_image_rect: Some(kurbo::Rect::new(2.0, 4.0, 42.0, 24.0)),
            ..base_img.clone()
        },
        crate::smartart::DiagramShapeImage {
            unrotated_image_rect: None,
            ..base_img
        },
    ];
    for mut_img in mutated_imgs {
        let mut s = img_shape.clone();
        s.image = Some(Box::new(mut_img));
        let mut d = base_drawing.clone();
        d.diagram_shapes = Arc::from([s]);
        let page = make_page(d);
        assert_ne!(page.content_hash(), h_img_base);
        let doc_a = super::DocumentLayout {
            pages: Arc::from([Arc::new(make_page(d_img_shape.clone()))]),
            bookmarks: std::collections::BTreeMap::new(),
            section_count: 1,
            style_cache_token: [0; 32],
            compat_mode_class: crate::compat::CompatibilityModeClass::Modern,
            toc_entries: Arc::from([]),
            caption_entries: Arc::from([]),
            index_entries: Arc::from([]),
            cited_tags: Arc::from([]),
            markup_mode: rocx_contracts::MarkupViewMode::Original,
            markup_filter: rocx_contracts::MarkupFilter::default(),
            view_mode: rocx_contracts::DocumentViewMode::PrintLayout,
            viewport_width_pt: None,
            paragraph_composer: super::ParagraphComposerMode::Greedy,
            page_background: None,
            mail_merge_skipped: false,
            query_index: super::LayoutQueryIndex::default(),
        };
        let doc_b = super::DocumentLayout {
            pages: Arc::from([Arc::new(page)]),
            ..doc_a.clone()
        };
        assert_ne!(doc_a.layout_hash(), doc_b.layout_hash());
    }
}
