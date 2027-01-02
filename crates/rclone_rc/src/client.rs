use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use reqwest::Client;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use thiserror::Error;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct JobStatus {
    #[serde(default)]
    pub finished: bool,
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub error: String,
    /// seconds; set by rclone when finished
    #[serde(default)]
    pub duration: f64,
    /// The daemon instance that ran it. rclone numbers jobs from 1 on every
    /// start, so after a restart an old id can name an unrelated job.
    #[serde(default, rename = "executeId")]
    pub execute_id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Stats {
    #[serde(default)]
    pub bytes: u64,
    #[serde(default, rename = "totalBytes")]
    pub total_bytes: u64,
    #[serde(default)]
    pub speed: f64,
    #[serde(default)]
    pub eta: Option<u64>,
    #[serde(default)]
    pub transfers: u64,
    /// Total files queued for this group (0 until rclone has scanned).
    #[serde(default, rename = "totalTransfers")]
    pub total_transfers: u64,
    #[serde(default, rename = "elapsedTime")]
    pub elapsed_time: f64,
    /// Files removed. Deletes and purges transfer no bytes, so this is the only
    /// measure of what they did.
    #[serde(default)]
    pub deletes: u64,
    #[serde(default, rename = "deletedDirs")]
    pub deleted_dirs: u64,
}

/// One finished file from `core/transferred`; rclone keeps the last 100 per
/// stats group, failures included.
#[derive(Debug, Clone, Deserialize)]
pub struct Transfer {
    pub name: String,
    /// Why it failed; empty on success.
    #[serde(default)]
    pub error: String,
}

#[derive(Debug, Clone)]
pub struct RemoteInfo {
    pub name: String,
    pub kind: String,
}

/// A configurable rclone backend (`config/providers`).
#[derive(Debug, Clone, Deserialize)]
pub struct Provider {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Description", default)]
    pub description: String,
    /// Kept for old configs only, like `tardigrade`; not offered for new remotes.
    #[serde(rename = "Hide", default)]
    pub hide: bool,
    #[serde(rename = "Options", default)]
    pub options: Vec<RemoteOption>,
}

/// One backend option, also the shape of an interactive config question
/// (`ConfigOut.Option`). Field names match rclone's JSON.
#[derive(Debug, Clone, Deserialize)]
pub struct RemoteOption {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Help", default)]
    pub help: String,
    #[serde(rename = "Type", default)]
    pub kind: String,
    #[serde(rename = "DefaultStr", default)]
    pub default: String,
    #[serde(rename = "Required", default)]
    pub required: bool,
    #[serde(rename = "IsPassword", default)]
    pub is_password: bool,
    #[serde(rename = "Advanced", default)]
    pub advanced: bool,
    /// Masked like a password, though stored in clear (keys, client secrets).
    #[serde(rename = "Sensitive", default)]
    pub sensitive: bool,
    /// Only one of `examples` is valid; no free-form value.
    #[serde(rename = "Exclusive", default)]
    pub exclusive: bool,
    /// Visibility bits; [`RemoteOption::HIDE_CONFIGURATOR`] keeps it out of the form.
    #[serde(rename = "Hide", default)]
    pub hide: u8,
    /// Which `provider` values the option applies to: `a,b`, or `!a,b` to exclude.
    #[serde(rename = "Provider", default)]
    pub provider: String,
    #[serde(rename = "Examples", default)]
    pub examples: Vec<OptionExample>,
}

impl RemoteOption {
    /// rclone's `OptionHideConfigurator`: asked by the config flow, not shown as a field.
    pub const HIDE_CONFIGURATOR: u8 = 2;
}

#[derive(Debug, Clone, Deserialize)]
pub struct OptionExample {
    #[serde(rename = "Value", default)]
    pub value: String,
    #[serde(rename = "Help", default)]
    pub help: String,
    /// Same filter as [`RemoteOption::provider`].
    #[serde(rename = "Provider", default)]
    pub provider: String,
}

/// One step of the interactive config flow (`config/create`/`config/update`).
/// A non-empty `state` means `option` is the next question to ask; an empty
/// `state` with no error means the remote is fully configured.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConfigStep {
    #[serde(rename = "State", default)]
    pub state: String,
    #[serde(rename = "Option", default)]
    pub option: Option<RemoteOption>,
    #[serde(rename = "Error", default)]
    pub error: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConfigPaths {
    pub config: String,
    pub cache: String,
    pub temp: String,
}

/// What a backend supports (`operations/fsinfo`). `Features` is rclone's flat
/// capability map (`PublicLink`, `SetTier`, `SlowModTime`, …).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FsInfo {
    #[serde(rename = "Features", default)]
    features: HashMap<String, bool>,
    /// Hash types the backend computes natively (e.g. `md5`, `sha1`).
    #[serde(rename = "Hashes", default)]
    pub hashes: Vec<String>,
}

