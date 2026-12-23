// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! What every client of `camellia_accounts` needs (R1).
//!
//! - [`account_of`] / [`is_admin`]: what a `SessionStatus` says about who is
//!   logged in. An account is logged in while its session is `ACTIVE` *or*
//!   `LOCKED`: a lock hides the session, it does not end it.
//! - [`AccountWatch`]: `SessionObserver`'s hanging get, reduced to the changes
//!   that matter to per-user state -- login, logout, another account -- and
//!   not lock or unlock.
//! - [`bind_user_state`] / [`unbind_user_state`]: the component's own
//!   directory on the logged-in account's volume, opened through
//!   `camellia.accounts.UserState` and bound into the namespace, so the
//!   caller's file code is plain `std::fs`. A protocol, not a routed
//!   directory: a routed directory is opened once per client and cached, and
//!   dies at the first logout (u6_per_user_state.md §7).
//! - [`volume_name`] / [`VOLUME_PREFIX`]: an account's Fxfs volume name
//!   (the daemon creates it; M1's System Monitor finds it in Fxfs's Inspect).

camellia_l10n::catalogue!();

use anyhow::{Context, Error, anyhow};
use camellia_l10n::fl;
use fidl_camellia_accounts as fa;

/// Every account volume's name starts with this; the accounts daemon never
/// creates, mounts or removes anything else, so `blob`, `data` and
/// `unencrypted` are out of its reach.
pub const VOLUME_PREFIX: &str = "camellia-user-";

/// The Fxfs volume of account `account_id`.
pub fn volume_name(account_id: &str) -> String {
    format!("{VOLUME_PREFIX}{account_id}")
}

/// The account a session status names: its id while the session is
/// `ACTIVE` or `LOCKED`, `None` while nobody is logged in.
pub fn account_of(status: &fa::SessionStatus) -> Option<String> {
    match status.state {
        Some(fa::SessionState::Active | fa::SessionState::Locked) => {
            status.account.as_ref().and_then(|a| a.id.clone())
        }
        _ => None,
    }
}

/// Whether the logged-in account is an admin. `false` with nobody logged in.
pub fn is_admin(status: &fa::SessionStatus) -> bool {
    account_of(status).is_some()
        && status.account.as_ref().and_then(|a| a.role) == Some(fa::Role::Admin)
}

/// The accounts daemon's refusals in words -- the one table the greeter and
/// Settings both show (R3), and so the one place Epic N translates.
/// `THROTTLED` says nothing of the wait: the greeter adds a countdown from
/// `Greeter.GetAttempts`.
pub fn error_text(error: fa::AccountError) -> String {
    use fa::AccountError as E;
    match error {
        E::WrongCredential => fl!("wrong-passphrase"),
        E::Throttled => fl!("too-many-attempts"),
        E::PassphraseTooShort => fl!("passphrase-too-short"),
        E::PassphraseInvalid => fl!("passphrase-invalid"),
        E::PassphraseGuessable => fl!("passphrase-guessable"),
        E::InvalidName => fl!("enter-a-name"),
        E::VolumeFailed => fl!("storage-failed"),
        E::NoSuchAccount => fl!("no-such-account"),
        E::NotPermitted => fl!("not-permitted"),
        E::BadState => fl!("account-in-use"),
        E::TooManyAccounts => fl!("too-many-accounts"),
        _ => fl!("something-wrong"),
    }
}

/// U7: an account's picture until it can choose one -- its initials on a
/// colour: `(initials, [r, g, b] in 0..1)`. Up to two initials (the first
/// and last words of the name; one for a single word), upper-cased; the
/// colour's hue from the id, so two people of the same name differ and a
/// rename keeps it, at a saturation and lightness white initials read on.
pub fn avatar(display_name: &str, id: &str) -> (String, [f32; 3]) {
    let words: Vec<&str> = display_name.split_whitespace().collect();
    let first = |w: &str| w.chars().next().map(|c| c.to_uppercase().collect::<String>());
    let initials = match words.as_slice() {
        [] => String::new(),
        [only] => first(only).unwrap_or_default(),
        [head, .., tail] => first(head).unwrap_or_default() + &first(tail).unwrap_or_default(),
    };
    // FNV-1a: stable across runs and builds, unlike the std hasher.
    let hash =
        id.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    (initials, hsl((hash % 360) as f32, 0.45, 0.42))
}

/// HSL (hue in degrees, saturation and lightness 0..1) to RGB in 0..1.
fn hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m]
}

/// Who is logged in, as far as per-user state cares: the account and its
/// role. A role change is a change (what the account may write changes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub admin: bool,
}

impl Account {
    pub fn of(status: &fa::SessionStatus) -> Option<Self> {
        Some(Account { id: account_of(status)?, admin: is_admin(status) })
    }
}

/// `SessionObserver`, reduced to changes of [`Account`].
pub struct AccountWatch {
    observer: fa::SessionObserverProxy,
    current: Option<Option<Account>>,
}

impl AccountWatch {
    /// Connects to `camellia.accounts.SessionObserver`. A component that may
    /// run without accounts (a test realm) routes it optionally; the first
    /// [`AccountWatch::next`] then ends the watch.
    pub fn connect() -> Result<Self, Error> {
        let observer =
            fuchsia_component::client::connect_to_protocol::<fa::SessionObserverMarker>()
                .context("camellia.accounts.SessionObserver")?;
        Ok(AccountWatch { observer, current: None })
    }

