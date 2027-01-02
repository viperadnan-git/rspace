//! The strip above the listing: back/forward, the locator (a breadcrumb that
//! morphs into search), and the actions (refresh, search toggle, `+` menu).
//!
//! A thin view over its `(Explorer, Workspace)`: navigation and file ops live on
//! the workspace, search data per-tab on the explorer. It owns only the bar's own
//! interactions. One per pane, bound to that pane's explorer for life.

use gpui::{Entity, WeakEntity, svg};

use crate::explorer::{CloseSearch, SearchSubmit};
use crate::text_input::TextInput;

use super::*;

actions!(action_bar, [PathSubmit, PathCancel]);

pub(crate) struct ActionBar {
    workspace: WeakEntity<Workspace>,
    explorer: Entity<Explorer>,
    _obs: gpui::Subscription,
    /// Spring-loaded crumbs: a drag dwelling on a path navigates there.
    spring: SpringLoad<String>,
    /// One-shot: focus the search input on the first render after search opens.
    /// The input lives on the explorer, so it can only be focused once it's in the
    /// tree — i.e. from this view's render (cf. PromptModal).
    focus_search: bool,
    /// Horizontal scroll of the breadcrumb (Zed-style): a long path scrolls rather
    /// than collapsing to an ellipsis; persisted across frames.
    crumb_scroll: ScrollHandle,
    /// The location the breadcrumb last rendered, so a navigation scrolls the new
    /// path's current folder into view once (manual scrolling untouched otherwise).
    crumb_at: Option<String>,
    /// The typed-path field replacing the breadcrumb while editing (⌘L or a
    /// click on the breadcrumb's empty space); `None` otherwise.
    path_edit: Option<PathEdit>,
}

struct PathEdit {
    input: Entity<TextInput>,
    /// Focus taken on first render (as `focus_search`).
    focused: bool,
    /// Clicking away cancels the edit.
    _blur: gpui::Subscription,
}

