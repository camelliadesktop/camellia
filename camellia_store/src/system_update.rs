// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P0b: Camellia is the update checker (p0 §3.5). The platform's
//! `system-update-checker` unblocks the reboot as soon as an update is
//! staged; here the store starts the update with a `RebootController` it
//! detaches at once, so the installer stages the new slot and waits, and the
//! user is asked with a "Restart to update" notification.

use anyhow::{Context, Error};
use fidl_camellia_accounts as faccounts;
use fidl_camellia_notifications as fnotify;
use fidl_fuchsia_pkg as fpkg;
use fidl_fuchsia_update_installer as finstaller;
use fuchsia_component::client::connect_to_protocol;
use futures::TryStreamExt;
use std::cell::Cell;

/// The notification's action key for "Restart now".
const RESTART: &str = "restart";

/// Where the current attempt is, for Inspect and `RestartForUpdate`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    Idle,
    Running,
    /// Staged; waiting for the user.
    Waiting,
    Failed,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Running => "running",
            Phase::Waiting => "waiting_for_restart",
            Phase::Failed => "failed",
        }
    }
}

/// The name of an installer state, for logs and Inspect.
fn state_name(state: &finstaller::State) -> &'static str {
    use finstaller::State::*;
    match state {
        Prepare(_) => "prepare",
        Stage(_) => "stage",
        Fetch(_) => "fetch",
        Commit(_) => "commit",
        WaitToReboot(_) => "wait_to_reboot",
        Reboot(_) => "reboot",
        DeferReboot(_) => "defer_reboot",
        CompleteButNotActive(_) => "complete_but_not_active",
        FailPrepare(_) => "fail_prepare",
        FailStage(_) => "fail_stage",
        FailFetch(_) => "fail_fetch",
        FailCommit(_) => "fail_commit",
        Canceled(_) => "canceled",
    }
}

/// Starts the update and returns the monitor to follow. The reboot
/// controller is detached before anything else, so the installer never
/// reboots on its own.
pub async fn start(url: &str) -> Result<finstaller::MonitorRequestStream, Error> {
    let installer = connect_to_protocol::<finstaller::InstallerMarker>()?;
    let (monitor, stream) = fidl::endpoints::create_request_stream::<finstaller::MonitorMarker>();
    let (reboot, reboot_server) =
        fidl::endpoints::create_proxy::<finstaller::RebootControllerMarker>();
    let options = finstaller::Options {
        initiator: Some(finstaller::Initiator::Service),
        allow_attach_to_existing_attempt: Some(true),
        should_write_recovery: Some(true),
        ..Default::default()
    };
    let attempt = installer
        .start_update(
            &fpkg::PackageUrl { url: url.to_string() },
            &options,
            monitor,
            Some(reboot_server),
        )
        .await
        .context("StartUpdate")?
        .map_err(|e| anyhow::anyhow!("update not started: {e:?}"))?;
    reboot.detach().context("RebootController.Detach")?;
    log::info!("P0b: system update {attempt} started from {url}; reboot held");
    Ok(stream)
}

/// Follows the attempt. Returns `Waiting` once the update is staged and the
/// installer waits for the reboot, `Failed` on a failure state.
pub async fn follow(
    mut stream: finstaller::MonitorRequestStream,
    phase: &Cell<Phase>,
    inspect_state: &fuchsia_inspect::StringProperty,
) -> Phase {
    use fuchsia_inspect::Property;
    loop {
        let request = match stream.try_next().await {
            Ok(Some(request)) => request,
            Ok(None) => {
                log::warn!("P0b: the installer closed the monitor");
                if phase.get() == Phase::Running {
                    phase.set(Phase::Failed);
                    return Phase::Failed;
                }
                return phase.get();
            }
            Err(e) => {
                log::warn!("P0b: monitor: {e:?}");
                return Phase::Failed;
            }
        };
        let finstaller::MonitorRequest::OnState { state, responder } = request;
        let name = state_name(&state);
        log::info!("P0b: update state {name}");
        inspect_state.set(name);
        let _ = responder.send();
        use finstaller::State::*;
        match state {
            WaitToReboot(_) | DeferReboot(_) => {
                phase.set(Phase::Waiting);
                return Phase::Waiting;
            }
            FailPrepare(_) | FailStage(_) | FailFetch(_) | FailCommit(_) | Canceled(_) => {
                phase.set(Phase::Failed);
                return Phase::Failed;
            }
            _ => {}
        }
    }
}

