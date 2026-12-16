//! Progress indicators.

use std::time::Duration;

use gpui::{PathBuilder, TimedTransformation, Transformation, canvas, div, point, prelude::*, px, relative, rgb, rgba};

use super::{glyph, rem};
use crate::theme::*;

/// A thin filled track; `share` is 0..=1.
pub fn progress_bar(share: f32, height: f32) -> impl IntoElement {
    div()
        .w_full()
        .h(rem(height))
        .rounded_full()
        .overflow_hidden()
        .bg(rgba(SELECT))
        .child(div().h_full().w(relative(share.clamp(0.0, 1.0))).rounded_full().bg(rgb(ACCENT_TEXT)))
}

/// A turning arc, for work without a known size. The window turns it in place;
/// `with_animation` would re-render every view on each frame.
pub fn loader(size: f32) -> impl IntoElement {
    let turn = TimedTransformation::rotation(Duration::from_millis(900), Transformation::default());
    glyph("icons/loader.svg", size, ACCENT_TEXT).with_timed_transformation(turn)
}

/// A ring that fills clockwise with `frac`; a short grey arc before rclone
/// reports a size.
pub fn progress_ring(frac: Option<f32>, size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let side = f32::from(bounds.size.width.min(bounds.size.height));
            let (r, stroke) = (side * 6.5 / 16.0, side * 2.0 / 16.0);
            let c = bounds.center();
            let at = |turn: f32| {
                let a = turn * std::f32::consts::TAU;
                point(c.x + px(r * a.sin()), c.y - px(r * a.cos()))
            };
            let radii = point(px(r), px(r));
            let mut arc = |from: f32, to: f32, color: u32| {
                let mut b = PathBuilder::stroke(px(stroke));
                b.move_to(at(from));
                // Two halves, so a full turn is still two well-defined arcs.
                let mid = from + (to - from) / 2.0;
                b.arc_to(radii, px(0.0), false, true, at(mid));
                b.arc_to(radii, px(0.0), false, true, at(to));
                if let Ok(path) = b.build() {
                    window.paint_path(path, rgb(color));
                }
            };
            arc(0.0, 0.999, SEPARATOR_ELEVATED);
            match frac {
                Some(f) if f > 0.0 => arc(0.0, f.min(0.999), ACCENT_TEXT),
                Some(_) => {}
                None => arc(0.0, 0.25, FG_SUBTLE),
            }
        },
    )
    .size(rem(size))
    .flex_shrink_0()
}
