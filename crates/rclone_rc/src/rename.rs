//! Renaming a remote. rclone has no call for it, so its settings are copied to
//! the new name and the old one is deleted, once every remote built on it
//! (crypt, alias, union, combine, ...) points at the copy.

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

impl RcClient {
    /// Rename remote `old` to `new`, which must be unused. On failure the config is
    /// put back; until the last step both names work, so nothing can be lost.
    pub async fn config_rename(&self, old: &str, new: &str) -> Result<(), RcError> {
        // Asked afresh: another program may have added it, and the copy would overwrite it.
        let mut remotes = self.config_dump().await?;
        if remotes.contains_key(new) {
            return Err(refused(format!("A remote named \"{new}\" already exists")));
        }
        let Some(settings) = remotes.remove(old) else {
            return Err(refused(format!("There is no remote named \"{old}\"")));
        };
        // Created as `local`, with the real type among the parameters: rclone then
        // doesn't run the backend's own set-up, which may ask or go online.
        self.config_create(new, "local", Value::Object(settings.clone()), as_is()).await?;
        let mut moved = Vec::new();
        let result = self.take_over(old, new, &settings, &mut moved).await;
        if result.is_err() {
            for (name, was) in moved {
                let _ = self.config_update(&name, Value::Object(was), as_is()).await;
            }
            let _ = self.config_delete(new).await;
        }
        result
    }

    /// Check the copy, point the remotes built on `old` at it, and delete `old`.
    /// `moved` collects the changed remotes with their previous values.
    async fn take_over(
        &self,
        old: &str,
        new: &str,
        settings: &Map<String, Value>,
        moved: &mut Vec<(String, Map<String, Value>)>,
    ) -> Result<(), RcError> {
        let remotes = self.config_dump().await?;
        if remotes.get(new) != Some(settings) {
            return Err(refused("rclone didn\u{2019}t copy every setting".into()));
        }
        for (name, config) in remotes {
            let (mut was, mut now) = (Map::new(), Map::new());
            for key in ["remote", "upstreams"] {
                if let Some(value) = config.get(key).and_then(Value::as_str)
                    && let Some(repointed) = repoint(key, value, old, new)
                {
                    was.insert(key.into(), value.into());
                    now.insert(key.into(), repointed.into());
                }
            }
            if !now.is_empty() {
                moved.push((name.clone(), was));
                self.config_update(&name, Value::Object(now), as_is()).await?;
            }
        }
        self.config_delete(old).await
    }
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
    fn names_follow_rclones_rules() {
        for ok in ["gdrive", "my drive", "\u{fc}n\u{ef}", "a.b", "a@b+c", "a_b-c"] {
            assert_eq!(name_problem(ok), None, "{ok}");
        }
        for bad in ["a:b", "a/b", " a", "a ", "-a"] {
            assert!(name_problem(bad).is_some(), "{bad}");
        }
    }
}