impl FsInfo {
    pub fn has(&self, feature: &str) -> bool {
        self.features.get(feature).copied().unwrap_or(false)
    }
}

/// One entry from `operations/list`. Field names match rclone's JSON.
#[derive(Debug, Clone, Deserialize)]
pub struct Entry {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Path")]
    pub path: String,
    #[serde(rename = "Size")]
    pub size: i64,
    /// RFC3339; empty when the backend omits it. Sorts chronologically as text.
    #[serde(rename = "ModTime", default)]
    pub mod_time: String,
    #[serde(rename = "IsDir")]
    pub is_dir: bool,
}

#[derive(Deserialize)]
struct Listing {
    list: Vec<Entry>,
}

/// Reusable AND matcher: query split+lowercased once, then tested per name.
pub struct Matcher {
    words: Vec<String>,
}

impl Matcher {
    pub fn new(query: &str) -> Self {
        Self { words: query.split_whitespace().map(str::to_lowercase).collect() }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn matches(&self, name: &str) -> bool {
        if self.words.is_empty() {
            return false;
        }
        let name = name.to_lowercase();
        self.words.iter().all(|w| name.contains(w))
    }

    pub fn positions(&self, text: &str) -> Vec<usize> {
        let t: Vec<char> = text.chars().collect();
        let mut hits = BTreeSet::new();
        for w in &self.words {
            let q: Vec<char> = w.chars().collect();
            if q.is_empty() || q.len() > t.len() {
                continue;
            }
            let mut i = 0;
            while i + q.len() <= t.len() {
                if t[i..i + q.len()].iter().zip(&q).all(|(a, b)| a.to_lowercase().eq(b.to_lowercase())) {
                    hits.extend(i..i + q.len());
                    i += q.len();
                } else {
                    i += 1;
                }
            }
        }
        hits.into_iter().collect()
    }
}

fn glob_escape(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for c in query.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '{' | '}' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[derive(Debug, Error)]
pub enum RcError {
    #[error("rc request: {0}")]
    Http(#[from] reqwest::Error),
    #[error("{message}")]
    Status { status: u16, message: String },
    /// The rclone config is encrypted and the daemon holds no (or a wrong)
    /// password; every config-reading call fails until `config/unlock`.
    #[error("the rclone config is encrypted and locked")]
    ConfigLocked,
    /// No such job: the daemon restarted, or the job expired unseen.
    #[error("job not found")]
    JobNotFound,
}

/// rclone's text for a config it cannot decrypt — no password (`--ask-password=false`)
/// or a wrong one. It has no error code, so this marker is the only signal.
const CONFIG_LOCKED_MARKER: &str = "unable to decrypt configuration";

fn status_error(status: u16, body: &str) -> RcError {
    let message = rc_error_message(body);
    if message.contains(CONFIG_LOCKED_MARKER) {
        RcError::ConfigLocked
    } else if message == "job not found" {
        RcError::JobNotFound
    } else {
        RcError::Status { status, message }
    }
}

/// Upper bound for control-plane calls: they answer at once, so running past
/// this means a wedged daemon.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);

/// How a call is bounded and logged; each caller knows which it makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Answers at once (job submission, config bookkeeping): time-bounded.
    Control,
    /// A frequent status poll: bounded like `Control`, logged at `trace`.
    Poll,
    /// Synchronous backend work (listing, check, OAuth sign-in in
    /// `config/create`): takes as long as the remote needs, so it is never cut
    /// off; dropping the request cancels it in rclone instead.
    Backend,
}

fn rc_error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| body.trim().to_string())
}

