//! Side and status panels, rendered as `Workspace` methods.

use super::*;

/// Bandwidth-limit presets, shared by the status-bar menu and Settings.
const BANDWIDTH: [(Option<&str>, &str); 4] =
    [(None, "Unlimited"), (Some("1M"), "1 MiB/s"), (Some("10M"), "10 MiB/s"), (Some("50M"), "50 MiB/s")];

/// The MiB/s of a custom (non-preset) limit, as Settings stores it (`"{n}M"`).
pub(crate) fn custom_mib(rate: Option<&str>) -> Option<u64> {
    let rate = rate.filter(|r| BANDWIDTH.iter().all(|(preset, _)| preset != &Some(*r)))?;
    rate.strip_suffix('M')?.parse().ok()
}

/// The rate [`custom_mib`] reads back.
pub(crate) fn custom_rate(mib: u64) -> String {
    format!("{mib}M")
}

/// How a limit reads in the UI: its preset label, else "{n} MiB/s".
pub(crate) fn bw_label(rate: &str) -> String {
    match (BANDWIDTH.iter().find(|(preset, _)| *preset == Some(rate)), custom_mib(Some(rate))) {
        (Some((_, label)), _) => label.to_string(),
        (None, Some(mib)) => format!("{mib} MiB/s"),
        (None, None) => format!("{rate}/s"),
    }
}

pub(crate) fn custom_limit_field(mib: u64, cx: &mut Context<NumberField>) -> NumberField {
    NumberField::new(mib, 1, 9999, 1, "MiB/s", cx)
}

mod rc_menu;
pub(crate) use rc_menu::{ChoiceNext, ChoicePrev, RcMenu, RcMenuEvent, RcState};
mod settings;
pub(crate) use settings::mount_limit_fields;
mod status;
