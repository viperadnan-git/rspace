//! Renaming a remote. rclone has no call for it, so its settings are copied to
//! the new name and the old one is deleted, once every remote built on it
//! (crypt, alias, union, combine, ...) points at the copy.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::client::{RcClient, RcError};

/// Why rclone would refuse `name` (`fspath.CheckConfigName`).
pub fn name_problem(name: &str) -> Option<&'static str> {
    let allowed = |c: char| c.is_alphanumeric() || "_-.+@ ".contains(c);
    if !name.chars().all(allowed) {
        Some("Use only letters, numbers, spaces and _ - . + @")
    } else if name.starts_with(['-', ' ']) || name.ends_with(' ') {
        Some("Can\u{2019}t start with - or a space, or end with a space")
    } else {
        None
    }
}

/// A remote built on the renamed one: the options naming it, before and after.
#[derive(Debug, PartialEq)]
struct Dependent {
    name: String,
    was: Map<String, Value>,
    now: Map<String, Value>,
}

impl RcClient {
    /// Rename remote `old` to `new`, which must be unused. Until the last step both
    /// names work. A failure rclone reports is undone; when its answer is lost, both
    /// are kept, as removing either could then remove the only one left.
    pub async fn config_rename(&self, old: &str, new: &str) -> Result<(), RcError> {
        // Asked afresh: another program may have added it, and the copy would overwrite it.
        let mut remotes = self.config_dump().await?;
        if remotes.contains_key(new) {
            return Err(refused(format!("A remote named \"{new}\" already exists")));
        }
        let Some(settings) = remotes.remove(old) else {
            return Err(refused(format!("There is no remote named \"{old}\"")));
        };
        let dependents = dependents(&remotes, old, new)?;
        let (cache, name) = (self.config_paths().await?.cache, old.to_string());
        let unsent = tokio::task::spawn_blocking(move || has_unsent_files(cache.as_ref(), &name)).await;
        if unsent.unwrap_or(true) {
            return Err(refused(
                "Files written to its mount haven\u{2019}t uploaded yet. Mount it until they have".into(),
            ));
        }
        // Created as `local`, with the real type among the parameters: rclone then
        // doesn't run the backend's own set-up, which may ask or go online.
        self.config_create(new, "local", Value::Object(settings.clone()), as_is()).await?;
        let Err(e) = self.take_over(old, new, &settings, &dependents).await else {
            return Ok(());
        };
        let undone = match &e {
            RcError::Http(_) => {
                if self.config_dump().await.is_ok_and(|now| now.contains_key(new) && !now.contains_key(old)) {
                    return Ok(());
                }
                false
            }
            _ => self.undo(new, &dependents).await.is_ok(),
        };
        Err(if undone { e } else { refused(format!("{e}. Both \"{old}\" and \"{new}\" were kept")) })
    }

    /// Check the copy, point the remotes built on `old` at it, and delete `old`.
    async fn take_over(
        &self,
        old: &str,
        new: &str,
        settings: &Map<String, Value>,
        dependents: &[Dependent],
    ) -> Result<(), RcError> {
        if self.config_get(new).await? != *settings {
            return Err(refused("rclone didn\u{2019}t copy every setting".into()));
        }
        for d in dependents {
            self.config_update(&d.name, Value::Object(d.now.clone()), as_is()).await?;
        }
        self.config_delete(old).await
    }

    /// Point `dependents` back, then delete the copy nothing uses any more.
    async fn undo(&self, new: &str, dependents: &[Dependent]) -> Result<(), RcError> {
        for d in dependents {
            self.config_update(&d.name, Value::Object(d.was.clone()), as_is()).await?;
        }
        self.config_delete(new).await
    }
}

/// The remotes built on `old`, with their options moved to `new`. Fails on one
/// that names `old` where it can't be replaced.
fn dependents(remotes: &BTreeMap<String, Map<String, Value>>, old: &str, new: &str) -> Result<Vec<Dependent>, RcError> {
    let mut found = Vec::new();
    for (name, config) in remotes {
        let (mut was, mut now) = (Map::new(), Map::new());
        for key in ["remote", "upstreams"] {
            let Some(value) = config.get(key).and_then(Value::as_str) else { continue };
            let repointed = repoint(key, value, old, new);
            if nests(repointed.as_deref().unwrap_or(value), old) {
                return Err(refused(format!(
                    "\"{name}\" uses it inside a connection string. Change that remote first"
                )));
            }
            if let Some(repointed) = repointed {
                was.insert(key.into(), value.into());
                now.insert(key.into(), repointed.into());
            }
        }
        if !now.is_empty() {
            found.push(Dependent { name: name.clone(), was, now });
        }
    }
    Ok(found)
}