/// Authenticated client for the rclone remote-control API.
#[derive(Debug, Clone)]
pub struct RcClient {
    base_url: String,
    user: String,
    pass: String,
    http: Client,
}

impl RcClient {
    pub fn new(base_url: String, user: String, pass: String) -> Self {
        // No client-wide read timeout: reqwest applies it to the wait for the
        // response too, which would fail any backend call running past it.
        // Control-plane calls get a per-request bound instead (see `Kind`).
        let http = Client::builder().connect_timeout(Duration::from_secs(5)).build().unwrap_or_else(|_| Client::new());
        Self { base_url, user, pass, http }
    }

    /// POST a control-plane RC method (answers at once; time-bounded) with a
    /// JSON body, returning the decoded response.
    pub async fn call<T: DeserializeOwned>(&self, method: &str, body: &Value) -> Result<T, RcError> {
        self.send(method, body, Kind::Control).await
    }

    /// POST backend work that runs as long as the remote needs (never cut off).
    pub async fn call_backend<T: DeserializeOwned>(&self, method: &str, body: &Value) -> Result<T, RcError> {
        self.send(method, body, Kind::Backend).await
    }

    async fn poll<T: DeserializeOwned>(&self, method: &str, body: &Value) -> Result<T, RcError> {
        self.send(method, body, Kind::Poll).await
    }

    /// Polls log at `trace`, other calls at `debug`, failures at `warn`.
    async fn send<T: DeserializeOwned>(&self, method: &str, body: &Value, kind: Kind) -> Result<T, RcError> {
        let start = std::time::Instant::now();
        let result = self.send_quiet(method, body, kind).await;
        let ms = start.elapsed().as_millis() as u64;
        match &result {
            Err(e) => tracing::warn!(method, elapsed_ms = ms, error = %e, "rc call failed"),
            Ok(_) if kind == Kind::Poll => tracing::trace!(method, elapsed_ms = ms, "rc call"),
            Ok(_) => tracing::debug!(method, elapsed_ms = ms, "rc call"),
        }
        result
    }

