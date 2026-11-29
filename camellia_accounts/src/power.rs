// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F7: `Session.Shutdown` -- end the session as `Logout` does, then restart
//! or power off the device through `fuchsia.hardware.power.statecontrol`.
//! The decision is [`plan`] (pure); the device is [`ask_device`].
//! See //src/camellia/documentation/f7_power_session_actions.md.

use anyhow::{Context, Error, anyhow};
use fidl_camellia_accounts as fa;
use fidl_fuchsia_hardware_power_statecontrol as fpower;
use fuchsia_component::client::connect_to_protocol;

/// The session's state as `Shutdown` sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    LoggedOut,
    Active,
    Locked,
}

/// What `Shutdown` does: whether the session ends first, and what the
/// device is asked.
#[derive(Debug, PartialEq)]
pub struct Plan {
    /// Log out (asking the apps first) before the device; `false` when
    /// nobody is logged in.
    pub end_session_first: bool,
    pub options: fpower::ShutdownOptions,
}

/// F7 §2.3: the lock screen never powers the device off, and an update
/// finishes only by a restart. A refused pair (an unknown value, or a
/// power-off for an update) is `INTERNAL` -- `AccountError` has no
/// invalid-argument value, and only a buggy caller sends one -- and is
/// refused before anything happens, whatever the state.
pub fn plan(
    state: State,
    action: fa::PowerAction,
    reason: fa::PowerReason,
) -> Result<Plan, fa::AccountError> {
    let options = options(action, reason).ok_or(fa::AccountError::Internal)?;
    let end_session_first = match state {
        State::LoggedOut => false,
        State::Active => true,
        State::Locked => return Err(fa::AccountError::BadState),
    };
    Ok(Plan { end_session_first, options })
}

/// The platform's request for `action` and `reason`, or `None` for a pair
/// that is refused (an unknown value, or a power-off for an update).
fn options(action: fa::PowerAction, reason: fa::PowerReason) -> Option<fpower::ShutdownOptions> {
    let reason = match reason {
        fa::PowerReason::UserRequest => fpower::ShutdownReason::UserRequest,
        fa::PowerReason::SystemUpdate => fpower::ShutdownReason::SystemUpdate,
        _ => return None,
    };
    let action = match action {
        fa::PowerAction::Restart => fpower::ShutdownAction::Reboot,
        fa::PowerAction::PowerOff if reason != fpower::ShutdownReason::SystemUpdate => {
            fpower::ShutdownAction::Poweroff
        }
        _ => return None,
    };
    Some(fpower::ShutdownOptions {
        action: Some(action),
        reasons: Some(vec![reason]),
        ..Default::default()
    })
}

/// Asks the device. On success the device is going down and this may never
/// return.
pub async fn ask_device(options: fpower::ShutdownOptions) -> Result<(), Error> {
    let admin =
        connect_to_protocol::<fpower::AdminMarker>().context("connecting to statecontrol.Admin")?;
    admin
        .shutdown(&options)
        .await
        .context("Admin.Shutdown transport")?
        .map_err(|s| anyhow!("Admin.Shutdown: {}", zx::Status::err_from_raw(s)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fa::AccountError::{BadState, Internal};
    use fa::PowerAction::{PowerOff, Restart};
    use fa::PowerReason::{SystemUpdate, UserRequest};

    fn ends_session_first(
        state: State,
        action: fa::PowerAction,
        reason: fa::PowerReason,
    ) -> Result<bool, fa::AccountError> {
        plan(state, action, reason).map(|p| p.end_session_first)
    }

    #[test]
    fn each_state_has_its_plan() {
        for action in [Restart, PowerOff] {
            assert_eq!(ends_session_first(State::Active, action, UserRequest), Ok(true));
            assert_eq!(ends_session_first(State::LoggedOut, action, UserRequest), Ok(false));
            assert_eq!(ends_session_first(State::Locked, action, UserRequest), Err(BadState));
        }
    }

    #[test]
    fn an_update_restarts_and_never_powers_off() {
        assert_eq!(ends_session_first(State::Active, Restart, SystemUpdate), Ok(true));
        for state in [State::Active, State::LoggedOut, State::Locked] {
            assert_eq!(
                ends_session_first(state, PowerOff, SystemUpdate),
                Err(Internal),
                "{state:?}"
            );
        }
    }

    #[test]
    fn the_platform_gets_the_matching_action_and_one_reason() {
        let cases = [
            (
                Restart,
                UserRequest,
                fpower::ShutdownAction::Reboot,
                fpower::ShutdownReason::UserRequest,
            ),
            (
                PowerOff,
                UserRequest,
                fpower::ShutdownAction::Poweroff,
                fpower::ShutdownReason::UserRequest,
            ),
            (
                Restart,
                SystemUpdate,
                fpower::ShutdownAction::Reboot,
                fpower::ShutdownReason::SystemUpdate,
            ),
        ];
        for (action, reason, want_action, want_reason) in cases {
            let o = plan(State::Active, action, reason).unwrap().options;
            assert_eq!(o.action, Some(want_action));
            assert_eq!(o.reasons, Some(vec![want_reason]));
        }
    }

    #[test]
    fn unknown_values_are_refused() {
        let action = fa::PowerAction::from_primitive_allow_unknown(99);
        let reason = fa::PowerReason::from_primitive_allow_unknown(99);
        assert_eq!(ends_session_first(State::Active, action, UserRequest), Err(Internal));
        assert_eq!(ends_session_first(State::Active, Restart, reason), Err(Internal));
    }
}

/// F7 §4, §6: who can power the device off is a routing fact; held to the
/// manifests here.
#[cfg(test)]
mod routing {
    use camellia_cml::Manifest;

    const ADMIN: &str = "fuchsia.hardware.power.statecontrol.Admin";
    const SESSION: &str = "camellia.accounts.Session";

    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    #[test]
    fn admin_reaches_the_accounts_daemon_alone() {
        let session = Manifest::parse(include_str!("../../session/meta/camellia_session.cml"));
        assert_eq!(session.targets_of(ADMIN), ["#camellia_accounts"]);
        let accounts = Manifest::parse(include_str!("../meta/camellia_accounts.cml"));
        assert!(accounts.use_of(ADMIN).is_some());
        let store = Manifest::parse(include_str!("../../camellia_store/meta/camellia_store.cml"));
        assert!(store.use_of(ADMIN).is_none(), "the store restarts through Session.Shutdown");
    }

    #[test]
    fn session_reaches_the_shell_the_greeter_and_the_store_but_no_applet() {
        let session = Manifest::parse(include_str!("../../session/meta/camellia_session.cml"));
        assert_eq!(
            sorted(session.targets_of(SESSION)),
            ["#camellia_accounts_ctl", "#camellia_store", "#camellia_wm"]
        );
        let wm = Manifest::parse(include_str!("../../camellia_wm/meta/camellia_wm.cml"));
        assert_eq!(sorted(wm.targets_of(SESSION)), ["#greeter", "#shell"]);
        let panel = Manifest::parse(include_str!("../../camellia_panel/meta/camellia_panel.cml"));
        assert!(panel.use_of(SESSION).is_some());
        assert!(panel.offers_of(SESSION).is_empty(), "never on to an applet");
        let store = Manifest::parse(include_str!("../../camellia_store/meta/camellia_store.cml"));
        assert!(store.use_of(SESSION).is_some());
    }
}
