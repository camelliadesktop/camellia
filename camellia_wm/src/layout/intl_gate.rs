// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G8a: when the shell fleet starts for the interface language
//! (g8_n0_intl_design.md §5.3, §5.4).
//!
//! A libcosmic process takes its language from the profile once, before
//! `main`; so the shell fleet must start *after* the profile carries the
//! language it should show, and start again when that language changes.
//! The gate's key is the profile's **interface languages** alone: a time
//! zone or hour-cycle change never relaunches anything.
//!
//! - **Boot** ([`boot_ready`]): the first launch -- the greeter's too --
//!   waits until the profile holds what `camellia_settings` will write, or
//!   2 s ([`WAIT_MS`]).
//! - **Account change** (U4's relaunch): waits for the new account's
//!   languages. The first configuration after the change carries them; if
//!   the profile already matches (two accounts, one language: setui sends no
//!   `OnChange`) the fleet relaunches at once, else on the matching profile,
//!   else after [`WAIT_MS`]. The settings service follows the accounts
//!   daemon on its own, so its configuration (and the profile) can beat the
//!   change here: a configuration that arrived within [`WAIT_MS`] before it
//!   counts, and a profile that already matches it relaunches at once.
//! - **Otherwise** a profile whose languages differ from the running
//!   fleet's relaunches it once.
//!
//! Pure: the caller feeds profiles, configurations, account changes and the
//! deadline, and relaunches on [`Decision::Relaunch`].

use serde::Deserialize;

/// How long a launch waits for the profile before going ahead.
pub const WAIT_MS: u64 = 2000;

/// A list of interface languages, canonical, without extensions.
pub type Key = Vec<String>;

/// The `intl` keys the gate reads from the configuration (the settings
/// service's section; the WM ignores the rest).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Section {
    pub languages: Vec<String>,
    pub login_language: String,
}

#[derive(Deserialize, Default)]
struct Doc {
    #[serde(default)]
    intl: Section,
}

/// The `intl` section of a configuration document; the defaults (no
/// languages, no login language) if there is none or it does not parse.
pub fn section(config: &str) -> Section {
    ron::from_str::<Doc>(config).map(|d| d.intl).unwrap_or_default()
}

/// One tag's language part, in BCP-47's canonical case: everything from
/// the first singleton (`-u-`, `-x-`, ...) on is dropped.
pub fn canonical_language(tag: &str) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, sub) in tag.split(['-', '_']).enumerate() {
        if sub.is_empty() || !sub.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        if sub.len() == 1 {
            break;
        }
        out.push(match (i, sub.len()) {
            (0, _) => sub.to_ascii_lowercase(),
            (_, 4) if sub.bytes().all(|b| b.is_ascii_alphabetic()) => {
                let mut s = sub.to_ascii_lowercase();
                s[..1].make_ascii_uppercase();
                s
            }
            (_, 2) => sub.to_ascii_uppercase(),
            _ => sub.to_ascii_lowercase(),
        });
    }
    (!out.is_empty() && out[0] != "und").then(|| out.join("-"))
}

/// The key of a profile's locales (`en-US-x-fxdef`, `el-u-ca-...`).
pub fn key_of(locales: &[String]) -> Key {
    let mut key = Key::new();
    for tag in locales.iter().filter_map(|t| canonical_language(t)) {
        if !key.contains(&tag) {
            key.push(tag);
        }
    }
    key
}

/// The key `camellia_settings` writes for this section (its `desired`):
/// the account's languages, or the login language.
pub fn expected(section: &Section, logged_in: bool) -> Key {
    let mut key = if logged_in { key_of(&section.languages) } else { Key::new() };
    key.truncate(10);
    if key.is_empty() {
        key.push(canonical_language(&section.login_language).unwrap_or_else(|| "en-US".into()));
    }
    key
}