/// The restart notification: the first ask, or (F7) the second, after an
/// app declined to close.
fn restart_notification(apps_still_open: bool, replaces: Option<u32>) -> fnotify::Notification {
    let (summary, body, label) = if apps_still_open {
        (
            "Some apps did not close",
            "Save your work in them, then choose Restart anyway. Anything still unsaved is lost.",
            "Restart anyway",
        )
    } else {
        (
            "Restart to update",
            "A Camellia update is ready. Restart to finish installing it.",
            "Restart now",
        )
    };
    fnotify::Notification {
        summary: Some(summary.into()),
        body: Some(body.into()),
        app_name: Some("Camellia".into()),
        app_icon: Some("system-software-update-symbolic".into()),
        urgency: Some(fnotify::Urgency::Critical),
        actions: Some(vec![
            fnotify::Action {
                key: Some(RESTART.into()),
                label: Some(label.into()),
                ..Default::default()
            },
            fnotify::Action {
                key: Some("later".into()),
                label: Some("Later".into()),
                ..Default::default()
            },
        ]),
        timeout_ms: Some(0),
        replaces_id: replaces,
        ..Default::default()
    }
}

/// Asks the user, and restarts when they press "Restart now". F7: an app
/// that declines to close (unsaved work) stops it; the user is asked again,
/// and "Restart anyway" forces it. Returns when the notification is gone
/// without a restart (dismissed, "Later"), or the restart failed.
pub async fn ask_to_restart() -> Result<(), Error> {
    let notifier = connect_to_protocol::<fnotify::NotifierMarker>()?;
    let mut force = false;
    let mut id = notify(&notifier, force, None).await?;
    loop {
        for event in notifier.watch_events().await? {
            match event {
                fnotify::NotificationEvent::ActionInvoked(e)
                    if e.id == id && e.action_key == RESTART =>
                {
                    match restart(force).await? {
                        Restart::Asked => return Ok(()),
                        Restart::AppsStillOpen => {
                            log::info!("F7: an app declined to close; asking again");
                            force = true;
                            id = notify(&notifier, force, Some(id)).await?;
                        }
                    }
                }
                fnotify::NotificationEvent::ActionInvoked(e) if e.id == id => {
                    log::info!(
                        "P0b: restart postponed ({}); the update stays staged",
                        e.action_key
                    );
                    return Ok(());
                }
                fnotify::NotificationEvent::Closed(e) if e.id == id => {
                    log::info!(
                        "P0b: restart notification closed ({:?}); the update stays staged",
                        e.reason
                    );
                    return Ok(());
                }
                _ => {}
            }
        }
    }
}

async fn notify(
    notifier: &fnotify::NotifierProxy,
    apps_still_open: bool,
    replaces: Option<u32>,
) -> Result<u32, Error> {
    notifier
        .notify(&restart_notification(apps_still_open, replaces))
        .await?
        .map_err(|e| anyhow::anyhow!("Notify: {e:?}"))
}

/// F7: what asking for the restart came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// The session has ended and the device is restarting.
    Asked,
    /// An app declined to close; the session continues and the update
    /// stays staged. The apps that agreed have closed.
    AppsStillOpen,
}

/// Restarts into the staged slot. F7: through the accounts daemon, which
/// asks every app to close and ends the session first; the store holds no
/// `statecontrol.Admin`. `force` closes apps that decline.
pub async fn restart(force: bool) -> Result<Restart, Error> {
    log::info!("P0b: restarting into the staged system update (force {force})");
    let session = connect_to_protocol::<faccounts::SessionMarker>()?;
    match session
        .shutdown(faccounts::PowerAction::Restart, faccounts::PowerReason::SystemUpdate, force)
        .await
        .context("Session.Shutdown transport")?
    {
        Ok(()) => Ok(Restart::Asked),
        Err(faccounts::AccountError::AppsStillOpen) => Ok(Restart::AppsStillOpen),
        Err(e) => Err(anyhow::anyhow!("Session.Shutdown: {e:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(n: &fnotify::Notification) -> Vec<(&str, &str)> {
        n.actions
            .as_ref()
            .unwrap()
            .iter()
            .map(|a| (a.key.as_deref().unwrap(), a.label.as_deref().unwrap()))
            .collect()
    }

    /// F7: the second ask replaces the first, says why, and its restart
    /// action is the same key, so one loop handles both.
    #[test]
    fn a_declined_restart_asks_again_in_place() {
        let first = restart_notification(false, None);
        assert_eq!(first.summary.as_deref(), Some("Restart to update"));
        assert_eq!(labels(&first), [(RESTART, "Restart now"), ("later", "Later")]);
        assert_eq!(first.replaces_id, None);

        let again = restart_notification(true, Some(7));
        assert_eq!(again.summary.as_deref(), Some("Some apps did not close"));
        assert_eq!(labels(&again), [(RESTART, "Restart anyway"), ("later", "Later")]);
        assert_eq!(again.replaces_id, Some(7));
        assert_eq!(again.urgency, Some(fnotify::Urgency::Critical));
    }
}
