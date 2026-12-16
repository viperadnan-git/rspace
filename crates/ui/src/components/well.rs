//! The band in a dialog that names exactly what an action affects. Compact rows
//! on its own margin, using its full width rather than the heading's grid.

use gpui::{FontWeight, HighlightStyle, StyledText};

use super::*;

/// Rows listed before "and N more".
const MAX_ROWS: usize = 5;
const BAND_PAD: f32 = 12.0;

#[derive(Clone)]
pub(crate) enum WellRow {
    /// A thing by name, with a quiet fact on the right.
    Item {
        icon: &'static str,
        name: SharedString,
        meta: SharedString,
    },
    /// A `remote:path` or local path.
    Place {
        icon: &'static str,
        path: SharedString,
        meta: SharedString,
    },
    /// Running work, with the share done (0..=1).
    Progress {
        name: SharedString,
        share: f32,
    },
    /// What a sync would do, from the last compare.
    Counts {
        copy: usize,
        replace: usize,
        delete: usize,
    },
    /// From the place above to the one below, or both ways.
    Arrow {
        both: bool,
    },
    Removed(&'static str),
    Kept(&'static str),
    Rule,
    More(usize),
}

impl WellRow {
    pub(crate) fn place(icon: &'static str, path: impl Into<SharedString>, meta: impl Into<SharedString>) -> Self {
        Self::Place { icon, path: path.into(), meta: meta.into() }
    }

    /// The first few rows, then how many are left out.
    pub(crate) fn capped(mut rows: Vec<Self>) -> Vec<Self> {
        let more = rows.len().saturating_sub(MAX_ROWS);
        rows.truncate(MAX_ROWS);
        if more > 0 {
            rows.push(Self::More(more));
        }
        rows
    }
}

pub(crate) fn well(rows: &[WellRow]) -> impl IntoElement {
    dialog_band().px(rem(BAND_PAD)).py(rem(5.0)).children(rows.iter().map(row))
}

fn row(row: &WellRow) -> gpui::AnyElement {
    let bare = || h_flex().h(rem(24.0)).gap(rem(8.0)).text_xs().text_color(rgb(FG));
    let line = |mark: Option<gpui::AnyElement>| {
        bare().child(h_flex().w(rem(16.0)).flex_shrink_0().justify_center().children(mark))
    };
    let icon = |path: &'static str, size: f32, color: u32| {
        Some(svg().path(path).size(rem(size)).text_color(rgb(color)).into_any_element())
    };
    let name = |text: &SharedString| div().flex_1().min_w(px(0.0)).truncate().child(text.clone());
    let meta =
        |text: SharedString| div().flex_shrink_0().font_features(tabular_nums()).text_color(rgb(FG_MUTED)).child(text);
    match row {
        WellRow::Item { icon: i, name: text, meta: m } => {
            line(icon(i, 14.0, FG_MUTED)).child(name(text)).child(meta(m.clone()))
        }
        WellRow::Place { icon: i, path, meta: m } => {
            // The remote steps back so the folder reads first; a bare `remote:` stays plain.
            let remote = path.find(':').map(|i| i + 1).filter(|end| *end < path.len());
            let quiet = HighlightStyle { color: Some(rgb(FG_MUTED).into()), ..Default::default() };
            line(icon(i, 14.0, FG_MUTED))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .font_family(MONO_FONT)
                        .text_size(rem(11.5))
                        .child(StyledText::new(path.clone()).with_highlights(remote.map(|end| (0..end, quiet)))),
                )
                .child(meta(m.clone()))
        }
        WellRow::Progress { name: text, share } => line(Some(progress_ring(Some(*share), 16.0).into_any_element()))
            .child(name(text))
            .child(meta(percent(*share).into())),
        WellRow::Counts { copy, replace, delete } => {
            let count = |glyph: &str, color: u32, n: usize, what: &'static str| {
                h_flex()
                    .gap(rem(4.0))
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(color))
                            .child(format!("{glyph}{n}")),
                    )
                    .child(what)
            };
            bare()
                .justify_between()
                .child(count("+", DIFF_ADD, *copy, "to copy"))
                .child(count("\u{2260}", DIFF_MOD, *replace, "to replace"))
                .child(count("\u{2212}", DIFF_DEL, *delete, "to delete"))
        }
        WellRow::Arrow { both } => {
            line(icon(if *both { "icons/move_vertical.svg" } else { "icons/arrow_down.svg" }, 12.0, BORDER_STRONG))
                .h(rem(14.0))
        }
        WellRow::Removed(text) => line(icon("icons/x.svg", 14.0, DANGER)).child(*text),
        WellRow::Kept(text) => line(icon("icons/check.svg", 14.0, SUCCESS))
            .child(div().flex_1().text_color(rgb(FG_MUTED)).child(*text))
            .child(meta("Kept".into())),
        WellRow::Rule => div().my(rem(5.0)).mx(rem(-BAND_PAD)).h(px(1.0)).bg(rgb(SEPARATOR)),
        WellRow::More(n) => line(None).text_color(rgb(FG_MUTED)).child(format!("and {n} more")),
    }
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capped_says_how_many_are_hidden() {
        let rows = |n: usize| WellRow::capped(vec![WellRow::Removed("a"); n]);
        assert_eq!(rows(5).len(), 5);
        assert!(matches!(rows(7).as_slice(), [.., WellRow::More(2)]));
    }
}
