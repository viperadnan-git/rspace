//! Read-only lookups (size, storage, details, checksum, public link), each
//! shown as a toast that resolves into its result.

use super::*;

impl Workspace {
    /// Run a read-only [`InfoOp`] and show its result; a public link and a
    /// checksum are copied too. Shared by the palette and the preview pane.
    pub(crate) fn run_info_op(&mut self, op: InfoOp, args: Vec<ArgValue>, cx: &mut Context<Self>) {
        let Some((method, params)) = op.build(&args) else {
            return;
        };
        let (doing, failed) = wording(op);
        let target = InfoTarget::new(&args);
        let toast = self.toast(ToastBody::working(format!("{doing}\u{2026}")).location(target.location()), cx);
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            let res = service.query(method, params).await;
            this.update(cx, |this, cx| {
                let body = match res.map(|v| op.parse(&v)) {
                    Ok(Some(result)) => this.info_result(&target, result, cx),
                    Ok(None) => ToastBody::notice("Nothing to show").location(target.location()),
                    Err(e) => ToastBody::failed(failed).detail(e.to_string()),
                };
                this.resolve_toast(toast, body, cx);
            })
            .ok();
        })
        .detach();
    }

    fn info_result(&self, target: &InfoTarget, result: InfoResult, cx: &mut Context<Self>) -> ToastBody {
        let (remote, location) = (&target.remote, target.location());
        match result {
            // Some backends report no figures, or only some: Google shared
            // drives and service accounts have no limit.
            InfoResult::Quota { used, total, free } => {
                let title = match (free, used, total) {
                    (Some(f), ..) => format!("{remote} has {} free", human_size(f)),
                    (None, Some(u), _) => format!("{remote} has {} in use", human_size(u)),
                    (None, None, Some(t)) => format!("{remote} holds {}", human_size(t)),
                    (None, None, None) => format!("{remote} doesn\u{2019}t report its storage"),
                };
                let body = ToastBody::notice(title).icon(remote_icon(self.remote_kind(remote)), FG_MUTED).sticky();
                match (used, total) {
                    (Some(u), Some(t)) if t > 0 => {
                        body.meter(u as f32 / t as f32, format!("{} of {} used", human_size(u), human_size(t)))
                    }
                    (Some(u), _) if free.is_some() => body.detail(format!("{} used", human_size(u))),
                    _ => body,
                }
            }
            InfoResult::Size { count, bytes } => {
                ToastBody::notice(format!("{} in {}", human_size(bytes), plural(count as u64, "item")))
                    .icon("icons/folder.svg", ACCENT_TEXT)
                    .location(location)
                    .sticky()
            }
            InfoResult::Stat { name, bytes, is_dir } => {
                let body = if is_dir {
                    ToastBody::notice(name).icon("icons/folder.svg", ACCENT_TEXT)
                } else {
                    ToastBody::notice(format!("{name}, {}", human_size(bytes))).icon("icons/file.svg", FG_MUTED)
                };
                body.location(location).sticky()
            }
            InfoResult::Hash(sum) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(sum.clone()));
                let kind = target.name.as_deref().unwrap_or("Checksum").to_uppercase();
                let file = target.path.rsplit('/').next().unwrap_or_default().to_string();
                ToastBody::done(format!("{kind} copied")).detail(file).checksum(sum).sticky()
            }
            InfoResult::Link(url) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
                ToastBody::done("Public link copied").link(url)
            }
        }
    }
}

/// What an info op is about: its path, and the name it was given (a hash type).
struct InfoTarget {
    remote: String,
    /// Empty for a remote's root.
    path: String,
    name: Option<String>,
}

impl InfoTarget {
    fn new(args: &[ArgValue]) -> Self {
        let mut target = Self { remote: String::new(), path: String::new(), name: None };
        for arg in args {
            match arg {
                ArgValue::Path { remote, path, .. } => {
                    (target.remote, target.path) = (remote.clone(), path.clone());
                }
                ArgValue::Name(name) => target.name = Some(name.clone()),
            }
        }
        target
    }

    fn location(&self) -> String {
        format!("{}:{}", self.remote, self.path)
    }
}

/// An op's wording while it runs, and when it fails.
fn wording(op: InfoOp) -> (&'static str, &'static str) {
    match op {
        InfoOp::Size => ("Calculating the size", "Couldn\u{2019}t calculate the size"),
        InfoOp::About => ("Reading storage", "Couldn\u{2019}t read storage"),
        InfoOp::Stat => ("Reading details", "Couldn\u{2019}t read the details"),
        InfoOp::PublicLink => ("Creating a public link", "Couldn\u{2019}t create a public link"),
        InfoOp::Hash => ("Calculating the checksum", "Couldn\u{2019}t calculate the checksum"),
    }
}
