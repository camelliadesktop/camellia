// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Which screen the greeter shows, and the words it uses
//! (u5_greeter_lock.md §3.2). Pure, so every transition is tested off-device.

use camellia_l10n::fl;
use fidl_camellia_accounts::AccountError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub name: String,
}

/// The session as the accounts daemon reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Session {
    /// No report yet.
    Unknown,
    LoggedOut,
    Active,
    Locked(Account),
}

#[derive(Clone, PartialEq, Eq)]
pub enum Screen {
    /// Nothing to show: the session is active (the window manager has
    /// hidden the greeter), or not known yet.
    Hidden,
    /// No accounts: create the administrator.
    Setup,
    /// A new recovery key, shown once; then `id` logs in.
    RecoveryKey {
        key: String,
        id: String,
    },
    /// Several accounts: pick one.
    Users,
    Passphrase(Account),
    /// Forgotten passphrase: the recovery key and a new passphrase.
    Recover(Account),
    /// U7: an account an admin added, at its first login: its own
    /// passphrase in place of the admin's temporary one.
    FirstPassphrase(Account),
    Unlock(Account),
}

impl std::fmt::Debug for Screen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Hidden => f.write_str("Hidden"),
            Self::Setup => f.write_str("Setup"),
            Self::RecoveryKey { id, .. } => {
                f.debug_struct("RecoveryKey").field("id", id).field("key", &"<redacted>").finish()
            }
            Self::Users => f.write_str("Users"),
            Self::Passphrase(a) => f.debug_tuple("Passphrase").field(a).finish(),
            Self::Recover(a) => f.debug_tuple("Recover").field(a).finish(),
            Self::FirstPassphrase(a) => f.debug_tuple("FirstPassphrase").field(a).finish(),
            Self::Unlock(a) => f.debug_tuple("Unlock").field(a).finish(),
        }
    }
}

/// Whose name a new passphrase is checked against: the policy refuses a
/// passphrase that contains the account's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyName {
    /// No new passphrase on this screen.
    None,
    /// The name being typed (setup).
    Typed,
    /// The screen's account.
    Account,
}

/// DEBT1: a screen's facts as a form, in one place. Every handler that
/// treats screens alike (focus, policy check, Enter, following the session)
/// reads them here instead of matching on the screen itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Form {
    /// The focus id of the field that takes the focus. One id per screen:
    /// the iced fork carries widget state across views by id, so a shared
    /// id would hand a plain input's state to a secure one and panic.
    pub first_field: &'static str,
    /// The confirmation field's id, on a form that sets a new passphrase;
    /// Enter moves there while it is empty.
    pub again_field: Option<&'static str>,
    /// Whose name the new passphrase is checked against.
    pub policy_name: PolicyName,
    /// The form stays put while its request is in flight: creating the
    /// first account changes the account list before the reply arrives.
    pub holds_while_busy: bool,
}

impl Screen {
    pub fn form(&self) -> Form {
        let (first_field, again_field, policy_name, holds_while_busy) = match self {
            Screen::Setup => (
                "camellia-greeter-setup",
                Some("camellia-greeter-setup-again"),
                PolicyName::Typed,
                true,
            ),
            Screen::Recover(_) => (
                "camellia-greeter-recover",
                Some("camellia-greeter-recover-again"),
                PolicyName::Account,
                true,
            ),
            Screen::FirstPassphrase(_) => (
                "camellia-greeter-first-passphrase",
                Some("camellia-greeter-first-passphrase-again"),
                PolicyName::Account,
                true,
            ),
            Screen::Passphrase(_) => ("camellia-greeter-passphrase", None, PolicyName::None, false),
            Screen::Unlock(_) => ("camellia-greeter-unlock", None, PolicyName::None, false),
            Screen::Hidden | Screen::RecoveryKey { .. } | Screen::Users => {
                ("camellia-greeter-none", None, PolicyName::None, false)
            }
        };
        Form { first_field, again_field, policy_name, holds_while_busy }
    }

    /// The account the screen is about, if any.
    pub fn account(&self) -> Option<&Account> {
        match self {
            Screen::Passphrase(a)
            | Screen::Recover(a)
            | Screen::FirstPassphrase(a)
            | Screen::Unlock(a) => Some(a),
            Screen::Hidden | Screen::Setup | Screen::RecoveryKey { .. } | Screen::Users => None,
        }
    }
}

/// The screen for `session` and `accounts`, keeping `current` where it is
/// still meaningful (a half-typed form, a recovery key not yet confirmed).
pub fn next(session: &Session, accounts: &[Account], current: &Screen) -> Screen {
    match session {
        Session::Unknown | Session::Active => Screen::Hidden,
        Session::Locked(account) => Screen::Unlock(account.clone()),
        Session::LoggedOut => {
            let known = |a: &Account| accounts.iter().any(|b| b.id == a.id);
            match current {
                // Never lose a key the user has not confirmed saving.
                Screen::RecoveryKey { .. } => current.clone(),
                Screen::Passphrase(a) | Screen::Recover(a) | Screen::FirstPassphrase(a)
                    if known(a) =>
                {
                    current.clone()
                }
                Screen::Users if accounts.len() > 1 => current.clone(),
                _ => match accounts {
                    [] => Screen::Setup,
                    [only] => Screen::Passphrase(only.clone()),
                    _ => Screen::Users,
                },
            }
        }
    }
}