    async fn send_quiet<T: DeserializeOwned>(&self, method: &str, body: &Value, kind: Kind) -> Result<T, RcError> {
        let mut req =
            self.http.post(format!("{}/{method}", self.base_url)).basic_auth(&self.user, Some(&self.pass)).json(body);
        if kind != Kind::Backend {
            req = req.timeout(CONTROL_TIMEOUT);
        }
        let resp = req.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(status_error(status.as_u16(), &body));
        }
        Ok(resp.json::<T>().await?)
    }

    /// Fetch up to `max_bytes` of `remote:path`'s content from the `--rc-serve`
    /// object endpoint (a `Range` request), for file previews.
    pub async fn fetch_object(&self, remote: &str, path: &str, max_bytes: u64) -> Result<Vec<u8>, RcError> {
        let url = object_url(&self.base_url, remote, path).map_err(|message| RcError::Status { status: 0, message })?;
        let resp = self
            .http
            .get(url)
            .basic_auth(&self.user, Some(&self.pass))
            .header(reqwest::header::RANGE, format!("bytes=0-{}", max_bytes.saturating_sub(1)))
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() && status != reqwest::StatusCode::PARTIAL_CONTENT {
            let body = resp.text().await.unwrap_or_default();
            return Err(status_error(status.as_u16(), &body));
        }
        // Backends may ignore Range and answer 200 with the whole body.
        let body = resp.bytes().await?;
        let capped = body.len().min(max_bytes as usize);
        Ok(body[..capped].to_vec())
    }

    pub async fn noop(&self) -> Result<(), RcError> {
        let _: Value = self.poll("rc/noop", &json!({})).await?;
        Ok(())
    }

    /// Startup readiness probe: [`Self::noop`] without failure logging, since
    /// connection refusals are expected until the daemon binds its port.
    pub(crate) async fn is_ready(&self) -> bool {
        self.send_quiet::<Value>("rc/noop", &json!({}), Kind::Poll).await.is_ok()
    }

    pub async fn list_remotes(&self) -> Result<Vec<String>, RcError> {
        #[derive(serde::Deserialize)]
        struct Remotes {
            remotes: Vec<String>,
        }
        let r: Remotes = self.call("config/listremotes", &json!({})).await?;
        Ok(r.remotes)
    }

    /// Every remote's stored parameters, by name.
    pub(crate) async fn config_dump(&self) -> Result<BTreeMap<String, serde_json::Map<String, Value>>, RcError> {
        self.call("config/dump", &json!({})).await
    }

    pub async fn remotes(&self) -> Result<Vec<RemoteInfo>, RcError> {
        let mut out: Vec<RemoteInfo> = self
            .config_dump()
            .await?
            .into_iter()
            .map(|(name, cfg)| {
                let kind = cfg.get("type").and_then(Value::as_str).unwrap_or_default().to_string();
                RemoteInfo { name, kind }
            })
            .collect();
        out.sort_by_key(|a| a.name.to_lowercase());
        Ok(out)
    }

    pub async fn config_delete(&self, name: &str) -> Result<(), RcError> {
        let _: Value = self.call("config/delete", &json!({ "name": name })).await?;
        Ok(())
    }

    /// Stop rclone's local OAuth callback webserver (`config/oauthstop`).
    /// Best-effort: errors when no auth runs or the method is absent (older
    /// rclone), so it logs at debug instead of `call`'s warn.
    pub async fn config_oauth_stop(&self) -> Result<(), RcError> {
        let result = self.send_quiet::<Value>("config/oauthstop", &json!({}), Kind::Control).await;
        if let Err(e) = &result {
            tracing::debug!(error = %e, "config/oauthstop best-effort failed");
        }
        result.map(|_| ())
    }

    /// The sign-in URL of rclone's running OAuth server (`config/oauthstatus`),
    /// or `None` when no sign-in is pending.
    pub async fn config_oauth_url(&self) -> Result<Option<String>, RcError> {
        #[derive(Deserialize)]
        struct Status {
            #[serde(default)]
            status: String,
            #[serde(default, rename = "authUrl")]
            auth_url: String,
        }
        let s: Status = self.poll("config/oauthstatus", &json!({})).await?;
        Ok((s.status == "running" && !s.auth_url.is_empty()).then_some(s.auth_url))
    }

    /// Give the daemon the encrypted config's password (`config/unlock`).
    /// rclone accepts any password here; a wrong one surfaces as
    /// [`RcError::ConfigLocked`] on the next config read.
    pub async fn config_unlock(&self, password: &str) -> Result<(), RcError> {
        let _: Value = self.call("config/unlock", &json!({ "configPassword": password })).await?;
        Ok(())
    }

    /// The daemon's rclone version as `(major, minor, patch)` (`core/version`).
    pub async fn version(&self) -> Result<(u32, u32, u32), RcError> {
        #[derive(Deserialize)]
        struct Version {
            decomposed: (u32, u32, u32),
        }
        let v: Version = self.call("core/version", &json!({})).await?;
        Ok(v.decomposed)
    }

    /// Set the daemon-wide transfer rate (`core/bwlimit`): `"off"` or an rclone
    /// bandwidth spec such as `"10M"`.
    pub async fn bwlimit(&self, rate: &str) -> Result<(), RcError> {
        let _: Value = self.call("core/bwlimit", &json!({ "rate": rate })).await?;
        Ok(())
    }

    pub async fn config_providers(&self) -> Result<Vec<Provider>, RcError> {
        #[derive(Deserialize)]
        struct Providers {
            providers: Vec<Provider>,
        }
        let r: Providers = self.call("config/providers", &json!({})).await?;
        Ok(r.providers)
    }

    pub async fn config_paths(&self) -> Result<ConfigPaths, RcError> {
        self.call("config/paths", &json!({})).await
    }

    pub async fn config_get(&self, name: &str) -> Result<serde_json::Map<String, Value>, RcError> {
        self.call("config/get", &json!({ "name": name })).await
    }

    /// One step of interactive remote creation (`config/create`). `parameters`
    /// pre-fills known answers; `opt` drives the state machine
    /// (`state`/`result`/`continue`/`obscure`/`nonInteractive`).
    pub async fn config_create(
        &self,
        name: &str,
        kind: &str,
        parameters: Value,
        opt: Value,
    ) -> Result<ConfigStep, RcError> {
        self.call_backend("config/create", &json!({ "name": name, "type": kind, "parameters": parameters, "opt": opt }))
            .await
    }

    pub async fn config_update(&self, name: &str, parameters: Value, opt: Value) -> Result<ConfigStep, RcError> {
        self.call_backend("config/update", &json!({ "name": name, "parameters": parameters, "opt": opt })).await
    }

    /// List one directory level. `fs` is the remote (e.g. `"drive:"`), `remote`
    /// is the path within it (empty for the root).
    pub async fn list(&self, fs: &str, remote: &str) -> Result<Vec<Entry>, RcError> {
        // `noMimeType`: never shown, and on some backends (S3) reading it costs
        // a request per object.
        let r: Listing = self
            .call_backend("operations/list", &json!({ "fs": fs, "remote": remote, "opt": { "noMimeType": true } }))
            .await?;
        Ok(r.list)
    }

    pub async fn fsinfo(&self, fs: &str) -> Result<FsInfo, RcError> {
        self.call_backend("operations/fsinfo", &json!({ "fs": fs })).await
    }

    /// Server-side file bound on longest query word; caller narrows with [`Matcher`].
    pub async fn list_filtered(&self, fs: &str, remote: &str, query: &str) -> Result<Vec<Entry>, RcError> {
        let anchor = query.split_whitespace().max_by_key(|w| w.chars().count()).unwrap_or(query);
        let pattern = format!("*{}*", glob_escape(anchor));
        let r: Listing = self
            .call_backend(
                "operations/list",
                &json!({
                    "fs": fs,
                    "remote": remote,
                    "opt": { "recurse": true, "noMimeType": true },
                    "_filter": { "IncludeRule": [pattern], "IgnoreCase": true },
                }),
            )
            .await?;
        Ok(r.list)
    }

    /// Run `method` as an async rclone job in stats group `group`, returning the
    /// job id immediately. Progress is then read via [`stats`](Self::stats) and
    /// state via [`job_status`](Self::job_status).
    pub async fn call_async(&self, method: &str, mut params: Value, group: &str) -> Result<u64, RcError> {
        params["_async"] = Value::Bool(true);
        params["_group"] = Value::String(group.to_string());
        #[derive(Deserialize)]
        struct JobId {
            jobid: u64,
        }
        let r: JobId = self.call(method, &params).await?;
        Ok(r.jobid)
    }

    pub async fn job_status(&self, jobid: u64) -> Result<JobStatus, RcError> {
        self.poll("job/status", &json!({ "jobid": jobid })).await
    }

    pub async fn job_stop(&self, jobid: u64) -> Result<(), RcError> {
        let _: Value = self.call("job/stop", &json!({ "jobid": jobid })).await?;
        Ok(())
    }

    /// `short`: skip the per-file transferring/checking arrays (unused).
    pub async fn stats(&self, group: &str) -> Result<Stats, RcError> {
        self.poll("core/stats", &json!({ "group": group, "short": true })).await
    }

    pub async fn transferred(&self, group: &str) -> Result<Vec<Transfer>, RcError> {
        #[derive(Deserialize)]
        struct Transferred {
            #[serde(default)]
            transferred: Vec<Transfer>,
        }
        let r: Transferred = self.call("core/transferred", &json!({ "group": group })).await?;
        Ok(r.transferred)
    }

    /// Free a finished job's stats group; rcd otherwise keeps every group.
    pub async fn stats_delete(&self, group: &str) -> Result<(), RcError> {
        let _: Value = self.call("core/stats-delete", &json!({ "group": group })).await?;
        Ok(())
    }

    pub async fn quit(&self) -> Result<(), RcError> {
        let _: Value = self.call("core/quit", &json!({})).await?;
        Ok(())
    }
}