/// Whether `value` names `remote` as an option of a connection string, such as
/// `:crypt,remote="gd:enc":`.
fn nests(value: &str, remote: &str) -> bool {
    value
        .match_indices(remote)
        .any(|(at, _)| value[..at].ends_with(['=', '"', '\'']) && value[at + remote.len()..].starts_with([':', ',']))
}

/// Whether rclone's `cache` folder holds files written to `remote`'s mount and not
/// uploaded. They are kept under its name, so a renamed remote would never send them.
fn has_unsent_files(cache: &Path, remote: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Meta {
        #[serde(rename = "Dirty", default)]
        dirty: bool,
    }
    // `name`, or `name{hash}` when mounted with options in its path.
    let of_remote = |name: &str| name.strip_prefix(remote).is_some_and(|rest| rest.is_empty() || rest.starts_with('{'));
    let entries = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut dirs: Vec<_> = entries(&cache.join("vfsMeta"))
        .filter(|e| e.file_name().to_str().is_some_and(of_remote))
        .map(|e| e.path())
        .collect();
    while let Some(dir) = dirs.pop() {
        for entry in entries(&dir) {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(entry.path());
            } else if std::fs::read(entry.path())
                .is_ok_and(|json| serde_json::from_slice::<Meta>(&json).is_ok_and(|m| m.dirty))
            {
                return true;
            }
        }
    }
    false
}

fn refused(message: String) -> RcError {
    RcError::Status { status: 409, message }
}

/// Store the parameters exactly as given.
fn as_is() -> Value {
    json!({ "nonInteractive": true, "noObscure": true })
}

/// `value` of option `key` with paths on `old` moved to `new`; `None` if it has none.
fn repoint(key: &str, value: &str, old: &str, new: &str) -> Option<String> {
    // `old:path`, or `old,option=x:path`.
    let path = |s: &str| {
        let rest = s.strip_prefix(old)?;
        rest.starts_with([':', ',']).then(|| format!("{new}{rest}"))
    };
    if key != "upstreams" {
        return path(value);
    }
    let mut changed = false;
    let fields: Vec<String> = split_upstreams(value)
        .into_iter()
        .map(|field| {
            // combine's upstreams are `dir=remote:path`.
            let moved = path(&field)
                .or_else(|| field.split_once('=').and_then(|(dir, p)| path(p).map(|p| format!("{dir}={p}"))));
            changed |= moved.is_some();
            quote_upstream(moved.unwrap_or(field))
        })
        .collect();
    changed.then(|| fields.join(" "))
}

/// Split rclone's `SpaceSepList`: CSV with spaces, where a quoted field is
/// quoted whole and `""` is a quote in it.
fn split_upstreams(list: &str) -> Vec<String> {
    let (mut fields, mut field, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = list.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' => quoted = !quoted,
            ' ' if !quoted => fields.push(std::mem::take(&mut field)),
            _ => field.push(c),
        }
    }
    fields.push(field);
    fields.retain(|f| !f.is_empty());
    fields
}