/// Boot: whether the profile already holds what the settings service will
/// write. The WM does not yet know whether anyone is logged in (an H7
/// restart), so either answer will do.
pub fn boot_ready(profile: &Key, section: &Section) -> bool {
    *profile == expected(section, false) || *profile == expected(section, true)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The profile already held the new account's languages.
    SameLanguage,
    /// The profile moved to the new account's languages.
    Profile,
    /// The profile's languages changed with no account change.
    Changed,
    /// Nothing matched within [`WAIT_MS`].
    Timeout,
    /// There is no profile to wait for (no `PropertyProvider`).
    NoProfile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Wait,
    Relaunch(Reason),
}

/// An account change waiting for its languages.
#[derive(Clone, Copy, Debug)]
struct Pending {
    since_ms: u64,
    /// A configuration arrived after the change: the section is the new
    /// account's.
    config_seen: bool,
}

#[derive(Debug, Default)]
pub struct IntlGate {
    /// The languages the running fleet started with.
    running: Option<Key>,
    /// The profile's, as last reported.
    profile: Option<Key>,
    section: Section,
    /// When `section` arrived.
    config_ms: Option<u64>,
    logged_in: bool,
    pending: Option<Pending>,
}

impl IntlGate {
    pub fn profile(&self) -> Option<&Key> {
        self.profile.as_ref()
    }

    pub fn running(&self) -> Option<&Key> {
        self.running.as_ref()
    }

    pub fn section(&self) -> &Section {
        &self.section
    }

    /// The fleet was (re)launched: it runs the profile's languages.
    pub fn launched(&mut self) {
        self.running = self.profile.clone();
        self.pending = None;
    }

    fn relaunch(&mut self, reason: Reason) -> Decision {
        self.pending = None;
        Decision::Relaunch(reason)
    }

    /// A new configuration document's section.
    pub fn on_config(&mut self, section: Section, now_ms: u64) -> Decision {
        self.section = section;
        self.config_ms = Some(now_ms);
        let Some(pending) = self.pending.as_mut() else { return Decision::Wait };
        pending.config_seen = true;
        if self.profile.as_ref() == Some(&expected(&self.section, self.logged_in)) {
            return self.relaunch(Reason::SameLanguage);
        }
        Decision::Wait
    }

    /// The profile's locales (at start and on every `OnChange`).
    pub fn on_profile(&mut self, key: Key) -> Decision {
        let moved = self.running.as_ref() != Some(&key);
        self.profile = Some(key);
        match self.pending {
            Some(p) => {
                let matches = p.config_seen
                    && self.profile.as_ref() == Some(&expected(&self.section, self.logged_in));
                if matches || moved { self.relaunch(Reason::Profile) } else { Decision::Wait }
            }
            None if moved && self.running.is_some() => self.relaunch(Reason::Changed),
            None => Decision::Wait,
        }
    }

    /// U4: the logged-in account changed (login, logout, a switch). The
    /// caller asks for [`IntlGate::on_deadline`] after [`WAIT_MS`].
    pub fn on_account_changed(&mut self, logged_in: bool, now_ms: u64) -> Decision {
        self.logged_in = logged_in;
        if self.profile.is_none() {
            return self.relaunch(Reason::NoProfile);
        }
        // The settings service may have switched first: its configuration
        // is recent and the profile already holds what it writes.
        let recent = self.config_ms.is_some_and(|t| now_ms.saturating_sub(t) < WAIT_MS);
        if recent && self.profile.as_ref() == Some(&expected(&self.section, logged_in)) {
            return self.relaunch(Reason::SameLanguage);
        }
        self.pending = Some(Pending { since_ms: now_ms, config_seen: false });
        Decision::Wait
    }