/// F7: whether `screen` offers Restart and Shut Down. Only while nobody is
/// logged in: never on the lock screen (a running session's, f7 §2.3), and
/// never over a recovery key not yet confirmed saved.
pub fn shows_power(screen: &Screen) -> bool {
    match screen {
        Screen::Setup
        | Screen::Users
        | Screen::Passphrase(_)
        | Screen::Recover(_)
        | Screen::FirstPassphrase(_) => true,
        Screen::Hidden | Screen::RecoveryKey { .. } | Screen::Unlock(_) => false,
    }
}

/// Whether a form's Continue is enabled: everything its submit needs is
/// there -- a name (setup), a recovery key (recovery), and a new
/// passphrase the policy accepted, typed the same twice. The button and
/// Enter apply this one rule.
pub fn can_continue(
    screen: &Screen,
    name: &str,
    recovery: &str,
    first: &str,
    second: &str,
    policy_ok: bool,
) -> bool {
    let passphrase = can_set(first, second, policy_ok);
    match screen {
        Screen::Setup => !name.trim().is_empty() && passphrase,
        Screen::Recover(_) => !recovery.trim().is_empty() && passphrase,
        Screen::FirstPassphrase(_) => passphrase,
        _ => false,
    }
}

/// Whether a new passphrase may be submitted: typed twice, the same, and
/// accepted by the policy check.
pub fn can_set(first: &str, second: &str, policy_ok: bool) -> bool {
    !first.is_empty() && first == second && policy_ok
}

/// What to say about a failed call: the shared table
/// (`camellia_session_client::error_text`).
pub fn message(error: AccountError) -> String {
    camellia_session_client::error_text(error)
}

