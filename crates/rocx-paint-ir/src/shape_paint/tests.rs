use kurbo::{Rect, Shape as _};
use rocx_contracts::ShapeStrokeDash;
use rocx_layout::{
    DrawingStyleExtras, GradientStop, RgbColor, ShapeEffectsSpec, ShapeFill, ShapePathFillMode,
    ShapeSubpath, TextGlowEffect, TextOutlineCap, TextOutlineCompound, TextOutlineDash,
    TextOutlineJoin, TextProps3dEffect, TextReflectionEffect, TextScene3dEffect, TextShadowEffect,
};

use super::{ShapePaintArgs, paint_shape_with_extras};
use crate::{DisplayCommand, PageDisplayList};

#[test]
fn shape_paint_renders_effects_subpaths_compound_and_gradient_strokes() {
    let rect = Rect::new(20.0, 20.0, 140.0, 100.0);
    let p0 = rect.to_path(0.1);
    let p1 = Rect::new(30.0, 30.0, 80.0, 70.0).to_path(0.1);
    let extras = DrawingStyleExtras {
        fill_alpha: 0.8,
        stroke_alpha: 0.9,
        stroke_fill: Some(ShapeFill::LinearGradient {
            angle_deg: 45.0,
            stops: vec![
                GradientStop {
                    pos: 0.0,
                    color: RgbColor::new(0xFF, 0x00, 0x00),
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: RgbColor::new(0x00, 0x00, 0xFF),
                    alpha: 1.0,
                },
            ]
            .into(),
        }),
        stroke_cap: TextOutlineCap::Round,
        stroke_join: TextOutlineJoin::Bevel,
        stroke_compound: TextOutlineCompound::ThickThin,
        stroke_prst_dash: Some(TextOutlineDash::LgDash),
        stroke_custom_dash: Some((vec![6.0, 2.0], 0.0)),
        subpaths: vec![
            ShapeSubpath {
                path: p0.clone(),
                fill_mode: ShapePathFillMode::Lighten,
                stroke: true,
            },
            ShapeSubpath {
                path: p1,
                fill_mode: ShapePathFillMode::Darken,
                stroke: false,
            },
        ],
        arrowheads: Vec::new(),
        effects: Some(ShapeEffectsSpec {
            outer_shadow: Some(TextShadowEffect {
                blur_radius_pt: 3.0,
                dist_pt: 4.0,
                dir_deg: 45.0,
                sx: 1.0,
                sy: 1.0,
                kx_deg: 0.0,
                ky_deg: 0.0,
                align: rocx_layout::EffectRectAlign::Bottom,
                color: RgbColor::new(0, 0, 0),
                alpha: 0.5,
            }),
            inner_shadow: Some(TextShadowEffect {
                blur_radius_pt: 2.0,
                dist_pt: 2.0,
                dir_deg: 45.0,
                sx: 1.0,
                sy: 1.0,
                kx_deg: 0.0,
                ky_deg: 0.0,
                align: rocx_layout::EffectRectAlign::Center,
                color: RgbColor::new(0, 0, 0),
                alpha: 0.4,
            }),
            glow: Some(TextGlowEffect {
                radius_pt: 4.0,
                color: RgbColor::new(0xFF, 0xC0, 0x00),
                alpha: 0.7,
            }),
            reflection: Some(TextReflectionEffect {
                blur_radius_pt: 1.0,
                start_alpha: 0.5,
                start_pos: 0.0,
                end_alpha: 0.0,
                end_pos: 1.0,
                dist_pt: 2.0,
                dir_deg: 90.0,
                fade_dir_deg: 90.0,
                sx: 1.0,
                sy: -1.0,
                kx_deg: 0.0,
                ky_deg: 0.0,
                align: rocx_layout::EffectRectAlign::BottomLeft,
            }),
            soft_edge_pt: 2.0,
            blur_pt: 0.0,
            blur_grow: true,
            scene_3d: Some(TextScene3dEffect {
                camera_preset: rocx_layout::CameraPreset3d::IsometricTopUp,
                lat_deg: 10.0,
                lon_deg: 15.0,
                rev_deg: 0.0,
                light_rig: rocx_layout::LightRig3d::ThreePt,
                light_dir: rocx_layout::EffectRectAlign::TopLeft,
            }),
            props_3d: Some(TextProps3dEffect {
                extrusion_h_pt: 6.0,
                contour_w_pt: 1.0,
                z_pt: 0.0,
                material: rocx_layout::MaterialPreset3d::WarmMatte,
                bevel_top: None,
                bevel_bottom: None,
                extrusion_color: None,
                contour_color: None,
            }),
        }),
        composite_textbox_blocks: Vec::new().into(),
        composite_textbox_rect: None,
        composite_textbox_transform: None,
        ink_strokes: Vec::new().into(),
    };
    let mut list = PageDisplayList::new(0, 400.0, 400.0).unwrap();
    paint_shape_with_extras(
        ShapePaintArgs {
            rect,
            vpath: Some(&p0),
            fill_color: Some(RgbColor::new(0x44, 0x72, 0xC4)),
            shape_fill: None,
            stroke_color: None,
            stroke_width_pt: 4.0,
            stroke_dash: ShapeStrokeDash::Solid,
            extras: &extras,
            dark_canvas: false,
        },
        &mut list,
    );
    assert!(
        list.commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushLayer { .. }))
    );
    assert!(
        list.commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushClipPath(_)))
    );
    assert!(
        list.commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokePathBrush(_)))
    );
    assert!(
        list.commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::FillPathBrush(_)))
    );
    assert!(
        list.commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::FillPath { .. }))
    );
}
