//! Add / edit a remote as a self-contained modal entity. The form is generated
//! from `config/providers` and submitted via rclone's interactive
//! `config/create`/`config/update` state machine — no per-backend code, so any
//! current or future backend works.

use std::collections::{HashMap, HashSet};

use gpui::{ClickEvent, Entity, EventEmitter, Focusable};
use serde_json::{Map, Value};

use super::*;

actions!(remote_config, [ConfigNext, ConfigPrev, ConfigConfirm, ConfigCancel, FocusNext, FocusPrev]);
use crate::text_input::TextInput;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ConfigMode {
    Add,
    Edit,
}

#[derive(Clone, PartialEq)]
enum Phase {
    PickType,
    Form,
    /// A question rclone raised mid-flow (OAuth / conditional branch).
    Question,
    Busy,
}

/// Backend types shown as tiles above the full list (ids only; names come from rclone).
const POPULAR: [&str; 6] = ["drive", "dropbox", "onedrive", "s3", "sftp", "webdav"];

#[derive(Clone)]
struct Backend {
    kind: String,
    /// rclone's description, first line.
    title: SharedString,
}

/// Signals to the owning [`Workspace`].
pub(crate) enum RemoteConfigEvent {
    /// Close without changes.
    Dismiss,
    /// A remote was created/updated: close, and reload the list. An edited
    /// remote given another name, `(old, new)`, is still to be renamed.
    Saved { rename: Option<(String, String)> },
}

pub(crate) struct RemoteConfigModal {
    focus_handle: gpui::FocusHandle,
    service: Service,
    /// Asked whether a rename can go ahead.
    workspace: WeakEntity<Workspace>,
    /// Existing remote names, for the uniqueness check.
    remote_names: Vec<String>,
    mode: ConfigMode,
    /// The edited remote's name in the config; `name` may hold a new one.
    original: Option<String>,
    phase: Phase,
    providers: Vec<Provider>,
    kind: String,
    options: Vec<RemoteOption>,
    /// Every option's value, bools as `true`/`false`; empty means rclone's default.
    fields: HashMap<String, Entity<TextInput>>,
    /// Each field's text when the form opened; only changes are sent.
    initial: HashMap<String, String>,
    search: Entity<TextInput>,
    name: Entity<TextInput>,
    answer: Entity<TextInput>,
    show_advanced: bool,
    question: Option<RemoteOption>,
    state: String,
    error: Option<String>,
    /// Focus the phase's primary input on the next render.
    autofocus: bool,
    /// Backend to open straight away once the list loads (Home's quick picks).
    preselect: Option<String>,
    /// Highlighted backend in the picker (keyboard navigation).
    picker_sel: usize,
    picker_scroll: gpui::ScrollHandle,
    /// In-flight config step; dropped on close to abort the rclone request
    /// (and any pending OAuth callback server).
    pending: Option<gpui::Task<()>>,
    /// Sign-in URL while an OAuth backend waits for the browser (from
    /// `config/oauthstatus`), so it can be reopened or copied.
    auth_url: Option<String>,
    /// Polls the OAuth status while a step is in flight.
    auth_poll: Option<gpui::Task<()>>,
    /// Focus handles for the non-input controls, so Tab reaches them too.
    primary_focus: gpui::FocusHandle,
    cancel_focus: gpui::FocusHandle,
    back_focus: gpui::FocusHandle,
    /// The sign-in link was just copied.
    copied: bool,
    advanced_focus: gpui::FocusHandle,
    close_focus: gpui::FocusHandle,
    /// Switches, choice groups and lists: controls that aren't a text input.
    control_focus: HashMap<String, gpui::FocusHandle>,
    /// Options whose full help is open ("More").
    expanded_help: HashSet<String>,
    /// Choice groups set to a custom value ("Other value").
    other: HashSet<String>,
    /// The option whose list is open, its search, and the highlighted match.
    combo: Option<String>,
    combo_query: Entity<TextInput>,
    combo_sel: usize,
    combo_scroll: gpui::ScrollHandle,
    body_scroll: gpui::ScrollHandle,
}

impl EventEmitter<RemoteConfigEvent> for RemoteConfigModal {}

impl Focusable for RemoteConfigModal {
    fn focus_handle(&self, _: &App) -> gpui::FocusHandle {
        self.focus_handle.clone()
    }
}