fn quote_upstream(field: String) -> String {
    if field.contains([' ', '"']) { format!("\"{}\"", field.replace('"', "\"\"")) } else { field }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repoints_only_paths_on_the_remote() {
        let go = |key, value| repoint(key, value, "gd", "my drive");
        assert_eq!(go("remote", "gd:enc").as_deref(), Some("my drive:enc"));
        assert_eq!(go("remote", "gd,shared_with_me=true:x").as_deref(), Some("my drive,shared_with_me=true:x"));
        for other in ["gd2:enc", "/data/gd:x", "gd", "x-gd:"] {
            assert_eq!(go("remote", other), None, "{other}");
        }
        assert_eq!(go("upstreams", "gd:a gd2:b").as_deref(), Some("\"my drive:a\" gd2:b"));
        assert_eq!(go("upstreams", "one=gd:a \"two=b c:x\"").as_deref(), Some("\"one=my drive:a\" \"two=b c:x\""));
        assert_eq!(go("upstreams", "gd2:a b:gd:"), None);
        assert_eq!(repoint("upstreams", "\"my drive:a\" b:", "my drive", "gd").as_deref(), Some("gd:a b:"));
    }

    #[test]
    fn a_nested_use_stops_the_rename() {
        let remotes = |value: &str| {
            let config = json!({ "type": "alias", "remote": value }).as_object().unwrap().clone();
            BTreeMap::from([("nest".to_string(), config)])
        };
        let go = |value| dependents(&remotes(value), "gd", "my gd");
        for nested in [r#":alias,remote="gd:enc":"#, ":crypt,remote='gd,x=y:enc':", r#"gd,upstream="gd:a":b"#] {
            assert!(go(nested).unwrap_err().to_string().contains("nest"), "{nested}");
        }
        for other in ["gd2:enc", r#":alias,remote="gd2:enc":"#, "/data"] {
            assert_eq!(go(other).unwrap(), [], "{other}");
        }
        assert_eq!(go("gd:enc").unwrap()[0].now["remote"], "my gd:enc");
    }

    /// What the stand-in rclone does with `config/delete` of `old`.
    #[derive(Clone, Copy, PartialEq)]
    enum Delete {
        Refuse,
        /// Carried out, but the connection drops before the answer.
        LoseAnswer,
        /// Dropped before it is carried out.
        LoseCall,
    }

    /// Rename `old` to `new` against a stand-in rclone; the result, and the config after.
    async fn rename_with(delete: Delete) -> (Result<(), RcError>, BTreeMap<String, Value>) {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::sync::{Arc, Mutex};
        let config = Arc::new(Mutex::new(BTreeMap::from([
            ("old".to_string(), json!({ "type": "drive", "token": "t" })),
            ("vault".to_string(), json!({ "type": "crypt", "remote": "old:enc" })),
        ])));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let served = config.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut head, mut length) = (String::new(), 0);
                reader.read_line(&mut head).unwrap();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                let name = body["name"].as_str().unwrap_or_default().to_string();
                let mut config = served.lock().unwrap();
                let mut status = "200 OK";
                let answer = match head.split(' ').nth(1).unwrap() {
                    "/config/dump" => json!(*config),
                    "/config/get" => config[&name].clone(),
                    "/config/paths" => json!({ "config": "", "cache": "/nonexistent", "temp": "" }),
                    "/config/delete" if name == "old" && delete == Delete::LoseCall => continue,
                    "/config/delete" if name == "old" && delete == Delete::Refuse => {
                        status = "500 Internal Server Error";
                        json!({ "error": "disk full" })
                    }
                    "/config/delete" => {
                        config.remove(&name);
                        if name == "old" {
                            continue;
                        }
                        json!({})
                    }
                    "/config/create" | "/config/update" => {
                        let entry = config.entry(name).or_insert_with(|| json!({}));
                        for (key, value) in body["parameters"].as_object().unwrap() {
                            entry[key] = value.clone();
                        }
                        json!({})
                    }
                    other => panic!("unexpected call {other}"),
                }
                .to_string();
                let length = answer.len();
                write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{answer}")
                    .unwrap();
            }
        });
        let result = RcClient::new(url, String::new(), String::new()).config_rename("old", "new").await;
        let after = config.lock().unwrap().clone();
        (result, after)
    }

    #[tokio::test]
    async fn a_failed_rename_never_loses_the_remote() {
        let (result, after) = rename_with(Delete::Refuse).await;
        assert_eq!(result.unwrap_err().to_string(), "disk full");
        assert_eq!(after.keys().collect::<Vec<_>>(), ["old", "vault"], "undone");
        assert_eq!(after["vault"]["remote"], "old:enc");

        let (result, after) = rename_with(Delete::LoseAnswer).await;
        result.expect("it was carried out");
        assert_eq!(after.keys().collect::<Vec<_>>(), ["new", "vault"]);
        assert_eq!((&after["new"]["token"], &after["vault"]["remote"]), (&json!("t"), &json!("new:enc")));

        let (result, after) = rename_with(Delete::LoseCall).await;
        assert!(result.unwrap_err().to_string().contains("were kept"));
        assert_eq!(after.keys().collect::<Vec<_>>(), ["new", "old", "vault"]);
    }

    #[test]
    fn names_follow_rclones_rules() {
        for ok in ["gdrive", "my drive", "\u{fc}n\u{ef}", "a.b", "a@b+c", "a_b-c"] {
            assert_eq!(name_problem(ok), None, "{ok}");
        }
        for bad in ["a:b", "a/b", " a", "a ", "-a"] {
            assert!(name_problem(bad).is_some(), "{bad}");
        }
    }
}