impl ActionBar {
    pub(crate) fn new(workspace: WeakEntity<Workspace>, explorer: Entity<Explorer>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&explorer, |_, _, cx| cx.notify());
        Self {
            workspace,
            explorer,
            _obs: obs,
            spring: SpringLoad::new(),
            focus_search: false,
            crumb_scroll: ScrollHandle::new(),
            crumb_at: None,
            path_edit: None,
        }
    }

    /// Toggle the search field; opening arms the one-shot focus so the input takes
    /// the keyboard on the next render. Driven by the search button and ⌘F.
    pub(crate) fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opened = self.explorer.update(cx, |e, cx| e.toggle_search(window, cx));
        self.focus_search = opened;
        cx.notify();
    }

    /// Swap the breadcrumb for a field holding the open path. A typed path
    /// starting with `/`, or a drive on Windows, is absolute (anywhere on a local
    /// remote); otherwise it's relative to the remote's root, like the breadcrumb.
    pub(crate) fn edit_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, path)) = self.explorer.read(cx).location() else { return };
        let input = cx.new(|cx| {
            let mut input = TextInput::new(
                cx,
                if cfg!(windows) { "Folder path (C:/ for absolute)" } else { "Folder path (/ for absolute)" },
            )
            .bare();
            input.set_text(path, cx);
            input
        });
        let _blur = cx.on_blur(&input.focus_handle(cx), window, |this, _, cx| this.close_path_edit(cx));
        self.path_edit = Some(PathEdit { input, focused: false, _blur });
        cx.notify();
    }

    /// The path field's focus while editing, for the workspace's focus guard.
    pub(crate) fn path_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        self.path_edit.as_ref().map(|e| e.input.focus_handle(cx))
    }

    fn close_path_edit(&mut self, cx: &mut Context<Self>) {
        self.path_edit = None;
        cx.notify();
    }

    fn path_submit(&mut self, _: &PathSubmit, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.path_edit.as_ref().map(|e| e.input.clone()) else { return };
        let path = typed_path(input.read(cx).text());
        self.close_path_edit(cx);
        let Some((remote, _)) = self.explorer.read(cx).location() else { return };
        self.workspace
            .update(cx, |ws, cx| {
                ws.navigate(remote, path, None, cx);
                ws.enter_explorer(window, cx);
            })
            .ok();
    }

    fn path_cancel(&mut self, _: &PathCancel, window: &mut Window, cx: &mut Context<Self>) {
        self.close_path_edit(cx);
        self.workspace.update(cx, |ws, cx| ws.enter_explorer(window, cx)).ok();
    }

    fn path_field(&self, input: Entity<TextInput>, cx: &mut Context<Self>) -> impl IntoElement {
        locator_field("PathInput", "icons/folder_open.svg", input)
            .on_action(cx.listener(Self::path_submit))
            .on_action(cx.listener(Self::path_cancel))
    }

    /// Drag dwelling on a crumb: after a dwell, navigate there so the user can drop
    /// into a different folder along the path (spring-loaded breadcrumb).
    fn spring_hover(&mut self, remote: String, path: String, cx: &mut Context<Self>) {
        // Already here: nothing to spring to.
        if self.explorer.read(cx).location().map(|(_, p)| p).as_deref() == Some(path.as_str()) {
            self.spring.clear();
            return;
        }
        let Some(generation) = self.spring.arm(path.clone()) else { return };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(SPRING_LOAD_MS)).await;
            this.update(cx, |this, cx| {
                if this.spring.live(generation, &path) && cx.has_active_drag() {
                    let explorer = this.explorer.clone();
                    this.workspace
                        .update(cx, |ws, cx| {
                            // The crumb may sit in the unfocused pane of a split.
                            ws.focus_group_of(&explorer, cx);
                            ws.navigate(remote.clone(), path.clone(), None, cx)
                        })
                        .ok();
                }
            })
            .ok();
        })
        .detach();
    }

    fn spring_clear(&mut self) {
        self.spring.clear();
    }

    /// The search field shown while searching: leading glyph, the shared input,
    /// and (once non-empty) a recursive-search toggle. The `ExplorerSearch` key
    /// context routes Enter/Escape to the explorer.
    fn search_field(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let input = self.explorer.read(cx).search_input();
        let empty = self.explorer.read(cx).search_is_empty();
        let active = self.explorer.read(cx).recursive_intent();
        locator_field("ExplorerSearch", "icons/search.svg", input)
            .on_action(cx.listener(|this, a: &SearchSubmit, window, cx| {
                this.explorer.update(cx, |e, cx| e.search_submit(a, window, cx));
            }))
            .on_action(cx.listener(|this, a: &CloseSearch, window, cx| {
                this.explorer.update(cx, |e, cx| e.close_search(a, window, cx));
            }))
            .when(!empty, |el| {
                el.child(
                    Button::new(
                        "search-subfolders",
                        "Subfolders",
                        if active { ButtonStyle::Primary } else { ButtonStyle::Secondary },
                    )
                    .icon("icons/corner_down_left.svg")
                    .size(ControlSize::Small)
                    .tooltip("Search all subfolders (Enter)")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.explorer.update(cx, |e, cx| e.toggle_subfolder_search(cx))
                    })),
                )
            })
    }

    /// The breadcrumb: clickable, drop-targetable crumbs for the open location.
    /// Finder-style — every crumb stays visible and the row fits the bar width;
    /// when space runs short, crumb *names* truncate (`Long Folder…`) rather than
    /// the path collapsing to a single `…`. Non-current crumbs give up width first,
    /// so the current folder and the separators stay legible longest.
    /// `collapse`: a narrow pane keeps the remote and the current folder, with
    /// the folders between them folded into one "…" crumb.
    fn breadcrumb(&mut self, collapse: bool, cx: &mut Context<Self>) -> AnyElement {
        let row = h_flex()
            .id("breadcrumb")
            .w_full()
            .h_full()
            .items_center()
            .gap(px(2.0))
            .text_xs()
            // Zed-style: a long path scrolls horizontally instead of collapsing.
            .overflow_x_scroll()
            .track_scroll(&self.crumb_scroll);

        let loc = self.explorer.read(cx).location();
        let key = loc.as_ref().map(|(r, p)| format!("{r}\u{0}{p}"));
        let navigated = key != self.crumb_at;
        if navigated {
            self.crumb_at = key;
        }

        let Some((remote, path)) = loc else {
            return row.into_any_element();
        };

        let mut segs: Vec<(String, String)> = vec![(remote.clone(), String::new())];
        let root = root_of(&path);
        let mut acc = root.to_string();
        if !root.is_empty() {
            segs.push((root.to_string(), acc.clone()));
        }
        for part in path[root.len()..].split('/').filter(|part| !part.is_empty()) {
            acc = join_path(&acc, part);
            segs.push((part.to_string(), acc.clone()));
        }
        // The folded crumb's tooltip: the folder names it stands for.
        let mut folded: Option<String> = None;
        if collapse && segs.len() > 3 {
            let last = segs.pop().unwrap_or_default();
            let mut hidden: Vec<(String, String)> = segs.drain(1..).collect();
            folded = Some(hidden.iter().map(|(label, _)| label.as_str()).collect::<Vec<_>>().join(" / "));
            // "…" opens the current folder's parent.
            let parent = hidden.pop().map(|(_, path)| path).unwrap_or_default();
            segs.push(("\u{2026}".into(), parent));
            segs.push(last);
        }

        let kind = self.workspace.upgrade().map(|ws| ws.read(cx).remote_kind(&remote).to_string()).unwrap_or_default();
        let n = segs.len();
        // A chevron separator precedes every crumb past the first, so crumb `p` is child
        // `2p`; the last crumb (current folder) is `2(n-1)`.
        // Pinned to the current folder unless the user scrolled back, so a pane
        // that narrows (preview opened, split) keeps it in view.
        let pinned = -self.crumb_scroll.offset().x >= self.crumb_scroll.max_offset().x - px(1.0);
        if navigated || pinned {
            self.crumb_scroll.scroll_to_item(2 * (n - 1));
        }

        let mut row = row;
        for (pos, (label, crumb_path)) in segs.into_iter().enumerate() {
            if pos > 0 {
                row = row.child(
                    svg().path("icons/chevron_right.svg").size(rem(12.0)).flex_shrink_0().text_color(rgb(FG_SUBTLE)),
                );
            }
            let is_last = pos == n - 1;
            // The (remote, path) target is shared by all three handlers via a cheap
            // Rc clone, rather than cloning the string pair once per handler.
            let target = std::rc::Rc::new((remote.clone(), crumb_path));
            let crumb = h_flex()
                .id(SharedString::from(format!("crumb-{pos}")))
                .h(rem(22.0))
                .gap(rem(6.0))
                // Never shrinks (the row scrolls for depth), but a single very long
                // name caps with an ellipsis — careful truncation that can't collapse
                // the whole path.
                .flex_shrink_0()
                .max_w(rem(180.0))
                .truncate()
                .px_1()
                .rounded_md()
                .cursor_pointer()
                .text_color(if is_last { rgb(FG) } else { rgb(FG_MUTED) })
                .when(is_last, |c| c.font_weight(gpui::FontWeight::SEMIBOLD))
                .when(pos == 0, |c| {
                    c.child(svg().path(remote_icon(&kind)).size(rem(13.0)).flex_shrink_0().text_color(rgb(FG_MUTED)))
                })
                .hover(|s| s.bg(rgba(OVERLAY)))
                // Full crumb name (not the path), for when it's truncated.
                .tip(match (&folded, pos) {
                    (Some(hidden), 1) => hidden.clone(),
                    _ => label.clone(),
                })
                .on_click(cx.listener({
                    let target = target.clone();
                    move |this, _: &ClickEvent, _, cx| {
                        let (remote, path) = (target.0.clone(), target.1.clone());
                        this.workspace.update(cx, |ws, cx| ws.navigate(remote, path, None, cx)).ok();
                    }
                }))
                .on_folder_hover(
                    target.0.clone(),
                    target.1.clone(),
                    cx.listener({
                        let target = target.clone();
                        move |this, over: &bool, _, cx| {
                            if *over {
                                this.spring_hover(target.0.clone(), target.1.clone(), cx);
                            } else if this.spring.is_pending(&target.1) {
                                this.spring_clear();
                            }
                        }
                    }),
                )
                .folder_drop(
                    target.0.clone(),
                    target.1.clone(),
                    ACCENT_SOFT,
                    cx.listener(|this, drop: &FolderDrop, _, cx| {
                        this.spring_clear();
                        this.workspace.update(cx, |ws, cx| ws.drop_on(drop, cx)).ok();
                    }),
                )
                .child(div().min_w(px(0.0)).truncate().child(label));
            row = row.child(crumb);
        }
        // The empty space after the crumbs opens the path field (Finder/Explorer
        // address-bar style).
        let row = row.child(
            div()
                .id("crumb-edit")
                .flex_1()
                .min_w(rem(24.0))
                .h_full()
                .cursor_text()
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.edit_path(window, cx))),
        );
        // Scrolled past the leading crumbs: fade the cut edge so it reads as "more".
        let scrolled = self.crumb_scroll.offset().x < px(0.0);
        div()
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .child(row)
            .when(scrolled, |el| {
                el.child(div().absolute().left_0().top_0().h_full().w(rem(28.0)).bg(gpui::linear_gradient(
                    90.0,
                    gpui::linear_color_stop(rgb(CANVAS), 0.0),
                    gpui::linear_color_stop(rgba(CANVAS << 8), 1.0),
                )))
            })
            .into_any_element()
    }
}

