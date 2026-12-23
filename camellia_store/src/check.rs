// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P7c: the update timer and check (p6).

use super::*;
use camellia_l10n::fl;

impl Store {
    /// P6: one update check (p6 §3). Fails only when the catalogue could not
    /// be refreshed; an app that fails to update is counted and retried by
    /// the next check.
    pub(crate) async fn check_for_updates(
        &self,
    ) -> Result<fapps::UpdateCheck, fapps::CatalogError> {
        self.update_checks.add(1);
        if let Err(e) = self.refresh_catalog().await {
            self.update_last_result.set(if e == fapps::CatalogError::Invalid {
                "invalid"
            } else {
                "offline"
            });
            return Err(e);
        }
        let mut updated = Vec::new();
        let mut failed = Vec::new();
        let mut names = Vec::new();
        let account = self.current_account();
        let plan = updates::plan(
            &self.catalog_entries().unwrap_or_default(),
            account.is_some(),
            self.system_offer().is_some(),
            matches!(self.update_phase.get(), Phase::Running | Phase::Waiting),
        );
        if let Some(account) = &account {
            for package in plan.apps {
                if self.current_account().as_ref() != Some(account) {
                    log::info!("P6: the account changed; stopping this check");
                    break;
                }
                let app =
                    self.catalog.borrow().as_ref().and_then(|c| c.by_package(&package).cloned());
                let Some(app) = app else { continue };
                match self.install(&app.url, account).await {
                    Ok(()) => {
                        log::info!("P6: updated {package} to {}", app.metadata.version);
                        self.apps_updated.add(1);
                        let mut shown = app.metadata.clone();
                        shown.localize(&self.languages.borrow());
                        names.push(shown.name);
                        updated.push(package);
                    }
                    Err(e) => {
                        log::warn!("P6: updating {package} failed: {e:?}; the next check retries");
                        self.app_update_failures.add(1);
                        failed.push(package);
                    }
                }
            }
        }
        let mut system_update_started = false;
        if let (true, Some(url)) = (plan.start_system, self.system_offer()) {
            log::info!("P6: a newer system release is offered; starting {url}");
            system_update_started = self.start_system_update(&url).await.is_ok();
        }
        if let Some((summary, body)) = updates::notification(&names) {
            if let Err(e) = notify_updated(summary, body).await {
                log::warn!("P6: notifying the updated apps: {e:#}");
            }
        }
        self.update_last_result.set(match (&account, updated.is_empty()) {
            (_, false) => "updated",
            (None, true) => "no_account",
            (Some(_), true) => "up_to_date",
        });
        Ok(fapps::UpdateCheck {
            updated: Some(updated),
            failed: Some(failed),
            system_update_started: Some(system_update_started),
            ..Default::default()
        })
    }

    /// P6: the armed timer (p6 §2): one deadline, re-armed after each check,
    /// and brought forward by a login.
    pub(crate) async fn update_timer(&self, mut logins: mpsc::UnboundedReceiver<()>) {
        let mut failures = 0u32;
        let mut deadline = fuchsia_async::MonotonicInstant::after(duration(updates::AFTER_BOOT));
        loop {
            let left = (deadline - fuchsia_async::MonotonicInstant::now()).into_seconds().max(0);
            self.update_next_check_s.set(left as u64);
            futures::select! {
                () = fuchsia_async::Timer::new(deadline).fuse() => {}
                login = logins.next() => {
                    if login.is_some() {
                        let soon = fuchsia_async::MonotonicInstant::after(duration(updates::AFTER_LOGIN));
                        deadline = deadline.min(soon);
                    }
                    continue;
                }
            }
            // M1: free space, on the same timer (and before every install).
            self.check_disk_space_logged().await;
            let outcome = match self.check_for_updates().await {
                Ok(_) => {
                    failures = 0;
                    updates::Outcome::Reached
                }
                Err(_) => {
                    failures = failures.saturating_add(1);
                    updates::Outcome::Failed(failures)
                }
            };
            deadline =
                fuchsia_async::MonotonicInstant::after(duration(updates::next_delay(outcome)));
        }
    }

    /// P6b: the one owner of a running system update: follows each one
    /// started (by a check or a caller) to the staged state, then asks the
    /// user to restart.
    pub(crate) async fn system_updates(
        &self,
        mut started: mpsc::UnboundedReceiver<fidl_fuchsia_update_installer::MonitorRequestStream>,
    ) {
        while let Some(monitor) = started.next().await {
            self.run_update(monitor).await;
        }
    }
}

/// Atomically replaces `INSTALLED_PATH`.
pub(crate) fn duration(d: std::time::Duration) -> zx::MonotonicDuration {
    zx::MonotonicDuration::from_nanos(d.as_nanos().min(i64::MAX as u128) as i64)
}

/// P6: one notification for the apps a check updated.
pub(crate) async fn notify_updated(summary: String, body: String) -> Result<(), Error> {
    use fidl_camellia_notifications as fnotify;
    let notifier = connect_to_protocol::<fnotify::NotifierMarker>()?;
    notifier
        .notify(&fnotify::Notification {
            summary: Some(summary),
            body: Some(body),
            app_name: Some(fl!("store")),
            app_icon: Some("system-software-install-symbolic".into()),
            urgency: Some(fnotify::Urgency::Normal),
            ..Default::default()
        })
        .await?
        .map_err(|e| anyhow::anyhow!("Notify: {e:?}"))?;
    Ok(())
}
