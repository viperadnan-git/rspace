//! Rendering for the [`Explorer`] body: search bar, column header, and the
//! entry list. Navigation chrome (toolbar, breadcrumb) and the preview pane are
//! rendered by the workspace around this view.

use gpui::ExternalPaths;

use super::*;

impl Explorer {
    /// A folder row that takes entries and OS files, and springs open when a
    /// drag dwells on it.
    fn drop_target(&self, el: Stateful<Div>, dir: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let remote = self.remote.clone().unwrap_or_default();
        let path = dir.clone();
        el.on_folder_hover(
            remote.clone(),
            dir.clone(),
            cx.listener(move |this, over: &bool, _, cx| this.spring_row(path.clone(), *over, cx)),
        )
        .folder_drop(
            remote,
            dir,
            ACCENT_SOFT,
            cx.listener(|this, drop: &FolderDrop, _, cx| {
                this.spring.clear();
                cx.emit(ExplorerEvent::Drop(drop.clone()));
            }),
        )
    }

    fn col_head(
        &self,
        field: SortField,
        label: &'static str,
        width: Option<Pixels>,
        right: bool,
        resize: Option<Column>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = self.sort_field == field;
        let base = h_flex()
            .id(label)
            .gap_1()
            .cursor_pointer()
            .text_color(rgb(if active { FG_MUTED } else { FG_SUBTLE }))
            .hover(|s| s.text_color(rgb(FG_MUTED)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.choose_sort(field, cx)))
            .when(right, |x| x.justify_end())
            .child(label)
            .when(active, |x| x.child(div().text_color(rgb(FG_MUTED)).child(sort_arrow(self.sort_order))))
            .when_some(resize, |x, col| x.relative().child(self.column_resize_handle(col, cx)));
        match width {
            Some(w) => base.px_2().w(w).flex_shrink_0().overflow_hidden(),
            None => base.pr_2().flex_1().min_w(px(0.0)),
        }
    }

    /// A draggable divider on a column's left edge; double-click resets its width.
    fn column_resize_handle(&self, col: Column, cx: &mut Context<Self>) -> impl IntoElement {
        let id: &'static str = match col {
            Column::Date => "col-resize-date",
            Column::Size => "col-resize-size",
        };
        let owner = cx.entity_id();
        deferred(
            h_flex()
                .id(id)
                .absolute()
                .top(px(0.0))
                .left(px(-RESIZE_HANDLE_W / 2.0))
                .w(px(RESIZE_HANDLE_W))
                .h_full()
                .justify_center()
                .cursor_col_resize()
                .occlude()
                .on_drag(DragColumn { col, owner }, move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(move |_| DragColumn { col, owner })
                })
                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                    if e.click_count() >= 2 {
                        this.reset_column(col, cx);
                    }
                }))
                .child(div().w(px(1.0)).h(px(13.0)).bg(rgb(BORDER))),
        )
    }

    fn column_header(&self, size_w: Pixels, date_w: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let (show_size, show_date) = self.shown_columns();
        h_flex()
            .w_full()
            .flex_shrink_0()
            .h(rem(26.0))
            .px_3()
            .text_xs()
            .text_color(rgb(FG_SUBTLE))
            .border_b_1()
            .border_color(rgb(SEPARATOR))
            .child(self.col_head(SortField::Name, "Name", None, false, None, cx))
            .when(show_size, |el| {
                el.child(self.col_head(SortField::Size, "Size", Some(size_w), true, Some(Column::Size), cx))
            })
            .when(show_date, |el| {
                el.child(self.col_head(SortField::Modified, "Modified", Some(date_w), false, Some(Column::Date), cx))
            })
    }

    fn render_error(&self, message: String, cx: &mut Context<Self>) -> impl IntoElement {
        let ws = self.workspace.clone();
        let copy = message.clone();
        let copied = ws.upgrade().is_some_and(|w| w.read(cx).copied_from(CopySource::Error));
        v_flex().size_full().justify_center().items_center().p_8().child(
            v_flex()
                .max_w(rem(440.0))
                .items_center()
                .gap_3()
                .child(svg().path("icons/alert.svg").size(rem(28.0)).text_color(rgb(DANGER)))
                .child(div().text_color(rgb(FG)).child("Failed to load"))
                .child(
                    div()
                        .w_full()
                        .max_h(rem(180.0))
                        .overflow_hidden()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(rgb(INSET))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .text_xs()
                        .text_color(rgb(FG_MUTED))
                        .child(message),
                )
                .child(h_flex().w_full().justify_end().child(
                    copy_button("copy-error", copied, "Copy error").on_click(move |_, _, cx| {
                        let copy = copy.clone();
                        ws.update(cx, |ws, cx| ws.copy_with_feedback(CopySource::Error, copy, cx)).ok();
                    }),
                )),
        )
    }
}

