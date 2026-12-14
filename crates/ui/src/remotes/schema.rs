//! How a backend option becomes a form row: which ones show, the label, and
//! the control, all read from rclone's option data so new backends and
//! options need no code.

use rspace_rclone_rc::{OptionExample, RemoteOption};

/// The control an option renders as.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Control {
    /// 2–6 examples: described choice cards.
    Choices,
    /// More than 6 examples: a searchable list.
    Combo,
    Switch,
    /// One example: a field with that value offered.
    Suggest,
    Text,
}

/// Whether a `Provider` filter (`a,b` or `!a,b`) admits `provider`. Empty
/// filters, and backends without a provider choice, admit everything.
pub(super) fn applies(filter: &str, provider: Option<&str>) -> bool {
    let filter = filter.trim();
    let Some(provider) = provider.filter(|_| !filter.is_empty()) else {
        return true;
    };
    let (negate, list) = match filter.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, filter),
    };
    list.split(',').any(|p| p.trim() == provider) != negate
}

/// Shown in the form: not hidden from the configurator, and for this provider.
pub(super) fn shown(opt: &RemoteOption, provider: Option<&str>) -> bool {
    opt.hide & RemoteOption::HIDE_CONFIGURATOR == 0 && applies(&opt.provider, provider)
}

pub(super) fn examples<'a>(opt: &'a RemoteOption, provider: Option<&str>) -> Vec<&'a OptionExample> {
    opt.examples.iter().filter(|e| applies(&e.provider, provider)).collect()
}

pub(super) fn control(opt: &RemoteOption, provider: Option<&str>) -> Control {
    let examples = examples(opt, provider);
    match examples.len() {
        n if n > 6 => Control::Combo,
        n if n >= 2 => Control::Choices,
        _ if opt.kind == "bool" => Control::Switch,
        // An empty example is rclone's "None": nothing to suggest.
        1 if !examples[0].value.is_empty() => Control::Suggest,
        _ => Control::Text,
    }
}

/// Typed behind dots. rclone's `Sensitive` also covers identifiers it redacts
/// from logs (host, user, account), so only secret-named ones are masked.
pub(super) fn masked(opt: &RemoteOption) -> bool {
    opt.is_password
        || opt.sensitive
            && !opt.name.ends_with("_id")
            && ["secret", "key", "token", "pass", "sas", "connection"].iter().any(|w| opt.name.contains(w))
}

/// `client_id` → `Client ID`.
pub(super) fn label(name: &str) -> String {
    const ACRONYMS: [&str; 18] = [
        "id", "url", "api", "acl", "sse", "kms", "sas", "ssh", "tls", "http", "https", "oauth", "sa", "2fa", "otp",
        "pem", "spn", "md5",
    ];
    let words: Vec<String> = name
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| if ACRONYMS.contains(&w) { w.to_uppercase() } else { w.to_string() })
        .collect();
    let mut out = words.join(" ");
    if let Some(first) = out.get(..1) {
        out.replace_range(..1, &first.to_uppercase());
    }
    out
}

/// rclone's help with blank lines dropped: one line per sentence group.
pub(super) fn help_text(help: &str) -> String {
    help.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n")
}

/// Longer than the three lines a row shows before "More", counting wraps at
/// about the characters a help column fits per line.
pub(super) fn long_help(help: &str) -> bool {
    const CHARS_PER_LINE: usize = 48;
    help_text(help).lines().map(|l| l.chars().count().div_ceil(CHARS_PER_LINE)).sum::<usize>() > 3
}

/// Byte ranges of `http(s)://` links in `text`, ending at whitespace or `)`.
pub(super) fn link_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find("http").map(|i| from + i) {
        let rest = &text[i..];
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let len = rest.find(|c: char| c.is_whitespace() || c == ')').unwrap_or(rest.len());
            let len = rest[..len].trim_end_matches(['.', ',', ';', ':']).len();
            out.push(i..i + len);
            from = i + len;
        } else {
            from = i + 4;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt(kind: &str, examples: &[(&str, &str)]) -> RemoteOption {
        let examples = examples
            .iter()
            .map(|(value, provider)| OptionExample {
                value: (*value).into(),
                help: String::new(),
                provider: (*provider).into(),
            })
            .collect();
        RemoteOption {
            name: "x".into(),
            help: String::new(),
            kind: kind.into(),
            default: String::new(),
            required: false,
            is_password: false,
            advanced: false,
            sensitive: false,
            exclusive: false,
            hide: 0,
            provider: String::new(),
            examples,
        }
    }

    #[test]
    fn provider_filters_include_and_exclude() {
        assert!(applies("", Some("AWS")));
        assert!(applies("AWS,Ceph", None));
        assert!(applies("AWS, Ceph", Some("Ceph")));
        assert!(!applies("AWS,Ceph", Some("Minio")));
        assert!(applies("!AWS,Ceph", Some("Minio")));
        assert!(!applies("!AWS", Some("AWS")));
    }

    #[test]
    fn hidden_and_other_provider_options_are_not_shown() {
        let mut o = opt("string", &[]);
        assert!(shown(&o, None));
        o.hide = 3;
        assert!(!shown(&o, None));
        o.hide = 1;
        o.provider = "AWS".into();
        assert!(shown(&o, Some("AWS")) && !shown(&o, Some("Cloudflare")));
    }

    #[test]
    fn control_follows_example_count_after_filtering() {
        let many: Vec<(&str, &str)> = (0..7).map(|_| ("v", "")).collect();
        assert_eq!(control(&opt("string", &many), None), Control::Combo);
        assert_eq!(control(&opt("string", &[("a", ""), ("b", "")]), None), Control::Choices);
        assert_eq!(control(&opt("string", &[("a", ""), ("b", "AWS")]), Some("Ceph")), Control::Suggest);
        assert_eq!(control(&opt("bool", &[]), None), Control::Switch);
        assert_eq!(control(&opt("string", &[]), None), Control::Text);
        assert_eq!(control(&opt("string", &[("", "")]), None), Control::Text);
    }

    #[test]
    fn only_secret_named_options_are_masked() {
        let sensitive = |name: &str| RemoteOption { name: name.into(), sensitive: true, ..opt("string", &[]) };
        for name in ["client_secret", "secret_access_key", "key", "api_key", "token", "pass", "sas_url"] {
            assert!(masked(&sensitive(name)), "{name}");
        }
        for name in ["host", "user", "account", "client_id", "access_key_id", "domain"] {
            assert!(!masked(&sensitive(name)), "{name}");
        }
        assert!(masked(&RemoteOption { name: "x".into(), is_password: true, ..opt("string", &[]) }));
    }

    #[test]
    fn labels_tidy_option_names() {
        assert_eq!(label("client_id"), "Client ID");
        assert_eq!(label("service_account_file"), "Service account file");
        assert_eq!(label("sse_kms_key_id"), "SSE KMS key ID");
        assert_eq!(label("2fa"), "2FA");
    }

    #[test]
    fn long_help_counts_wrapped_lines() {
        assert!(!long_help("One.\nTwo.\n\nThree."));
        assert!(long_help("One.\nTwo.\nThree.\nFour."));
        assert!(long_help(&"word ".repeat(40)));
    }

    #[test]
    fn links_stop_at_space_paren_and_punctuation() {
        let t = "See https://rclone.org/drive/#x. Or (http://a.b/c) now";
        let r = link_ranges(t);
        assert_eq!(&t[r[0].clone()], "https://rclone.org/drive/#x");
        assert_eq!(&t[r[1].clone()], "http://a.b/c");
    }
}