    pub fn on_deadline(&mut self, now_ms: u64) -> Decision {
        match self.pending {
            Some(p) if now_ms.saturating_sub(p.since_ms) >= WAIT_MS => {
                self.relaunch(Reason::Timeout)
            }
            _ => Decision::Wait,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(tags: &[&str]) -> Key {
        tags.iter().map(|t| t.to_string()).collect()
    }

    fn sec(languages: &[&str], login: &str) -> Section {
        Section { languages: k(languages), login_language: login.into() }
    }

    /// A gate whose fleet runs `running`, with `section` in force.
    /// Well after the configuration [`running`] gave, so it is not recent.
    const T: u64 = 10 * WAIT_MS;

    fn running(running: &[&str], section: Section, logged_in: bool) -> IntlGate {
        let mut g = IntlGate { logged_in, ..IntlGate::default() };
        assert_eq!(g.on_config(section, 0), Decision::Wait);
        assert_eq!(g.on_profile(k(running)), Decision::Wait);
        g.launched();
        g
    }

    #[test]
    fn keys_are_languages_alone() {
        let profile = [
            "en-US-x-fxdef".to_string(),
            "el-u-ca-gregory-fw-mon-hc-h23-tz-grath".to_string(),
            "EL".to_string(),
        ];
        assert_eq!(key_of(&profile), k(&["en-US", "el"]));
        assert_eq!(canonical_language("sr-latn-rs").as_deref(), Some("sr-Latn-RS"));
        assert_eq!(canonical_language("es-419").as_deref(), Some("es-419"));
        assert_eq!(canonical_language("en_gb").as_deref(), Some("en-GB"));
        assert_eq!(canonical_language("und"), None);
        assert_eq!(canonical_language("bad tag"), None);
    }

    #[test]
    fn expected_is_the_settings_services_choice() {
        let s = sec(&["EL", "en-us"], "de");
        assert_eq!(expected(&s, true), k(&["el", "en-US"]));
        assert_eq!(expected(&s, false), k(&["de"]));
        assert_eq!(expected(&sec(&[], "de"), true), k(&["de"]));
        assert_eq!(expected(&Section::default(), false), k(&["en-US"]));
    }

    #[test]
    fn the_section_is_read_from_the_whole_document() {
        let doc = "#![enable(implicit_some)]\n(scale: (factor: 1.35), intl: (languages: [\"el\"], \
                   hour_cycle: \"h23\", time_zone: \"UTC\", login_language: \"en-GB\"))";
        assert_eq!(section(doc), sec(&["el"], "en-GB"));
        assert_eq!(section("(scale: (factor: 1.0))"), Section::default());
    }

    #[test]
    fn boot_waits_for_the_settings_services_value() {
        let s = sec(&[], "en-US");
        assert!(boot_ready(&k(&["en-US"]), &s));
        // A power loss left a Greek user's languages in setui.
        assert!(!boot_ready(&k(&["el"]), &s));
        // An H7 restart while that user is logged in.
        assert!(boot_ready(&k(&["el"]), &sec(&["el"], "en-US")));
    }

    #[test]
    fn a_zone_or_hour_cycle_change_never_relaunches() {
        let mut g = running(&["en-US"], sec(&[], "en-US"), false);
        // OnChange for a zone: the same languages.
        assert_eq!(g.on_profile(k(&["en-US"])), Decision::Wait);
        assert_eq!(g.on_config(sec(&[], "en-US"), T + 1), Decision::Wait);
    }

    #[test]
    fn a_language_change_relaunches_once() {
        let mut g = running(&["en-US"], sec(&[], "en-US"), true);
        assert_eq!(g.on_config(sec(&["el"], "en-US"), T + 1), Decision::Wait);
        assert_eq!(g.on_profile(k(&["el"])), Decision::Relaunch(Reason::Changed));
        g.launched();
        assert_eq!(g.on_profile(k(&["el"])), Decision::Wait);
        assert_eq!(g.running(), Some(&k(&["el"])));
    }

    #[test]
    fn login_in_another_language_waits_for_its_profile() {
        let mut g = running(&["en-US"], sec(&[], "en-US"), false);
        assert_eq!(g.on_account_changed(true, T), Decision::Wait);
        // The account's layer arrives: Greek, the profile not yet.
        assert_eq!(g.on_config(sec(&["el"], "en-US"), T + 1), Decision::Wait);
        assert_eq!(g.on_deadline(T + 500), Decision::Wait);
        assert_eq!(g.on_profile(k(&["el"])), Decision::Relaunch(Reason::Profile));
        g.launched();
        // Once: the deadline that was armed finds nothing pending.
        assert_eq!(g.on_deadline(T + WAIT_MS + 1), Decision::Wait);
    }

    #[test]
    fn login_in_the_same_language_relaunches_at_once() {
        let mut g = running(&["en-US"], sec(&[], "en-US"), false);
        assert_eq!(g.on_account_changed(true, T), Decision::Wait);
        assert_eq!(g.on_config(sec(&[], "en-US"), T + 1), Decision::Relaunch(Reason::SameLanguage));
    }

    #[test]
    fn an_account_change_before_its_configuration_does_not_relaunch_early() {
        // The profile still holds the login language, and the configuration
        // in hand is the logged-out one: nothing proves the account's yet.
        let mut g = running(&["en-US"], sec(&[], "en-US"), false);
        assert_eq!(g.on_account_changed(true, T), Decision::Wait);
        assert_eq!(g.on_profile(k(&["en-US"])), Decision::Wait);
    }

    #[test]
    fn the_profile_moving_first_still_relaunches() {
        let mut g = running(&["en-US"], sec(&[], "en-US"), false);
        assert_eq!(g.on_account_changed(true, T), Decision::Wait);
        assert_eq!(g.on_profile(k(&["el"])), Decision::Relaunch(Reason::Profile));
    }

    #[test]
    fn logout_goes_back_to_the_login_language() {
        let mut g = running(&["el"], sec(&["el"], "en-US"), true);
        assert_eq!(g.on_account_changed(false, T), Decision::Wait);
        assert_eq!(g.on_config(sec(&[], "en-US"), T + 1), Decision::Wait);
        assert_eq!(g.on_profile(k(&["en-US"])), Decision::Relaunch(Reason::Profile));
    }

    #[test]
    fn nothing_matching_times_out() {
        let mut g = running(&["en-US"], sec(&[], "en-US"), false);
        assert_eq!(g.on_account_changed(true, T), Decision::Wait);
        assert_eq!(g.on_deadline(T + WAIT_MS - 1), Decision::Wait);
        assert_eq!(g.on_deadline(T + WAIT_MS), Decision::Relaunch(Reason::Timeout));
    }

    #[test]
    fn without_a_profile_an_account_change_relaunches_at_once() {
        let mut g = IntlGate::default();
        g.launched();
        assert_eq!(g.on_account_changed(true, 0), Decision::Relaunch(Reason::NoProfile));
    }

    #[test]
    fn a_configuration_that_beat_the_change_counts() {
        // The settings service switched first: the account's configuration
        // (same language) is already here when the change arrives.
        let mut g = running(&["en-US"], sec(&[], "en-US"), false);
        assert_eq!(g.on_config(sec(&[], "en-US"), T), Decision::Wait);
        assert_eq!(g.on_account_changed(true, T + 5), Decision::Relaunch(Reason::SameLanguage));
    }

    #[test]
    fn a_profile_that_beat_the_change_does_not_wait() {
        // Configuration and profile both beat the change: the profile
        // relaunches the fleet, and the change relaunches it again at once
        // (for the account's own state), never after a timeout.
        let mut g = running(&["en-US"], sec(&[], "en-US"), false);
        assert_eq!(g.on_config(sec(&["el"], "en-US"), T), Decision::Wait);
        assert_eq!(g.on_profile(k(&["el"])), Decision::Relaunch(Reason::Changed));
        g.launched();
        assert_eq!(g.on_account_changed(true, T + 5), Decision::Relaunch(Reason::SameLanguage));
    }

    #[test]
    fn an_old_configuration_does_not_count() {
        let mut g = running(&["en-US"], sec(&[], "en-US"), false);
        assert_eq!(g.on_account_changed(true, T), Decision::Wait);
    }
}