impl Render for Explorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.autoscroll_tick(cx.has_active_drag()) {
            window.request_animation_frame();
        }
        self.rebuild_search_view();
        self.resolve_selection();

        let (size_w, date_w) = (self.col_size_width, self.col_date_width);
        let (show_size, show_date) = self.shown_columns();
        let prompt = self.workspace.upgrade().and_then(|ws| ws.read(cx).prompt());
        let count = self.entries().len();
        let making_new = prompt.as_ref().is_some_and(|p| p.read(cx).target.is_none());
        let focused = self.focus.is_focused(window);

        let search_error = self
            .recursive_intent()
            .then(|| match self.search_query.status() {
                Status::Error(m) => Some(m.clone()),
                _ => None,
            })
            .flatten();

        let body = if matches!(self.dir_query.status(), Status::Loading) {
            loading_view().into_any_element()
        } else if let Status::Error(message) = self.dir_query.status() {
            self.render_error(message.clone(), cx).into_any_element()
        } else if self.recursive_intent() && matches!(self.search_query.status(), Status::Loading) {
            loading_view().into_any_element()
        } else if let Some(message) = search_error {
            self.render_error(message, cx).into_any_element()
        } else if count == 0 && !making_new {
            let msg = if self.search.is_empty() { "This folder is empty" } else { "No matches" };
            centered(msg, FG_SUBTLE).into_any_element()
        } else {
            let prompt = prompt.clone();
            uniform_list(
                "entries",
                count,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    let matcher = Matcher::new(&this.search);
                    range
                        .filter_map(|ix| this.entries().get(ix).map(|e| (ix, e.clone())))
                        .map(|(ix, entry)| {
                            let renaming = prompt
                                .as_ref()
                                .is_some_and(|p| p.read(cx).target.as_deref() == Some(entry.path.as_str()));
                            if renaming {
                                return prompt.as_ref().unwrap().clone().into_any_element();
                            }
                            let selected = this.sel.contains(&entry.path);
                            // With several rows selected, outline the one the
                            // keyboard acts on.
                            let cursor = focused && this.sel.len() > 1 && this.entry_sel == Some(ix);
                            let is_dir = entry.is_dir;
                            let diff = this.entry_diff(&entry);
                            let size_label = if is_dir { "\u{2014}".to_string() } else { human_size(entry.size) };
                            let mut date_label = human_date(&entry.mod_time);
                            // A narrow column keeps the date and drops the time.
                            if f32::from(this.col_date_width) < 128.0 {
                                date_label.truncate(date_label.find("  ").unwrap_or(date_label.len()));
                            }
                            let name = entry.name.clone();
                            let label = if this.recursive_showing() { entry.path.clone() } else { name.clone() };
                            let ctx_entry = entry.clone();
                            // Snapshot the whole selection (or just this row) into
                            // the drag, so the drop works from any tab / target.
                            let items: Vec<DragItem> = if selected {
                                this.selected_entries()
                                    .into_iter()
                                    .map(|e| DragItem { path: e.path, name: e.name, is_dir: e.is_dir })
                                    .collect()
                            } else {
                                vec![DragItem { path: entry.path.clone(), name: name.clone(), is_dir }]
                            };
                            let drag = DraggedEntry { remote: this.remote.clone().unwrap_or_default(), items };
                            let drop_path = entry.path.clone();
                            list_item(ix, label.clone(), selected, focused)
                                .relative()
                                .h(rem(ROW_H))
                                .py(px(0.0))
                                .gap_0()
                                // Always bordered (transparent unless cursor) so
                                // the outline doesn't shift the row's content.
                                .px(rem(11.0))
                                .border_1()
                                .border_color(if cursor {
                                    rgb(BORDER_STRONG).into()
                                } else {
                                    gpui::transparent_black()
                                })
                                // Compare result: an edge bar plus a soft tint
                                // (selection highlight takes over the tint).
                                .when_some(diff.filter(|d| *d != DiffState::Match), |row, state| {
                                    row.when(!selected, |row| row.bg(rgba(diff_tint(state)))).child(
                                        div()
                                            .absolute()
                                            .left(px(-1.0))
                                            .top(px(-1.0))
                                            .bottom(px(-1.0))
                                            .w(px(3.0))
                                            .bg(rgb(diff_color(state))),
                                    )
                                })
                                .on_drag(drag, |d, offset, _, app| {
                                    let text: SharedString = match d.items.as_slice() {
                                        [one] => one.name.clone().into(),
                                        many => format!("{} items", many.len()).into(),
                                    };
                                    app.new(move |_| DragLabel::new(text, offset))
                                })
                                // Leaving the window: hand Finder the mounted copies.
                                // Unmounted remotes have no local file, so no payload.
                                .external_drag_payload(|d: &DraggedEntry, _, _| {
                                    let files = d
                                        .items
                                        .iter()
                                        .map(|i| Some((mounted_path(&d.remote, &i.path)?, i.is_dir)))
                                        .collect::<Option<Vec<_>>>()?;
                                    files
                                        .iter()
                                        .all(|(p, _)| p.exists())
                                        .then(|| gpui::ExternalDragPayload::Files(gpui::FileDragPaths::new(files)))
                                })
                                .when(is_dir, |r| this.drop_target(r, drop_path, cx))
                                .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                                    this.focus.focus(window, cx);
                                    if ev.click_count() >= 2 {
                                        this.select_only(ix);
                                        this.descend(ix, cx);
                                        return;
                                    }
                                    let m = ev.modifiers();
                                    if m.secondary(cx) {
                                        this.toggle_at(ix);
                                    } else if m.shift {
                                        this.select_range_to(ix);
                                    } else {
                                        this.select_only(ix);
                                    }
                                    cx.notify();
                                }))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
                                )
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.focus.focus(window, cx);
                                        if !this.sel.contains(&ctx_entry.path) {
                                            this.select_only(ix);
                                        }
                                        cx.emit(ExplorerEvent::Context(ctx_entry.clone(), ev.position));
                                    }),
                                )
                                .child(
                                    h_flex()
                                        .id(SharedString::from(format!("name-{ix}")))
                                        .gap_2()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .pr_2()
                                        .tip(label.clone())
                                        .child(file_icon(&name, is_dir))
                                        .child(if matcher.is_empty() {
                                            div().min_w(px(0.0)).truncate().child(label).into_any_element()
                                        } else {
                                            highlighted_label(&label, &matcher.positions(&label), FG, ACCENT_TEXT)
                                                .into_any_element()
                                        })
                                        .when_some(diff.and_then(diff_mark), |r, (mark, color)| {
                                            r.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_size(rem(11.0))
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(rgb(color))
                                                    .child(mark),
                                            )
                                        }),
                                )
                                .when(show_size, |row| {
                                    row.child(
                                        h_flex()
                                            .w(size_w)
                                            .flex_shrink_0()
                                            .px_2()
                                            .justify_end()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .font_features(tabular_nums())
                                            .text_color(rgb(if is_dir { FG_SUBTLE } else { FG_MUTED }))
                                            .child(size_label),
                                    )
                                })
                                .when(show_date, |row| {
                                    row.child(
                                        div()
                                            .w(date_w)
                                            .flex_shrink_0()
                                            .px_2()
                                            .truncate()
                                            .text_xs()
                                            .font_features(tabular_nums())
                                            .text_color(rgb(FG_MUTED))
                                            .child(date_label),
                                    )
                                })
                                .into_any_element()
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.entry_scroll)
            .flex_1()
            .into_any_element()
        };

        let show_table = !matches!(self.dir_query.status(), Status::Loading | Status::Error(_));
        let owner = cx.entity_id();
        v_flex()
            .key_context("Explorer")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::select_all))
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .overflow_hidden()
            .child(
                measure(cx.entity().downgrade(), |this: &mut Self, bounds, _| this.set_width(bounds.size.width))
                    .absolute()
                    .size_full(),
            )
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<DragColumn>, window, cx| {
                this.on_column_drag(e, window, cx);
            }))
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<DragMarquee>, window, cx| {
                if e.drag(cx).owner != cx.entity_id() {
                    return;
                }
                let m = window.modifiers();
                let additive = m.secondary(cx) || m.shift;
                this.drag_marquee(this.marquee_anchor, e.event.position, additive, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_marquee(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_marquee(cx)))
            .when(show_table, |el| el.child(self.column_header(size_w, date_w, cx)))
            .when(making_new, |el| el.child(prompt.as_ref().unwrap().clone()))
            .child(
                v_flex()
                    .id("entry-list")
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    // Press-drag in empty list space draws a rubber-band; rows stop
                    // propagation on mouse-down so their own drag wins instead.
                    .on_drag_move(cx.listener(|this, e: &DragMoveEvent<DraggedEntry>, _, cx| {
                        this.track_drag(e.bounds, e.event.position, cx)
                    }))
                    .on_drag_move(cx.listener(|this, e: &DragMoveEvent<ExternalPaths>, _, cx| {
                        this.track_drag(e.bounds, e.event.position, cx)
                    }))
                    .on_drag(DragMarquee { owner }, move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.new(move |_| DragMarquee { owner })
                    })
                    .child(body)
                    .when_some(self.marquee_rect(), |el, (left, top, w, h)| {
                        el.child(
                            div()
                                .absolute()
                                .left(left)
                                .top(top)
                                .w(w)
                                .h(h)
                                .bg(rgba(ACCENT_SOFT))
                                .border_1()
                                .border_color(rgb(ACCENT_TEXT)),
                        )
                    }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, ev: &MouseDownEvent, _, cx| {
                    cx.emit(ExplorerEvent::Background(ev.position));
                }),
            )
            // Click in empty space deselects (Finder-style); a press-drag from here
            // starts a rubber-band. Rows stop propagation, so neither fires on them.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.marquee_anchor = ev.position;
                    if !(ev.modifiers.secondary(cx) || ev.modifiers.shift) {
                        this.clear_selection(cx);
                    }
                }),
            )
            // Entries and Finder files dropped on empty list space land in the
            // open folder (folder-row drops are consumed first).
            .when_some(self.remote.clone(), |el, remote| {
                el.folder_drop(
                    remote,
                    self.path.clone(),
                    ACCENT_SOFT,
                    cx.listener(|_, drop: &FolderDrop, _, cx| cx.emit(ExplorerEvent::Drop(drop.clone()))),
                )
            })
            .into_any_element()
    }
}

/// Edge-bar colour for a row's compare state.
fn diff_color(state: DiffState) -> u32 {
    match state {
        DiffState::SrcOnly => DIFF_ADD,
        DiffState::DstOnly | DiffState::Error => DIFF_DEL,
        DiffState::Differ | DiffState::Match => DIFF_MOD,
    }
}

/// The glyph after the name: + only here, − only on the other side, ≠ differs.
fn diff_mark(state: DiffState) -> Option<(&'static str, u32)> {
    match state {
        DiffState::SrcOnly => Some(("+", DIFF_ADD)),
        DiffState::DstOnly | DiffState::Error => Some(("\u{2212}", DIFF_DEL)),
        DiffState::Differ => Some(("\u{2260}", DIFF_MOD)),
        DiffState::Match => None,
    }
}

/// Soft background tint marking a row's compare state.
fn diff_tint(state: DiffState) -> u32 {
    match state {
        DiffState::SrcOnly => DIFF_ADD_SOFT,
        DiffState::DstOnly | DiffState::Error => DIFF_DEL_SOFT,
        DiffState::Differ => DIFF_MOD_SOFT,
        DiffState::Match => 0x0000_0000,
    }
}
