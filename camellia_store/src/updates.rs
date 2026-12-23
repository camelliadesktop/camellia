// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P6: when the store checks for updates, what it takes, and what it tells
//! the user (documentation/p6_updates.md). Pure.

use camellia_l10n::fl;
use std::time::Duration;

use camellia_apps::metadata::parse_version;
use fidl_camellia_apps as fapps;

/// The first check after boot: once the session has settled.
pub const AFTER_BOOT: Duration = Duration::from_secs(2 * 60);
/// After a login: the account's apps are now known.
pub const AFTER_LOGIN: Duration = Duration::from_secs(60);
/// After a check that reached the repository.
pub const INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// The first retry after a check that could not.
pub const RETRY: Duration = Duration::from_secs(15 * 60);

/// How the last check ended, for the next deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The repository answered (whatever was or was not updated).
    Reached,
    /// It could not be reached, or its catalogue did not verify; this many
    /// such checks in a row, counting this one.
    Failed(u32),
}

/// The delay to the next check.
pub fn next_delay(outcome: Outcome) -> Duration {
    match outcome {
        Outcome::Reached => INTERVAL,
        Outcome::Failed(n) => {
            let doubled = RETRY.saturating_mul(1u32 << n.saturating_sub(1).min(16));
            doubled.min(INTERVAL)
        }
    }
}

/// What one check does (p6 §3), decided before anything is done.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// The packages to install, for the logged-in account.
    pub apps: Vec<String>,
    /// Start the offered system update.
    pub start_system: bool,
}

/// The check's decisions: every app the logged-in account has an update
/// for (`update_available`, the one definition: a strictly newer version,
/// P6b), none with nobody logged in; and the system update when one is
/// offered (`system_offer`: newer than the running release) and none is
/// running or waiting.
pub fn plan(
    entries: &[fapps::CatalogEntry],
    logged_in: bool,
    system_offered: bool,
    system_busy: bool,
) -> Plan {
    let apps = if logged_in {
        entries
            .iter()
            .filter(|e| e.update_available == Some(true))
            .filter_map(|e| e.package.clone())
            .collect()
    } else {
        Vec::new()
    };
    Plan { apps, start_system: system_offered && !system_busy }
}

/// Whether the catalogue's system release is newer than the running one.
/// A running version that is not `major.minor.patch` (a developer build's
/// timestamp) never is: such an image updates only by hand.
pub fn system_is_newer(catalogue: &str, running: Option<&str>) -> bool {
    match (parse_version(catalogue), running.and_then(parse_version)) {
        (Some(offered), Some(running)) => offered > running,
        _ => false,
    }
}

/// The notification for updated apps (by name): `(summary, body)`.
pub fn notification(names: &[String]) -> Option<(String, String)> {
    match names {
        [] => None,
        [one] => Some((
            fl!("app-updated", app = one.clone()),
            fl!("app-updated-body", app = one.clone()),
        )),
        [first @ .., last] => Some((
            fl!("apps-updated", count = names.len()),
            fl!("apps-updated-body", apps = first.join(", "), last = last.clone()),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reached_repository_waits_the_interval_and_failures_back_off() {
        assert_eq!(next_delay(Outcome::Reached), INTERVAL);
        assert_eq!(next_delay(Outcome::Failed(1)), RETRY);
        assert_eq!(next_delay(Outcome::Failed(2)), RETRY * 2);
        assert_eq!(next_delay(Outcome::Failed(3)), RETRY * 4);
        assert_eq!(next_delay(Outcome::Failed(6)), INTERVAL, "capped");
        assert_eq!(next_delay(Outcome::Failed(u32::MAX)), INTERVAL);
        assert_eq!(next_delay(Outcome::Failed(0)), RETRY);
    }

    #[test]
    fn a_check_takes_the_accounts_updates_and_an_idle_offered_system() {
        let entry = |p: &str, u: Option<bool>| fapps::CatalogEntry {
            package: Some(p.into()),
            update_available: u,
            ..Default::default()
        };
        let entries = [
            entry("a", Some(true)),
            entry("b", Some(false)),
            entry("c", None),
            entry("d", Some(true)),
        ];
        assert_eq!(
            plan(&entries, true, false, false),
            Plan { apps: vec!["a".into(), "d".into()], start_system: false }
        );
        assert_eq!(
            plan(&entries, false, false, false).apps,
            Vec::<String>::new(),
            "nobody logged in"
        );
        assert!(plan(&[], false, true, false).start_system, "the system needs no account");
        assert!(!plan(&[], true, true, true).start_system, "one is running or waiting");
        assert!(!plan(&[], true, false, false).start_system, "none offered");
    }

    #[test]
    fn the_system_updates_only_to_a_newer_release_of_a_release_build() {
        assert!(system_is_newer("0.2.0", Some("0.1.9")));
        assert!(system_is_newer("1.0.0", Some("0.9.0")));
        assert!(!system_is_newer("0.1.0", Some("0.1.0")), "the running release");
        assert!(!system_is_newer("0.1.0", Some("0.2.0")), "never a downgrade");
        assert!(!system_is_newer("0.2.0", Some("2026-09-20T09:20:47+00:00")), "a developer build");
        assert!(!system_is_newer("0.2.0", None), "unknown");
        assert!(!system_is_newer("latest", Some("0.1.0")), "not a version");
    }

    #[test]
    fn the_notification_names_the_apps() {
        let notification = |names: &[String]| {
            let plain = |s: String| camellia_l10n::plain(&s);
            notification(names).map(|(summary, body)| (plain(summary), plain(body)))
        };
        assert_eq!(notification(&[]), None);
        assert_eq!(
            notification(&["Sample".into()]),
            Some((
                "Sample was updated".into(),
                "Sample opens in its new version next time.".into()
            ))
        );
        assert_eq!(
            notification(&["Files".into(), "Play".into(), "Sample".into()]),
            Some((
                "3 apps were updated".into(),
                "Files, Play and Sample. They open in their new version next time.".into()
            ))
        );
    }
}