impl Render for ActionBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fetching = self.explorer.read(cx).is_fetching();
        let search_open = self.explorer.read(cx).search_open();
        if search_open && self.focus_search {
            self.focus_search = false;
            self.explorer.read(cx).search_input().focus_handle(cx).focus(window, cx);
        }
        let (can_back, can_forward, narrow, compact) = self
            .workspace
            .upgrade()
            .map(|ws| {
                let w = ws.read(cx);
                (
                    w.can_back(cx),
                    w.can_forward(cx),
                    w.pane_is_narrow(window),
                    w.pane_is_narrow(window) || Density::of(window) <= Density::Compact,
                )
            })
            .unwrap_or_default();

        if let Some(edit) = self.path_edit.as_mut() {
            focus_once(&mut edit.focused, &edit.input.focus_handle(cx), window, cx);
        }
        let locator = match self.path_edit.as_ref().map(|e| e.input.clone()) {
            Some(input) => self.path_field(input, cx).into_any_element(),
            None if search_open => self.search_field(cx).into_any_element(),
            None => self.breadcrumb(narrow, cx),
        };

        h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(ACTION_BAR_H))
            .gap_1()
            .items_center()
            .pl_1()
            .pr_1()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(nav_button("nav-back", "icons/chevron_left.svg", can_back).when(can_back, |b| {
                b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.workspace.update(cx, |ws, cx| ws.go_back(cx)).ok();
                }))
            }))
            .child(nav_button("nav-forward", "icons/chevron_right.svg", can_forward).when(can_forward, |b| {
                b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.workspace.update(cx, |ws, cx| ws.go_forward(cx)).ok();
                }))
            }))
            .child(v_divider())
            // Locator: breadcrumb ⇄ search, owns all remaining width.
            .child(div().flex_1().min_w(px(0.0)).h_full().child(locator))
            // Refresh hides while searching to keep the field roomy.
            .when(fetching, |el| el.child(spinner("fetch-spinner", px(12.0), FG_MUTED)))
            // ⌘R still refreshes when the button gives way in a small window.
            .when(!search_open && !compact, |el| {
                el.child(icon_button_keyed("refresh", "icons/refresh.svg", "Refresh", Reload).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.explorer.update(cx, |e, cx| e.force_reload_entries(cx));
                    },
                )))
            })
            // While searching, this becomes a clear button: closing search resets
            // the query, so one click both clears and closes.
            .child(
                if search_open {
                    icon_button_keyed("toggle-search", "icons/x.svg", "Clear search", CloseSearch)
                        .bg(rgba(SELECT_MUTED))
                } else {
                    icon_button_keyed("toggle-search", "icons/search.svg", "Search", ToggleSearch)
                }
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_search(window, cx))),
            )
            // Directory actions: pinned far right, always visible.
            .child(icon_button("dir-actions", "icons/plus.svg", "New folder, upload, paste\u{2026}").on_click(
                cx.listener(|this, e: &ClickEvent, _, cx| {
                    let pos = e.position();
                    this.workspace.update(cx, |ws, cx| ws.open_actions_menu(pos, cx)).ok();
                }),
            ))
    }
}