    /// The next account: the first report at once, then only a change of
    /// account (never a lock or an unlock). `None` when the observer has
    /// closed -- no accounts daemon, or it went away.
    pub async fn next(&mut self) -> Option<Option<Account>> {
        loop {
            let status = match self.observer.watch_state().await {
                Ok(status) => status,
                Err(e) => {
                    log::info!("SessionObserver closed ({e})");
                    return None;
                }
            };
            let account = Account::of(&status);
            if changed(&mut self.current, account.clone()) {
                return Some(account);
            }
        }
    }
}

/// Records `account` and says whether it differs from the last one (the
/// first report always does).
fn changed(current: &mut Option<Option<Account>>, account: Option<Account>) -> bool {
    if current.as_ref() == Some(&account) {
        return false;
    }
    *current = Some(account);
    true
}

/// Binds the logged-in account's directory for this component at `path`,
/// replacing whatever was there. Synchronous, with a deadline: callers read
/// and write it with synchronous file I/O on their own thread straight after,
/// and an open left to a task would never be sent. `BAD_STATE` (an error)
/// while nobody is logged in.
pub fn bind_user_state(path: &str) -> Result<(), Error> {
    unbind_user_state(path);
    let state = fuchsia_component::client::connect_to_protocol_sync::<fa::UserStateMarker>()
        .context("camellia.accounts.UserState")?;
    let (client, server) = fidl::endpoints::create_endpoints::<fidl_fuchsia_io::DirectoryMarker>();
    state
        .open(server, zx::MonotonicInstant::after(zx::MonotonicDuration::from_seconds(5)))
        .context("UserState.Open")?
        .map_err(|e| anyhow!("UserState.Open: {e:?}"))?;
    fdio::Namespace::installed()?.bind(path, client)?;
    Ok(())
}

/// Removes the binding at `path`, if any.
pub fn unbind_user_state(path: &str) {
    if let Ok(ns) = fdio::Namespace::installed() {
        let _ = ns.unbind(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: fa::SessionState, id: &str, role: fa::Role) -> fa::SessionStatus {
        fa::SessionStatus {
            state: Some(state),
            account: Some(fa::AccountInfo {
                id: Some(id.into()),
                display_name: None,
                role: Some(role),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn locked_is_still_logged_in() {
        let active = status(fa::SessionState::Active, "a", fa::Role::Admin);
        let locked = status(fa::SessionState::Locked, "a", fa::Role::Admin);
        assert_eq!(account_of(&active), Some("a".into()));
        assert_eq!(account_of(&locked), Some("a".into()));
        assert!(is_admin(&locked));
    }

    #[test]
    fn logged_out_is_nobody_whatever_the_status_carries() {
        let out = status(fa::SessionState::LoggedOut, "a", fa::Role::Admin);
        assert_eq!(account_of(&out), None);
        assert!(!is_admin(&out), "nobody is an admin while logged out");
        assert_eq!(account_of(&fa::SessionStatus::default()), None);
    }

    #[test]
    fn a_standard_account_is_not_an_admin() {
        assert!(!is_admin(&status(fa::SessionState::Active, "b", fa::Role::Standard)));
    }

    #[test]
    fn lock_and_unlock_are_not_changes() {
        let mut current = None;
        let a = Account::of(&status(fa::SessionState::Active, "a", fa::Role::Admin));
        assert!(changed(&mut current, a.clone()), "the first report");
        let locked = Account::of(&status(fa::SessionState::Locked, "a", fa::Role::Admin));
        assert!(!changed(&mut current, locked), "a lock");
        assert!(!changed(&mut current, a), "an unlock");
        assert!(changed(&mut current, None), "a logout");
        assert!(!changed(&mut current, None));
        let b = Account::of(&status(fa::SessionState::Active, "b", fa::Role::Standard));
        assert!(changed(&mut current, b), "another account");
    }

    #[test]
    fn initials_are_the_first_and_last_words() {
        assert_eq!(avatar("Anna", "a").0, "A");
        assert_eq!(avatar("anna maria lopez", "a").0, "AL");
        assert_eq!(avatar("  Ζωή  Παππά ", "a").0, "ΖΠ");
        assert_eq!(avatar("", "a").0, "");
    }

    #[test]
    fn the_colour_follows_the_id_not_the_name() {
        assert_eq!(avatar("Anna", "id-1").1, avatar("Bob", "id-1").1, "a rename keeps it");
        assert_ne!(avatar("Anna", "id-1").1, avatar("Anna", "id-2").1, "two Annas differ");
        let [r, g, b] = avatar("Anna", "id-1").1;
        assert!([r, g, b].iter().all(|c| (0.0..=1.0).contains(c)));
    }

    #[test]
    fn hsl_hits_the_primaries() {
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
        assert!(close(hsl(0.0, 1.0, 0.5), [1.0, 0.0, 0.0]));
        assert!(close(hsl(120.0, 1.0, 0.5), [0.0, 1.0, 0.0]));
        assert!(close(hsl(240.0, 1.0, 0.5), [0.0, 0.0, 1.0]));
        assert!(close(hsl(42.0, 0.0, 0.25), [0.25, 0.25, 0.25]), "no saturation is grey");
    }

    #[test]
    fn every_refusal_has_words_and_none_is_left_generic_by_accident() {
        use fa::AccountError as E;
        for e in [
            E::WrongCredential,
            E::Throttled,
            E::PassphraseTooShort,
            E::PassphraseInvalid,
            E::PassphraseGuessable,
            E::InvalidName,
            E::VolumeFailed,
            E::NoSuchAccount,
            E::NotPermitted,
            E::BadState,
            E::TooManyAccounts,
        ] {
            assert_ne!(error_text(e), error_text(E::Internal), "{e:?} has its own words");
        }
    }
}
