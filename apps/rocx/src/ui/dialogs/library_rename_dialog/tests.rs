use gpui_kit::{Hsla, Overflow, Styled as _, div, px, relative};

use super::super::DIALOG_SCROLLBAR_GUTTER_PX;

#[test]
fn preview_list_viewport_fills_outer_container_without_height_cap() {
    let mut viewport = super::preview_list_scroll_viewport();
    let style = viewport.style();

    assert_eq!(style.size.width, Some(relative(1.0).into()));
    assert_eq!(style.size.height, Some(relative(1.0).into()));
    assert!(
        style.max_size.height.is_none(),
        "preview viewport must not impose a max_h smaller than the outer flex frame"
    );
    assert!(style.min_size.height.is_none());
    assert_eq!(
        style.padding.right,
        Some(px(DIALOG_SCROLLBAR_GUTTER_PX).into()),
        "preview viewport must reserve the right scrollbar gutter after p_2()"
    );
    assert!(
        style.border_widths.top.is_none()
            && style.border_widths.right.is_none()
            && style.border_widths.bottom.is_none()
            && style.border_widths.left.is_none(),
        "scrolling preview viewport must not carry borders"
    );
}

#[test]
fn preview_list_outer_frame_owns_border_and_flexes_to_remaining_height() {
    let mut outer = super::wrap_preview_list_outer_frame(div(), Hsla::default());
    let style = outer.style();

    assert!(
        style.border_widths.top.is_some()
            && style.border_widths.right.is_some()
            && style.border_widths.bottom.is_some()
            && style.border_widths.left.is_some(),
        "outer non-scrolling wrapper must own the border"
    );
    assert_eq!(style.flex_grow, Some(1.0));
    assert_eq!(style.min_size.height, Some(px(0.0).into()));
    assert_eq!(style.overflow.y, Some(Overflow::Hidden));
}
