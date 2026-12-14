//! The settings form: one row per option rclone shows for the backend, each
//! drawn by [`schema::control`] (see [`super`]).

use gpui::{HighlightStyle, InteractiveText, StyledText};

use super::schema::{self, Control};
use super::view::heading;
use super::*;

/// Width of a row's control column (fields, switches sit at its right edge).
const CONTROL_W: f32 = 280.0;
/// Help text leading; collapsed help shows three lines of it.
const HELP_LINE_H: f32 = 17.0;
/// Most matches a list shows before it scrolls.
const COMBO_LIST_H: f32 = 220.0;

impl RemoteConfigModal {
    pub(super) fn config_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let adding = self.mode == ConfigMode::Add;
        let basic = self.shown_options(false, cx);
        let advanced = self.shown_options(true, cx);
        let rows = |opts: &[RemoteOption], cx: &mut Context<Self>| -> Vec<AnyElement> {
            opts.iter().enumerate().map(|(i, o)| self.option_row(o, i + 1 == opts.len(), cx)).collect()
        };
        let basic_rows = rows(&basic, cx);
        let advanced_rows = if self.show_advanced { rows(&advanced, cx) } else { Vec::new() };
        self.scroll_body()
            .when(adding, |el| el.child(heading("Remote").pb(rem(2.0))).child(self.name_row(cx)))
            .child(heading("Options").pt(rem(if adding { 18.0 } else { 0.0 })).pb(rem(2.0)))
            .map(|el| {
                if basic_rows.is_empty() {
                    el.child(div().py(rem(12.0)).text_xs().text_color(rgb(FG_MUTED)).child("Nothing else to set up."))
                } else {
                    el.children(basic_rows)
                }
            })
            .when(!advanced.is_empty(), |el| {
                el.child(
                    focus_ring(h_flex().id("cfg-adv"))
                        .track_focus(&self.advanced_focus)
                        .tab_index(0)
                        .flex_none()
                        .self_start()
                        .h(rem(28.0))
                        .mt(rem(10.0))
                        .ml(rem(-8.0))
                        .px(rem(8.0))
                        .gap(rem(6.0))
                        .rounded_md()
                        .text_xs()
                        .text_color(rgb(FG_MUTED))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(OVERLAY)).text_color(rgb(FG)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_advanced(cx)))
                        .child(
                            svg()
                                .path(if self.show_advanced {
                                    "icons/chevron_down.svg"
                                } else {
                                    "icons/chevron_right.svg"
                                })
                                .size(rem(12.0))
                                .text_color(rgb(FG_MUTED)),
                        )
                        .child(format!("{} advanced options", advanced.len())),
                )
                .children(advanced_rows)
            })
    }

    /// A question rclone asked mid-flow, drawn like any other option.
    pub(super) fn config_question(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let q = self.question.clone().expect("question phase has a question");
        self.scroll_body().child(self.option_row(&q, true, cx))
    }

    fn scroll_body(&self) -> Stateful<Div> {
        v_flex()
            .id("cfg-body")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.body_scroll)
            .px(rem(28.0))
            .py(rem(16.0))
    }

    fn name_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.name.read(cx).text().trim().to_string();
        let path = format!("Paths look like {}:Photos/2026", if name.is_empty() { "name" } else { &name });
        h_flex()
            .items_start()
            .gap(rem(24.0))
            .py(rem(12.0))
            .border_b_1()
            .border_color(rgb(SEPARATOR))
            .child(row_text(
                "Name".into(),
                true,
                Some(div().text_xs().text_color(rgb(FG_MUTED)).child(path).into_any_element()),
                None,
                self.name.read(cx).error(),
            ))
            .child(div().w(rem(CONTROL_W)).flex_shrink_0().child(self.name.clone()))
    }

    fn option_row(&self, opt: &RemoteOption, last: bool, cx: &mut Context<Self>) -> AnyElement {
        let provider = self.provider(cx);
        let control = schema::control(opt, provider.as_deref());
        let error = self.input(&opt.name).and_then(|i| i.read(cx).error());
        let text = row_text(
            schema::label(&opt.name).into(),
            opt.required,
            self.help(opt, cx),
            self.more_toggle(opt, cx),
            error,
        );
        let row = v_flex().py(rem(12.0)).when(!last, |el| el.border_b_1().border_color(rgb(SEPARATOR)));
        match control {
            Control::Choices => row.gap(rem(10.0)).child(text).child(self.choices(opt, provider.as_deref(), cx)),
            Control::Combo => {
                let open = self.combo.as_deref() == Some(&opt.name);
                row.child(h_flex().items_start().gap(rem(24.0)).child(text).child(self.combo_field(
                    opt,
                    provider.as_deref(),
                    cx,
                )))
                .when(open, |el| el.child(self.combo_list(opt, provider.as_deref(), cx)))
            }
            _ => row.child(h_flex().items_start().gap(rem(24.0)).child(text).child(
                div().flex_shrink_0().pt(px(1.0)).child(self.simple_control(opt, control, provider.as_deref(), cx)),
            )),
        }
        .into_any_element()
    }

    /// rclone's help, three lines unless opened, with its links clickable.
    fn help(&self, opt: &RemoteOption, _cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = schema::help_text(&opt.help);
        if text.is_empty() {
            return None;
        }
        let links = schema::link_ranges(&text);
        let urls: Vec<String> = links.iter().map(|r| text[r.clone()].to_string()).collect();
        let link_style = HighlightStyle { color: Some(rgb(ACCENT_TEXT).into()), ..Default::default() };
        let styled = StyledText::new(text).with_highlights(links.iter().map(|r| (r.clone(), link_style)));
        Some(
            div()
                .text_xs()
                .line_height(rem(HELP_LINE_H))
                .text_color(rgb(FG_MUTED))
                // By height: gpui's line_clamp counts each of rclone's hard lines apart.
                .when(!self.expanded_help.contains(&opt.name), |el| el.max_h(rem(HELP_LINE_H * 3.0)).overflow_hidden())
                .child(
                    InteractiveText::new(SharedString::from(format!("help-{}", opt.name)), styled)
                        .on_click(links, move |i, _, cx| cx.open_url(&urls[i])),
                )
                .into_any_element(),
        )
    }

    fn more_toggle(&self, opt: &RemoteOption, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !schema::long_help(&opt.help) {
            return None;
        }
        let name = opt.name.clone();
        let open = self.expanded_help.contains(&opt.name);
        Some(
            div()
                .id(SharedString::from(format!("more-{}", opt.name)))
                .self_start()
                .text_xs()
                .text_color(rgb(FG_MUTED))
                .underline()
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(FG)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_help(&name, cx)))
                .child(if open { "Less" } else { "More" })
                .into_any_element(),
        )
    }

    fn simple_control(
        &self,
        opt: &RemoteOption,
        control: Control,
        provider: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(input) = self.input(&opt.name).cloned() else {
            return div().into_any_element();
        };
        if control == Control::Switch {
            let on = self.value(opt, cx) == "true";
            let name = opt.name.clone();
            return switch(
                SharedString::from(format!("bool-{}", opt.name)),
                on,
                self.control_focus.get(&opt.name),
                move |this, cx| this.set_value(&name, (!on).to_string(), cx),
                cx,
            )
            .into_any_element();
        }
        let field = div().w(rem(CONTROL_W)).child(input.clone());
        let Some(suggested) = (control == Control::Suggest)
            .then(|| schema::examples(opt, provider))
            .and_then(|e| e.first().cloned().cloned())
        else {
            return field.into_any_element();
        };
        let name = opt.name.clone();
        let value = suggested.value.clone();
        v_flex()
            .items_end()
            .gap(rem(6.0))
            .child(field)
            .child(
                h_flex().gap(rem(6.0)).text_size(rem(11.0)).text_color(rgb(FG_SUBTLE)).child("Suggested").child(
                    chip(SharedString::from(format!("suggest-{}", opt.name)), suggested.value.clone(), false)
                        .font_family(MONO_FONT)
                        .when(!suggested.help.is_empty(), |el| el.tip(suggested.help.clone()))
                        .on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| this.set_value(&name, value.clone(), cx)),
                        ),
                ),
            )
            .into_any_element()
    }

    /// Described choice cards, plus "Other value" unless rclone allows only these.
    fn choices(&self, opt: &RemoteOption, provider: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement {
        let examples = schema::examples(opt, provider);
        let typed = self.input(&opt.name).map(|i| i.read(cx).text().to_string()).unwrap_or_default();
        let other = self.other.contains(&opt.name) || (!typed.is_empty() && !examples.iter().any(|e| e.value == typed));
        let current = self.value(opt, cx);
        let group = v_flex().id(SharedString::from(format!("choices-{}", opt.name))).gap(rem(4.0)).rounded(rem(8.0));
        let group = match self.control_focus.get(&opt.name) {
            Some(focus) => focus_ring(group).track_focus(focus).tab_index(0),
            None => group,
        };
        let cards = examples.iter().enumerate().map(|(i, ex)| {
            let on = !other && ex.value == current;
            let (name, value) = (opt.name.clone(), ex.value.clone());
            let mut lines = ex.help.lines().map(str::trim).filter(|l| !l.is_empty());
            let title = lines.next().unwrap_or(&ex.value).to_string();
            let rest = lines.collect::<Vec<_>>().join(" ");
            h_flex()
                .id(SharedString::from(format!("choice-{}-{i}", opt.name)))
                .items_start()
                .gap(rem(10.0))
                .px(rem(12.0))
                .py(rem(9.0))
                .rounded(rem(8.0))
                .cursor_pointer()
                .map(|el| if on { el.bg(rgba(SELECT)) } else { el.bg(rgba(OVERLAY)).hover(|s| s.bg(rgba(SELECT))) })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.choose(&name, value.clone(), cx)))
                .child(div().mt(px(2.0)).child(radio(on)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(rem(2.0))
                        .child(
                            div()
                                .text_size(rem(13.0))
                                .text_color(rgb(FG))
                                .when(on, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                                .child(title),
                        )
                        .when(!rest.is_empty(), |el| {
                            el.child(div().text_xs().text_color(rgb(if on { FG_MUTED } else { FG_SUBTLE })).child(rest))
                        }),
                )
                .child(
                    div()
                        .mt(px(2.0))
                        .font_family(MONO_FONT)
                        .text_size(rem(11.0))
                        .text_color(rgb(FG_SUBTLE))
                        .child(ex.value.clone()),
                )
                .into_any_element()
        });
        let free = !opt.exclusive && opt.kind != "bool";
        let other_card = free.then(|| {
            let name = opt.name.clone();
            let label = schema::label(&opt.name).to_lowercase();
            h_flex()
                .id(SharedString::from(format!("choice-{}-other", opt.name)))
                .gap(rem(10.0))
                .pl(rem(12.0))
                .pr(rem(6.0))
                .py(rem(6.0))
                .rounded(rem(8.0))
                .map(|el| {
                    if other {
                        el.bg(rgba(SELECT))
                    } else {
                        el.bg(rgba(OVERLAY)).cursor_pointer().hover(|s| s.bg(rgba(SELECT)))
                    }
                })
                .when(!other, |el| {
                    el.on_click(
                        cx.listener(move |this, _: &ClickEvent, window, cx| this.choose_other(&name, window, cx)),
                    )
                })
                .child(radio(other))
                .child(div().flex_shrink_0().text_size(rem(13.0)).text_color(rgb(FG_MUTED)).child("Other value"))
                .child(div().flex_1().min_w(px(0.0)).map(|el| {
                    match self.input(&opt.name).filter(|_| other) {
                        Some(input) => el.child(input.clone()),
                        None => el.child(
                            h_flex()
                                .h(rem(24.0))
                                .px(rem(8.0))
                                .rounded_md()
                                .bg(rgba(OVERLAY))
                                .text_xs()
                                .text_color(rgb(FG_SUBTLE))
                                .child(format!("Type a {label}")),
                        ),
                    }
                }))
                .into_any_element()
        });
        group.children(cards).children(other_card)
    }

    /// The closed list: the chosen value and how many there are to search.
    fn combo_field(&self, opt: &RemoteOption, provider: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement {
        let examples = schema::examples(opt, provider);
        let value = self.value(opt, cx);
        let shown =
            examples.iter().find(|e| e.value == value).map(|e| first_line(&e.help)).unwrap_or_else(|| value.clone());
        let open = self.combo.as_deref() == Some(&opt.name);
        let name = opt.name.clone();
        let field = h_flex()
            .id(SharedString::from(format!("combo-{}", opt.name)))
            .w(rem(CONTROL_W))
            .h(rem(28.0))
            .px(rem(8.0))
            .gap(rem(8.0))
            .rounded_md()
            .bg(rgba(OVERLAY))
            .border_1()
            .border_color(if open { rgb(ACCENT_TEXT).into() } else { gpui::transparent_black() })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.toggle_combo(&name, window, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(rem(13.0))
                    .text_color(rgb(if shown.is_empty() { FG_SUBTLE } else { FG }))
                    .child(if shown.is_empty() { "Choose".to_string() } else { shown }),
            )
            .when(!value.is_empty(), |el| {
                el.child(div().font_family(MONO_FONT).text_size(rem(11.0)).text_color(rgb(FG_SUBTLE)).child(value))
            })
            .child(
                svg()
                    .path(if open { "icons/chevron_up.svg" } else { "icons/chevron_down.svg" })
                    .size(rem(13.0))
                    .flex_shrink_0()
                    .text_color(rgb(FG_SUBTLE)),
            );
        let field = match self.control_focus.get(&opt.name) {
            Some(focus) => focus_ring(field).track_focus(focus).tab_index(0),
            None => field,
        };
        v_flex().flex_shrink_0().items_end().gap(rem(4.0)).child(field).child(
            div()
                .text_size(rem(11.0))
                .text_color(rgb(FG_SUBTLE))
                .child(format!("{} choices \u{b7} type to search", examples.len())),
        )
    }

    /// The open list under its row: search, then the matching values.
    fn combo_list(&self, opt: &RemoteOption, provider: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement {
        let matches = self.combo_matches(opt, provider, cx);
        let sel = self.combo_sel.min(matches.len().saturating_sub(1));
        let current = self.value(opt, cx);
        v_flex()
            .mt(rem(10.0))
            .p(rem(4.0))
            .gap(rem(4.0))
            .rounded(rem(8.0))
            .bg(rgb(INSET))
            .border_1()
            .border_color(rgb(BORDER))
            .child(self.combo_query.clone())
            .child(
                v_flex()
                    .id("combo-list")
                    .max_h(rem(COMBO_LIST_H))
                    .overflow_y_scroll()
                    .track_scroll(&self.combo_scroll)
                    .map(|el| {
                        if matches.is_empty() {
                            return el.child(
                                div().px(rem(8.0)).py(rem(6.0)).text_xs().text_color(rgb(FG_SUBTLE)).child("No match"),
                            );
                        }
                        el.children(matches.into_iter().enumerate().map(|(i, m)| {
                            let (name, value) = (opt.name.clone(), m.value.clone());
                            h_flex()
                                .id(("combo-item", i))
                                .flex_shrink_0()
                                .h(rem(28.0))
                                .px(rem(8.0))
                                .gap(rem(10.0))
                                .rounded_md()
                                .cursor_pointer()
                                .map(
                                    |el| if i == sel { el.bg(rgba(SELECT)) } else { el.hover(|s| s.bg(rgba(OVERLAY))) },
                                )
                                .on_click(
                                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.choose(&name, value.clone(), cx)
                                    }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .text_size(rem(13.0))
                                        .text_color(rgb(FG))
                                        .when(m.value == current, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                                        .child(m.label),
                                )
                                .child(
                                    div()
                                        .font_family(MONO_FONT)
                                        .text_size(rem(11.0))
                                        .text_color(rgb(FG_SUBTLE))
                                        .child(m.value),
                                )
                        }))
                    }),
            )
    }

    /// An open list's values matching its search; a free-form option also
    /// offers the search itself as the value.
    pub(super) fn combo_matches(&self, opt: &RemoteOption, provider: Option<&str>, cx: &App) -> Vec<ComboMatch> {
        let query = self.combo_query.read(cx).text().trim().to_string();
        let q = query.to_lowercase();
        let mut out: Vec<ComboMatch> = schema::examples(opt, provider)
            .into_iter()
            .filter(|e| q.is_empty() || e.value.to_lowercase().contains(&q) || e.help.to_lowercase().contains(&q))
            .map(|e| ComboMatch { label: first_line(&e.help), value: e.value.clone() })
            .collect();
        if !query.is_empty() && !opt.exclusive && !out.iter().any(|m| m.value == query) {
            out.push(ComboMatch { label: format!("Use \u{201c}{query}\u{201d}"), value: query });
        }
        out
    }
}

pub(super) struct ComboMatch {
    label: String,
    pub(super) value: String,
}

fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_string()
}

/// A row's left column: label and "Required", help, "More", and an error.
fn row_text(
    label: SharedString,
    required: bool,
    help: Option<AnyElement>,
    more: Option<AnyElement>,
    error: Option<SharedString>,
) -> impl IntoElement {
    v_flex()
        .flex_1()
        .min_w(px(0.0))
        .gap(rem(3.0))
        .child(
            h_flex()
                .gap(rem(6.0))
                .items_baseline()
                .text_size(rem(13.0))
                .text_color(rgb(FG))
                .child(label)
                .when(required, |el| el.child(div().text_xs().text_color(rgb(FG_SUBTLE)).child("Required"))),
        )
        .children(help)
        .children(more)
        .when_some(error, |el, e| {
            el.child(
                h_flex()
                    .gap(rem(6.0))
                    .text_xs()
                    .text_color(rgb(DANGER))
                    .child(svg().path("icons/alert.svg").size(rem(12.0)).flex_shrink_0().text_color(rgb(DANGER)))
                    .child(e),
            )
        })
}