#[cfg(test)]
mod matcher_tests {
    use super::Matcher;

    #[test]
    fn matches_all_words_case_insensitive() {
        let m = Matcher::new("Foo Bar");
        assert!(m.matches("a foobar baz"));
        assert!(m.matches("BAR foo"));
        assert!(!m.matches("foo only"));
        assert!(!Matcher::new("").matches("anything"));
    }

    #[test]
    fn positions_marks_matched_runs() {
        assert_eq!(Matcher::new("ba").positions("abate"), vec![1, 2]);
        assert!(Matcher::new("zz").positions("abate").is_empty());
    }
}

#[cfg(test)]
mod error_tests {
    use super::{RcError, status_error};

    #[test]
    fn decrypt_failures_map_to_config_locked() {
        let locked = r#"{"error":"panic received: fatal error: Failed to load config file \"/x/rclone.conf\": unable to decrypt configuration and not allowed to ask for password - set RCLONE_CONFIG_PASS to your configuration password","status":500}"#;
        assert!(matches!(status_error(500, locked), RcError::ConfigLocked));
        let wrong = r#"{"error":"Failed to load config file \"/x\": using RCLONE_CONFIG_PASS env password, unable to decrypt configuration","status":500}"#;
        assert!(matches!(status_error(500, wrong), RcError::ConfigLocked));
        assert!(matches!(status_error(500, r#"{"error":"directory not found"}"#), RcError::Status { .. }));
        assert!(matches!(status_error(500, r#"{"error":"job not found"}"#), RcError::JobNotFound));
    }
}

/// `--rc-serve` serves objects at `/[fs]/path` (literal brackets). The fs is
/// rooted like [`fs_split`]'s, so an absolute local path serves from its root.
fn object_url(base: &str, remote: &str, path: &str) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse(base).map_err(|e| e.to_string())?;
    let (fs, rel) = crate::ops::fs_split(remote, path);
    // Per-segment encoding: `set_path` leaves '%' verbatim, assuming it
    // already introduces an escape.
    url.path_segments_mut()
        .map_err(|_| "bad base url".to_string())?
        .clear()
        .push(&format!("[{fs}]"))
        .extend(rel.split('/').filter(|s| !s.is_empty()));
    Ok(url)
}

#[cfg(test)]
mod url_tests {
    /// The preview URL percent-encodes the path, '%' included: unescaped, it
    /// either forms an invalid escape or decodes into a different object.
    fn preview_url(base: &str, remote: &str, path: &str) -> String {
        super::object_url(base, remote, path).unwrap().to_string()
    }

    #[test]
    fn percent_and_slashes_are_encoded() {
        let base = "http://127.0.0.1:5572";
        assert!(preview_url(base, "gd", "50% off.pdf").ends_with("/50%25%20off.pdf"));
        // A literal '%2F' in a name stays one segment, not a path separator.
        assert!(preview_url(base, "gd", "report%2Fq1.pdf").ends_with("/report%252Fq1.pdf"));
        // Real separators stay separators.
        assert!(preview_url(base, "gd", "dir/sub/a.txt").ends_with("/dir/sub/a.txt"));
        // `--rc-serve` matches on literal brackets, so those must NOT be escaped.
        assert!(preview_url(base, "gd", "a.txt").contains("/[gd:]/"));
        // An absolute path roots the fs at `/` (verified against rclone 1.76).
        assert!(preview_url(base, "loc", "/etc/hosts").ends_with("/[loc:%2F]/etc/hosts"));
    }
}