impl RemoteConfigModal {
    fn new(
        mode: ConfigMode,
        edit_name: Option<&str>,
        workspace: WeakEntity<Workspace>,
        service: Service,
        remote_names: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| TextInput::new(cx, "my-remote"));
        if let Some(n) = edit_name {
            name.update(cx, |i, cx| i.set_text(n.to_string(), cx));
        }
        Self {
            focus_handle: cx.focus_handle(),
            service,
            workspace,
            remote_names,
            mode,
            original: edit_name.map(str::to_string),
            phase: Phase::Busy,
            providers: Vec::new(),
            kind: String::new(),
            options: Vec::new(),
            fields: HashMap::new(),
            initial: HashMap::new(),
            search: cx.new(|cx| TextInput::new(cx, "Search storage types").icon("icons/search.svg").clearable()),
            name,
            answer: cx.new(|cx| TextInput::new(cx, "")),
            show_advanced: false,
            question: None,
            state: String::new(),
            error: None,
            autofocus: true,
            preselect: None,
            picker_sel: 0,
            picker_scroll: gpui::ScrollHandle::new(),
            pending: None,
            auth_url: None,
            auth_poll: None,
            primary_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            back_focus: cx.focus_handle(),
            copied: false,
            advanced_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
            control_focus: HashMap::new(),
            expanded_help: HashSet::new(),
            other: HashSet::new(),
            combo: None,
            combo_query: cx.new(|cx| TextInput::new(cx, "Search").icon("icons/search.svg")),
            combo_sel: 0,
            combo_scroll: gpui::ScrollHandle::new(),
            body_scroll: gpui::ScrollHandle::new(),
        }
    }

    /// Kick off the initial async fetch: backend schemas for add, plus the
    /// stored parameters for edit.
    fn start(&mut self, edit_name: Option<String>, cx: &mut Context<Self>) {
        let service = self.service.clone();
        self.pending = Some(cx.spawn(async move |this, cx| match edit_name {
            None => {
                let result = service.config_providers().await;
                this.update(cx, |this, cx| {
                    match result {
                        Ok(mut providers) => {
                            providers.retain(|p| !p.hide);
                            providers.sort_by_key(|p| p.description.to_lowercase());
                            this.providers = providers;
                            this.phase = Phase::PickType;
                            this.autofocus = true;
                            if let Some(kind) = this.preselect.take() {
                                this.pick_backend(kind, cx);
                            }
                        }
                        Err(e) => this.error = Some(e.to_string()),
                    }
                    cx.notify();
                })
                .ok();
            }
            Some(name) => {
                let providers = service.config_providers().await;
                let stored = service.config_get(name.clone()).await;
                this.update(cx, |this, cx| match (providers, stored) {
                    (Ok(providers), Ok(mut values)) => {
                        let kind = values.get("type").and_then(Value::as_str).unwrap_or_default().to_string();
                        values.remove("type");
                        let options =
                            providers.iter().find(|p| p.name == kind).map(|p| p.options.clone()).unwrap_or_default();
                        this.load_config_fields(kind, options, providers, values, cx);
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        this.error = Some(e.to_string());
                        cx.notify();
                    }
                })
                .ok();
            }
        }));
    }

    /// The picker's `(tiles, list)`: with no search, the popular tiles over every
    /// type; with one, only the matching types.
    fn filtered_backends(&self, cx: &App) -> (Vec<Backend>, Vec<Backend>) {
        let query = self.search.read(cx).text().to_lowercase();
        let entry = |p: &Provider| Backend {
            kind: p.name.clone(),
            title: p.description.lines().next().unwrap_or(&p.name).to_string().into(),
        };
        if query.is_empty() {
            let tiles = POPULAR.iter().filter_map(|k| self.providers.iter().find(|p| p.name == *k).map(entry));
            return (tiles.collect(), self.providers.iter().map(entry).collect());
        }
        let matches = self
            .providers
            .iter()
            .map(entry)
            .filter(|b| b.kind.to_lowercase().contains(&query) || b.title.to_lowercase().contains(&query));
        (Vec::new(), matches.collect())
    }

    /// The backend's name as rclone describes it.
    fn kind_title(&self) -> SharedString {
        self.providers
            .iter()
            .find(|p| p.name == self.kind)
            .and_then(|p| p.description.lines().next())
            .unwrap_or(&self.kind)
            .to_string()
            .into()
    }

    /// The chosen `provider` (S3 and other multi-vendor backends), which filters
    /// the other options and their examples.
    fn provider(&self, cx: &App) -> Option<String> {
        let opt = self.options.iter().find(|o| o.name == "provider")?;
        let value = self.value(opt, cx);
        (!value.is_empty()).then_some(value)
    }

    /// An option's value: what's typed, else rclone's default.
    fn value(&self, opt: &RemoteOption, cx: &App) -> String {
        let typed = self.input(&opt.name).map(|i| i.read(cx).text().to_string()).unwrap_or_default();
        if typed.is_empty() { opt.default.clone() } else { typed }
    }

    /// The input holding an option's value; a mid-flow question uses `answer`.
    fn input(&self, name: &str) -> Option<&Entity<TextInput>> {
        match &self.question {
            Some(q) if self.phase == Phase::Question && q.name == name => Some(&self.answer),
            _ => self.fields.get(name),
        }
    }

    /// The options the form shows for the current provider, basic or advanced.
    fn shown_options(&self, advanced: bool, cx: &App) -> Vec<&RemoteOption> {
        let provider = self.provider(cx);
        self.options.iter().filter(|o| o.advanced == advanced && schema::shown(o, provider.as_deref())).collect()
    }

    fn set_value(&mut self, name: &str, value: String, cx: &mut Context<Self>) {
        if let Some(input) = self.input(name).cloned() {
            input.update(cx, |i, cx| i.set_text(value, cx));
        }
        cx.notify();
    }

    /// Whether finishing the form opens a browser sign-in (an OAuth backend).
    fn signs_in(&self) -> bool {
        self.options.iter().any(|o| o.name == "token")
    }

    fn back_to_types(&mut self, cx: &mut Context<Self>) {
        // Nothing is chosen any more: the steps go back to Storage › Settings.
        self.kind.clear();
        self.options.clear();
        self.phase = Phase::PickType;
        self.error = None;
        self.show_advanced = false;
        self.combo = None;
        self.autofocus = true;
        cx.notify();
    }

    /// Leave a sign-in that's waiting on the browser: abort the step, stop
    /// rclone's callback server, and return to the settings.
    fn back_from_sign_in(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        self.auth_poll = None;
        self.auth_url = None;
        self.question = None;
        self.phase = Phase::Form;
        self.autofocus = true;
        let service = self.service.clone();
        cx.spawn(async move |_, _| {
            let _ = service.config_oauth_stop().await;
        })
        .detach();
        cx.notify();
    }

    fn pick_backend(&mut self, kind: String, cx: &mut Context<Self>) {
        // Move the providers out (load_config_fields stores them back) rather than clone.
        let options = self.providers.iter().find(|p| p.name == kind).map(|p| p.options.clone()).unwrap_or_default();
        let providers = std::mem::take(&mut self.providers);
        self.load_config_fields(kind, options, providers, Map::new(), cx);
    }

    /// Build per-field inputs for the chosen backend and show the form.
    fn load_config_fields(
        &mut self,
        kind: String,
        options: Vec<RemoteOption>,
        providers: Vec<Provider>,
        stored: Map<String, Value>,
        cx: &mut Context<Self>,
    ) {
        let mut fields = HashMap::new();
        let mut initial_text = HashMap::new();
        let mut control_focus = HashMap::new();
        for opt in &options {
            let stored_val = stored.get(&opt.name).and_then(Value::as_str).unwrap_or_default();
            // config/get returns passwords obscured. Unchanged, the revealed
            // value isn't sent back, so the stored one stays as it was.
            let initial = match opt.kind.as_str() {
                "bool" if stored_val.is_empty() => opt.default.clone(),
                _ if opt.is_password => rspace_rclone_rc::obscure::reveal(stored_val).unwrap_or_default(),
                _ => stored_val.to_string(),
            };
            let input = cx.new(|cx| TextInput::new(cx, opt.default.clone()).masked(schema::masked(opt)));
            if !initial.is_empty() {
                input.update(cx, |i, cx| i.set_text(initial.clone(), cx));
            }
            fields.insert(opt.name.clone(), input);
            initial_text.insert(opt.name.clone(), initial);
            control_focus.insert(opt.name.clone(), cx.focus_handle());
        }
        self.kind = kind;
        self.options = options;
        self.providers = providers;
        self.fields = fields;
        self.initial = initial_text;
        self.control_focus = control_focus;
        self.expanded_help.clear();
        self.other.clear();
        self.combo = None;
        self.body_scroll.set_offset(gpui::Point::default());
        self.phase = Phase::Form;
        self.autofocus = true;
        cx.notify();
    }

    /// The remote rclone is asked about: the edited one, whatever its name is
    /// being changed to, or the one being added.
    fn target(&self, cx: &App) -> String {
        self.original.clone().unwrap_or_else(|| self.name.read(cx).text().trim().to_string())
    }

    /// The edited remote's `(old, new)` name, if it was changed.
    fn rename(&self, cx: &App) -> Option<(String, String)> {
        let old = self.original.clone()?;
        let new = self.name.read(cx).text().trim().to_string();
        (new != old).then_some((old, new))
    }

    fn name_error(&self, cx: &App) -> Option<SharedString> {
        let name = self.name.read(cx).text().trim().to_string();
        let rename = self.rename(cx);
        if name.is_empty() {
            Some("Name is required".into())
        } else if self.original.is_some() && rename.is_none() {
            None
        } else if self.remote_names.contains(&name) {
            Some(format!("A remote named \"{name}\" already exists").into())
        } else if let Some(problem) = rspace_rclone_rc::name_problem(&name) {
            Some(problem.into())
        } else {
            let (old, _) = rename?;
            self.workspace.read_with(cx, |ws, cx| ws.rename_blocked(&old, cx)).ok()?.map(Into::into)
        }
    }

    /// Validate the form, setting per-field errors. Returns true when valid.
    /// Expands the advanced section if it hides an invalid field.
    fn validate_config(&mut self, cx: &mut Context<Self>) -> bool {
        let name_err = self.name_error(cx);

        // (entity, error, advanced) for every shown field — clears stale errors too.
        let provider = self.provider(cx);
        let mut fields: Vec<(Entity<TextInput>, Option<SharedString>, bool)> = Vec::new();
        for opt in self.options.iter().filter(|o| schema::shown(o, provider.as_deref())) {
            if let Some(input) = self.fields.get(&opt.name) {
                let err =
                    (opt.required && self.value(opt, cx).trim().is_empty()).then(|| SharedString::from("Required"));
                fields.push((input.clone(), err, opt.advanced));
            }
        }

        self.name.update(cx, |i, cx| i.set_error(name_err.clone(), cx));
        let mut valid = name_err.is_none();
        for (input, err, advanced) in fields {
            if err.is_some() {
                valid = false;
                self.show_advanced |= advanced;
            }
            input.update(cx, |i, cx| i.set_error(err, cx));
        }
        valid
    }

    fn submit_config(&mut self, cx: &mut Context<Self>) {
        if !self.validate_config(cx) {
            self.scroll_to_first_error(cx);
            cx.notify();
            return;
        }
        let name = self.target(cx);
        let provider = self.provider(cx);
        let mut params = Map::new();
        // Only what the form shows: a value typed under another provider doesn't apply.
        for opt in self.options.iter().filter(|o| schema::shown(o, provider.as_deref())) {
            let value = self.fields.get(&opt.name).map(|i| i.read(cx).text().to_string()).unwrap_or_default();
            if self.initial.get(&opt.name) != Some(&value) {
                params.insert(opt.name.clone(), Value::String(value));
            }
        }
        // Only the name changed: no need for rclone's set-up questions.
        if params.is_empty() && self.rename(cx).is_some() {
            return self.saved(cx);
        }
        let (mode, kind) = (self.mode, self.kind.clone());
        self.phase = Phase::Busy;
        self.error = None;
        let opt = serde_json::json!({ "nonInteractive": true, "obscure": true });
        self.run_config_step(mode, name, kind, Value::Object(params), opt, cx);
    }

    /// Bring the first field with an error into view. The form's scroll children
    /// are Remote heading, name row, Options heading, a row per basic option
    /// (or a "nothing to set" line), the advanced toggle, then advanced rows.
    fn scroll_to_first_error(&self, cx: &App) {
        let failed = |name: &str| self.fields.get(name).is_some_and(|i| i.read(cx).error().is_some());
        let base = 3;
        let basic = self.shown_options(false, cx);
        let item = if self.name.read(cx).error().is_some() {
            Some(1)
        } else if let Some(i) = basic.iter().position(|o| failed(&o.name)) {
            Some(base + i)
        } else {
            let advanced = self.shown_options(true, cx);
            advanced.iter().position(|o| failed(&o.name)).map(|j| base + basic.len().max(1) + 1 + j)
        };
        if let Some(item) = item {
            self.body_scroll.scroll_to_item(item);
        }
    }

    fn answer_question(&mut self, cx: &mut Context<Self>) {
        // Trim to match validate_config/submit_config: continuing a mid-flow
        // question under an untrimmed name would target a remote that was never
        // collision-checked.
        let (mode, name, kind, state) = (self.mode, self.target(cx), self.kind.clone(), self.state.clone());
        let mut answer = self.answer.read(cx).text().to_string();
        // rclone stores an answer as sent; its `obscure` flag covers only
        // parameters, so a password answer is obscured here, as its CLI does.
        if self.question.as_ref().is_some_and(|q| q.is_password) && !answer.is_empty() {
            answer = rspace_rclone_rc::obscure::obscure(&answer);
        }
        self.phase = Phase::Busy;
        self.error = None;
        let opt = serde_json::json!({
            "nonInteractive": true, "obscure": true, "continue": true, "state": state, "result": answer,
        });
        self.run_config_step(mode, name, kind, Value::Object(Map::new()), opt, cx);
    }

    fn run_config_step(
        &mut self,
        mode: ConfigMode,
        name: String,
        kind: String,
        params: Value,
        opt: Value,
        cx: &mut Context<Self>,
    ) {
        let service = self.service.clone();
        self.watch_oauth(cx);
        self.pending = Some(cx.spawn(async move |this, cx| {
            let step = match mode {
                ConfigMode::Add => service.config_create(name, kind, params, opt).await,
                ConfigMode::Edit => service.config_update(name, params, opt).await,
            };
            this.update(cx, |this, cx| match step {
                Ok(step) => this.on_config_step(step, cx),
                Err(e) => {
                    this.error = Some(e.to_string());
                    this.phase = this.error_phase();
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// While the step is in flight, poll whether rclone is waiting on a browser
    /// sign-in and surface its URL. Ends once found, or with the step (or the modal).
    fn watch_oauth(&mut self, cx: &mut Context<Self>) {
        let service = self.service.clone();
        self.auth_url = None;
        self.auth_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let url = service.config_oauth_url().await.ok().flatten();
                let found = url.is_some();
                let busy = this
                    .update(cx, |this, cx| {
                        if found {
                            this.auth_url = url;
                            this.copied = false;
                            cx.notify();
                        }
                        this.is_busy()
                    })
                    .unwrap_or(false);
                if found || !busy {
                    break;
                }
            }
        }));
    }

    fn on_config_step(&mut self, step: rspace_rclone_rc::ConfigStep, cx: &mut Context<Self>) {
        if !step.state.is_empty() {
            if let Some(question) = step.option {
                // A password's default is its current value, obscured.
                let default = if question.is_password {
                    rspace_rclone_rc::obscure::reveal(&question.default).unwrap_or_default()
                } else {
                    question.default.clone()
                };
                self.control_focus.entry(question.name.clone()).or_insert_with(|| cx.focus_handle());
                self.other.remove(&question.name);
                self.combo = None;
                self.question = Some(question);
                self.state = step.state;
                self.phase = Phase::Question;
                self.error = (!step.error.is_empty()).then(|| step.error.clone());
                self.autofocus = true;
                // Fresh per question: a password question needs a masked field.
                let masked = self.question.as_ref().is_some_and(schema::masked);
                self.answer = cx.new(|cx| TextInput::new(cx, "").masked(masked));
                self.answer.update(cx, |i, cx| i.set_text(default, cx));
            } else {
                self.error = Some("unexpected config state".into());
                self.phase = Phase::Form;
            }
            cx.notify();
        } else if !step.error.is_empty() {
            self.error = Some(step.error);
            self.phase = self.error_phase();
            cx.notify();
        } else {
            self.saved(cx);
        }
    }

    fn saved(&mut self, cx: &mut Context<Self>) {
        cx.emit(RemoteConfigEvent::Saved { rename: self.rename(cx) });
    }

    /// Phase a recoverable error returns to (a mid-flow question, else the form).
    fn error_phase(&self) -> Phase {
        if self.question.is_some() { Phase::Question } else { Phase::Form }
    }

    fn toggle_advanced(&mut self, cx: &mut Context<Self>) {
        self.show_advanced = !self.show_advanced;
        cx.notify();
    }

    fn toggle_help(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.expanded_help.remove(name) {
            self.expanded_help.insert(name.to_string());
        }
        cx.notify();
    }

    /// Pick one of a choice group's values, leaving "Other value".
    fn choose(&mut self, name: &str, value: String, cx: &mut Context<Self>) {
        self.other.remove(name);
        self.combo = None;
        self.set_value(name, value, cx);
    }

    /// Switch a choice group to a typed value, starting from empty.
    fn choose_other(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.other.insert(name.to_string());
        if let Some(input) = self.input(name).cloned() {
            input.update(cx, |i, cx| i.set_text("", cx));
            input.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn toggle_combo(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.combo.as_deref() == Some(name) {
            self.combo = None;
        } else {
            self.combo = Some(name.to_string());
            self.combo_sel = 0;
            self.combo_query.update(cx, |i, cx| i.set_text("", cx));
            self.combo_query.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        cx.emit(RemoteConfigEvent::Dismiss);
    }

    /// Esc closes an open list first, back on its field; otherwise the dialog.
    fn config_cancel(&mut self, _: &ConfigCancel, window: &mut Window, cx: &mut Context<Self>) {
        match self.combo.take() {
            Some(name) => {
                if let Some(focus) = self.control_focus.get(&name) {
                    focus.focus(window, cx);
                }
                cx.notify();
            }
            None => self.dismiss(cx),
        }
    }

    /// In flight: an OAuth backend may have its auth webserver up (stop it on close).
    pub(crate) fn is_busy(&self) -> bool {
        self.phase == Phase::Busy
    }

    /// Focus the phase's primary input once after opening or advancing a step.
    fn focus_primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.autofocus {
            return;
        }
        self.autofocus = false;
        let input = match self.phase {
            Phase::PickType => Some(self.search.clone()),
            // A yes/no question has no text to type; its switch takes Tab.
            Phase::Question if self.question.as_ref().is_some_and(|q| q.kind == "bool") => None,
            Phase::Question => Some(self.answer.clone()),
            Phase::Form if self.mode == ConfigMode::Add => Some(self.name.clone()),
            _ => None,
        };
        match input {
            Some(input) => input.read(cx).focus_handle(cx).focus(window, cx),
            // Keep focus inside the modal (so its shortcuts dispatch) even when no
            // input is the natural target (e.g. the Busy phase, an edit form).
            None => self.focus_handle.focus(window, cx),
        }
    }
}

impl Workspace {
    pub(crate) fn begin_add_remote(&mut self, cx: &mut Context<Self>) {
        self.begin_add_remote_of(None, cx);
    }

    /// Add a remote, skipping the type list when `kind` names the backend.
    pub(crate) fn begin_add_remote_of(&mut self, kind: Option<String>, cx: &mut Context<Self>) {
        let names = self.remotes.iter().map(|r| r.name.clone()).collect();
        let service = self.app.service.clone();
        let workspace = cx.weak_entity();
        let modal = cx.new(|cx| {
            let mut m = RemoteConfigModal::new(ConfigMode::Add, None, workspace, service, names, cx);
            m.preselect = kind;
            m.start(None, cx);
            m
        });
        self.attach_remote_config(modal, cx);
    }

    pub(crate) fn begin_edit_remote(&mut self, name: String, cx: &mut Context<Self>) {
        let names = self.remotes.iter().map(|r| r.name.clone()).collect();
        let service = self.app.service.clone();
        let workspace = cx.weak_entity();
        let modal = cx.new(|cx| {
            let mut m = RemoteConfigModal::new(ConfigMode::Edit, Some(&name), workspace, service, names, cx);
            m.start(Some(name), cx);
            m
        });
        self.attach_remote_config(modal, cx);
    }

    fn attach_remote_config(&mut self, modal: Entity<RemoteConfigModal>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(&modal, |this, _, event, cx| match event {
            RemoteConfigEvent::Saved { rename } => {
                this.modal = None;
                match rename.clone() {
                    Some((old, new)) => this.rename_remote(old, new, cx),
                    None => this.load_remotes(cx),
                }
            }
            RemoteConfigEvent::Dismiss => this.close_modal(cx),
        });
        // On dismiss with a config step in flight, stop rclone's OAuth webserver
        // so an abandoned interactive auth doesn't keep its port bound.
        let busy = modal.clone();
        let on_dismiss = move |this: &mut Workspace, cx: &mut Context<Workspace>| {
            if busy.read(cx).is_busy() {
                let service = this.app.service.clone();
                cx.spawn(async move |_, _| {
                    let _ = service.config_oauth_stop().await;
                })
                .detach();
            }
        };
        self.show_modal(ActiveModal::new(modal).on_dismiss(on_dismiss).subscribe(sub), cx);
    }
}

mod form;
mod nav;
mod schema;
mod view;