/// "Try again in 30 seconds" / "in 2 minutes".
pub fn wait_text(seconds: u64) -> String {
    if seconds <= 60 {
        fl!("wait-seconds", count = seconds)
    } else {
        fl!("wait-minutes", count = seconds.div_ceil(60))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(id: &str) -> Account {
        Account { id: id.into(), name: format!("User {id}") }
    }

    #[test]
    fn the_session_picks_the_screen() {
        assert_eq!(next(&Session::Unknown, &[], &Screen::Setup), Screen::Hidden);
        assert_eq!(next(&Session::Active, &[a("1")], &Screen::Passphrase(a("1"))), Screen::Hidden);
        assert_eq!(
            next(&Session::Locked(a("1")), &[a("1")], &Screen::Hidden),
            Screen::Unlock(a("1"))
        );
        assert_eq!(next(&Session::LoggedOut, &[], &Screen::Hidden), Screen::Setup);
        assert_eq!(
            next(&Session::LoggedOut, &[a("1")], &Screen::Hidden),
            Screen::Passphrase(a("1"))
        );
        assert_eq!(next(&Session::LoggedOut, &[a("1"), a("2")], &Screen::Hidden), Screen::Users);
    }

    #[test]
    fn a_form_in_progress_is_kept() {
        let both = [a("1"), a("2")];
        assert_eq!(
            next(&Session::LoggedOut, &both, &Screen::Passphrase(a("2"))),
            Screen::Passphrase(a("2"))
        );
        assert_eq!(
            next(&Session::LoggedOut, &both, &Screen::Recover(a("1"))),
            Screen::Recover(a("1"))
        );
        // U7: and the first-passphrase form.
        assert_eq!(
            next(&Session::LoggedOut, &both, &Screen::FirstPassphrase(a("2"))),
            Screen::FirstPassphrase(a("2"))
        );
        // The account went: back to the list.
        assert_eq!(
            next(&Session::LoggedOut, &[a("1"), a("3")], &Screen::Passphrase(a("2"))),
            Screen::Users
        );
    }

    #[test]
    fn a_recovery_key_is_never_dropped_before_it_is_confirmed() {
        let key = Screen::RecoveryKey { key: "ABCD".into(), id: "1".into() };
        assert_eq!(next(&Session::LoggedOut, &[a("1")], &key), key);
        // ... but a login (the confirmation's result) moves on.
        assert_eq!(next(&Session::Active, &[a("1")], &key), Screen::Hidden);
    }

    #[test]
    fn a_new_passphrase_needs_both_fields_and_the_policy() {
        assert!(can_set("correct horse battery", "correct horse battery", true));
        assert!(!can_set("correct horse battery", "correct horse batterz", true));
        assert!(!can_set("correct horse battery", "correct horse battery", false));
        assert!(!can_set("", "", true));
    }

    /// Continue is enabled only when the form can be submitted: a weak or
    /// unchecked passphrase, a mismatch, or a missing name or recovery key
    /// leaves it disabled.
    #[test]
    fn continue_needs_a_complete_form() {
        const GOOD: &str = "correct horse battery";
        let setup = Screen::Setup;
        assert!(can_continue(&setup, "Anna", "", GOOD, GOOD, true));
        assert!(!can_continue(&setup, "Anna", "", GOOD, GOOD, false), "the policy refused it");
        assert!(!can_continue(&setup, "Anna", "", GOOD, "correct horse", true), "they differ");
        assert!(!can_continue(&setup, "Anna", "", GOOD, "", true), "typed once");
        assert!(!can_continue(&setup, "  ", "", GOOD, GOOD, true), "no name");

        let recover = Screen::Recover(a("1"));
        assert!(can_continue(&recover, "", "ABCD-EFGH", GOOD, GOOD, true));
        assert!(!can_continue(&recover, "", "", GOOD, GOOD, true), "no recovery key");
        assert!(!can_continue(&recover, "", "ABCD-EFGH", GOOD, GOOD, false));

        let first = Screen::FirstPassphrase(a("1"));
        assert!(can_continue(&first, "", "", GOOD, GOOD, true));
        assert!(!can_continue(&first, "", "", GOOD, GOOD, false));

        for other in [Screen::Users, Screen::Passphrase(a("1")), Screen::Unlock(a("1"))] {
            assert!(!can_continue(&other, "Anna", "K", GOOD, GOOD, true), "{other:?}");
        }
    }

    #[test]
    fn power_shows_only_while_logged_out_and_never_over_a_key() {
        for screen in [
            Screen::Setup,
            Screen::Users,
            Screen::Passphrase(a("1")),
            Screen::Recover(a("1")),
            Screen::FirstPassphrase(a("1")),
        ] {
            assert!(shows_power(&screen), "{screen:?}");
        }
        for screen in [
            Screen::Hidden,
            Screen::Unlock(a("1")),
            Screen::RecoveryKey { key: "ABCD".into(), id: "1".into() },
        ] {
            assert!(!shows_power(&screen), "{screen:?}");
        }
    }

    fn every_screen() -> Vec<Screen> {
        vec![
            Screen::Hidden,
            Screen::Setup,
            Screen::RecoveryKey { key: "ABCD".into(), id: "1".into() },
            Screen::Users,
            Screen::Passphrase(a("1")),
            Screen::Recover(a("1")),
            Screen::FirstPassphrase(a("1")),
            Screen::Unlock(a("1")),
        ]
    }

    /// DEBT1: no two forms share a focus id (a shared id panics in layout).
    #[test]
    fn every_form_has_its_own_field_ids() {
        let mut ids = std::collections::HashSet::new();
        for screen in every_screen() {
            let form = screen.form();
            if form.first_field != "camellia-greeter-none" {
                assert!(ids.insert(form.first_field), "{screen:?}");
            }
            if let Some(again) = form.again_field {
                assert!(ids.insert(again), "{screen:?}");
            }
        }
        assert_eq!(ids.len(), 8);
    }

    /// A form that sets a new passphrase confirms it, checks it against a
    /// name, and holds while its request is in flight; no other form does.
    #[test]
    fn the_passphrase_forms_agree() {
        for screen in every_screen() {
            let form = screen.form();
            let sets =
                matches!(screen, Screen::Setup | Screen::Recover(_) | Screen::FirstPassphrase(_));
            assert_eq!(form.again_field.is_some(), sets, "{screen:?}");
            assert_eq!(form.policy_name != PolicyName::None, sets, "{screen:?}");
            assert_eq!(form.holds_while_busy, sets, "{screen:?}");
        }
        assert_eq!(Screen::Setup.form().policy_name, PolicyName::Typed);
        assert_eq!(Screen::Recover(a("1")).form().policy_name, PolicyName::Account);
    }

    #[test]
    fn a_screen_names_its_account() {
        assert_eq!(Screen::Unlock(a("1")).account(), Some(&a("1")));
        assert_eq!(Screen::FirstPassphrase(a("2")).account(), Some(&a("2")));
        assert_eq!(Screen::Setup.account(), None);
        assert_eq!(Screen::Users.account(), None);
    }

    #[test]
    fn waits_read_naturally() {
        assert_eq!(camellia_l10n::plain(&wait_text(1)), "Try again in 1 second.");
        assert_eq!(camellia_l10n::plain(&wait_text(30)), "Try again in 30 seconds.");
        assert_eq!(camellia_l10n::plain(&wait_text(61)), "Try again in 2 minutes.");
        assert_eq!(camellia_l10n::plain(&wait_text(3600)), "Try again in 60 minutes.");
    }
}