/// The bar's input row (path or search): `context` routes its keys.
fn locator_field(context: &'static str, icon: &'static str, input: Entity<TextInput>) -> gpui::Div {
    h_flex()
        .key_context(context)
        .w_full()
        .h_full()
        .pl_1()
        .gap_2()
        .items_center()
        .child(svg().path(icon).size(rem(14.0)).flex_shrink_0().text_color(rgb(FG_SUBTLE)))
        .child(div().flex_grow(1.0).min_w(px(0.0)).child(input))
}

/// A folder path as typed, in the form rspace keeps: no trailing `/` except a root's,
/// and on Windows a drive path pasted with backslashes (`C:\Users`) made `/`-separated.
fn typed_path(typed: &str) -> String {
    let mut path = typed.trim().to_string();
    if cfg!(windows)
        && let [drive, b':', rest @ ..] = path.as_bytes()
        && drive.is_ascii_alphabetic()
        && matches!(rest.first(), None | Some(b'/' | b'\\'))
    {
        path = path.replace('\\', "/");
        if path.len() == 2 {
            path.push('/');
        }
    }
    let end = path.trim_end_matches('/').len().max(root_of(&path).len());
    path.truncate(end);
    path
}

#[cfg(test)]
mod tests {
    use super::typed_path;

    #[test]
    fn typed_paths_lose_trailing_slashes_but_not_their_root() {
        assert_eq!(typed_path(" a/b/ "), "a/b");
        assert_eq!(typed_path("/"), "/");
        assert_eq!(typed_path("/etc/"), "/etc");
        assert_eq!(typed_path(""), "");
    }

    #[test]
    #[cfg(windows)]
    fn typed_drive_paths_are_slash_separated() {
        assert_eq!(typed_path(r"C:\Users\me\"), "C:/Users/me");
        assert_eq!(typed_path("C:"), "C:/");
        assert_eq!(typed_path("C:/"), "C:/");
        assert_eq!(typed_path(r"a\b"), r"a\b", "a backslash can be part of a name");
    }
}
