// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! U4: `WindowManager.CloseApps` -- ask every application window to close
//! (A8's path) and answer once each has gone or said no. The logout that
//! calls it stops if anything declined (u4_user_layer.md §3.4).
//!
//! Polled on a short tick rather than hooked into every way a window can
//! leave: a window that closes, is closed at its deadline, or crashes all
//! look the same here -- it is no longer a live tile.

use crate::layout::TileId;
use std::collections::HashSet;
use std::time::Duration;

/// How often a run is re-examined.
pub(crate) const TICK: Duration = Duration::from_millis(100);
/// Beyond the close deadline, how long a run waits before answering anyway
/// (fades, a slow teardown).
pub(crate) const GRACE: Duration = Duration::from_secs(2);

pub(crate) struct CloseAppsRun<R> {
    /// The windows asked.
    pub tiles: Vec<TileId>,
    /// Those whose application declined.
    pub declined: HashSet<TileId>,
    /// Everyone waiting for the answer (a second `CloseApps` joins the run).
    pub responders: Vec<R>,
    pub started_ns: i64,
}

impl<R> CloseAppsRun<R> {
    pub fn new(tiles: Vec<TileId>, responder: R, now_ns: i64) -> Self {
        Self { tiles, declined: HashSet::new(), responders: vec![responder], started_ns: now_ns }
    }

    /// A `CancelClose` for `tile`: recorded if it is one of ours.
    pub fn decline(&mut self, tile: &TileId) {
        if self.tiles.contains(tile) {
            self.declined.insert(tile.clone());
        }
    }

    /// `Some(declined windows still open)` once the run is settled: every
    /// asked window has gone or declined, or `deadline` + `GRACE` has
    /// passed. `None` while it is still waiting.
    pub fn settle(
        &self,
        live: impl Fn(&TileId) -> bool,
        now_ns: i64,
        deadline: Duration,
    ) -> Option<Vec<TileId>> {
        let waiting = self.tiles.iter().any(|t| live(t) && !self.declined.contains(t));
        let limit = (deadline + GRACE).as_nanos() as i64;
        if waiting && now_ns - self.started_ns < limit {
            return None;
        }
        Some(self.tiles.iter().filter(|t| live(t) && self.declined.contains(*t)).cloned().collect())
    }
}

impl crate::CamelliaWm {
    /// `WindowManager.CloseApps`: start a run, or join the one under way.
    pub(crate) fn close_apps_start(
        &mut self,
        responder: fidl_camellia_window::WindowManagerCloseAppsResponder,
    ) -> Result<(), anyhow::Error> {
        if let Some(run) = self.session.close_apps.as_mut() {
            run.responders.push(responder);
            return Ok(());
        }
        // Privileged applications (Settings, P5's Store) are not the
        // account's applications.
        let privileged = [
            self.shell.settings_tile.clone(),
            self.shell.store_tile.clone(),
            self.shell.about_tile.clone(),
            self.shell.monitor_tile.clone(),
        ];
        let tiles: Vec<TileId> = self
            .tiles
            .keys()
            .filter(|t| !privileged.contains(&Some((*t).clone())))
            .cloned()
            .collect();
        log::info!("U4: CloseApps: asking {} window(s) to close", tiles.len());
        for tile in &tiles {
            // The title-bar close button's path: asks a client that watches
            // for it, closes one that does not.
            self.dismiss_tile_by_id(tile)?;
        }
        let now = zx::MonotonicInstant::get().into_nanos();
        self.session.close_apps = Some(CloseAppsRun::new(tiles, responder, now));
        self.close_apps_tick()
    }

    /// P3b: `AppActivator.CloseApp`: `CloseApps` for one app's windows (an
    /// uninstall asks before removing it). No window: answered at once.
    pub(crate) fn close_app_start(
        &mut self,
        app_id: String,
        responder: fidl_camellia_window::AppActivatorCloseAppResponder,
    ) -> Result<(), anyhow::Error> {
        let tiles: Vec<TileId> = self
            .tiles
            .iter()
            .filter(|(_, t)| t.app_id.as_deref() == Some(app_id.as_str()))
            .map(|(id, _)| id.clone())
            .collect();
        log::info!("P3b: CloseApp {app_id}: asking {} window(s) to close", tiles.len());
        if tiles.is_empty() {
            let _ = responder.send(false);
            return Ok(());
        }
        for tile in &tiles {
            self.dismiss_tile_by_id(tile)?;
        }
        let now = zx::MonotonicInstant::get().into_nanos();
        let starting = self.session.close_app_runs.is_empty() && self.session.close_apps.is_none();
        self.session.close_app_runs.push(CloseAppsRun::new(tiles, responder, now));
        if starting { self.close_apps_tick() } else { Ok(()) }
    }

    /// P3b: answers the per-app runs that have settled; true while any waits.
    fn close_app_runs_tick(&mut self, now: i64, deadline: Duration) -> bool {
        let runs = std::mem::take(&mut self.session.close_app_runs);
        for run in runs {
            match run.settle(|t| self.tiles.contains_key(t) && !self.is_closing(t), now, deadline) {
                None => self.session.close_app_runs.push(run),
                Some(declined) => {
                    log::info!(
                        "P3b: CloseApp settled: {} of {} window(s) declined",
                        declined.len(),
                        run.tiles.len()
                    );
                    for responder in run.responders {
                        let _ = responder.send(!declined.is_empty());
                    }
                }
            }
        }
        !self.session.close_app_runs.is_empty()
    }

    /// A `CancelClose` for `tile`: recorded by every run that asked it.
    pub(crate) fn close_runs_decline(&mut self, tile: &TileId) {
        if let Some(run) = self.session.close_apps.as_mut() {
            run.decline(tile);
        }
        for run in &mut self.session.close_app_runs {
            run.decline(tile);
        }
    }

    fn schedule_close_apps_tick(&self) {
        let sender = self.internal_sender.clone();
        crate::scope::jobs().spawn_local(async move {
            fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_nanos(
                TICK.as_nanos() as i64,
            ))
            .await;
            let _ = sender.unbounded_send(crate::MessageInternal::CloseAppsTick);
        });
    }

    /// Answers the run once it has settled; otherwise looks again shortly.
    pub(crate) fn close_apps_tick(&mut self) -> Result<(), anyhow::Error> {
        let deadline = Duration::from_millis(self.config.layout.close_deadline_ms);
        let now = zx::MonotonicInstant::get().into_nanos();
        let apps_waiting = self.close_app_runs_tick(now, deadline);
        let Some(run) = self.session.close_apps.as_ref() else {
            if apps_waiting {
                self.schedule_close_apps_tick();
            }
            return Ok(());
        };
        let settled =
            run.settle(|t| self.tiles.contains_key(t) && !self.is_closing(t), now, deadline);
        let Some(declined) = settled else {
            self.schedule_close_apps_tick();
            return Ok(());
        };
        if apps_waiting {
            self.schedule_close_apps_tick();
        }
        let run = self.session.close_apps.take().expect("checked above");
        let ids: HashSet<u64> =
            declined.iter().filter_map(|t| self.lifecycle.window_ids.lookup(t)).collect();
        let infos: Vec<fidl_camellia_window::WindowInfo> = self
            .build_window_rows()
            .iter()
            .filter(|r| ids.contains(&r.id))
            .map(crate::window_service::to_window_info)
            .collect();
        log::info!(
            "U4: CloseApps settled: {} of {} window(s) declined",
            infos.len(),
            run.tiles.len()
        );
        // U6: the closed windows' positions reach the account's volume
        // before the logout this usually precedes locks it.
        self.flush_window_store();
        for responder in run.responders {
            let _ = responder.send(&infos);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> TileId {
        TileId(s.to_string())
    }

    const SEC: i64 = 1_000_000_000;
    const DEADLINE: Duration = Duration::from_secs(3);

    #[test]
    fn settles_when_every_window_has_gone() {
        let run = CloseAppsRun::new(vec![t("a"), t("b")], (), 0);
        assert_eq!(run.settle(|x| *x == t("a"), SEC, DEADLINE), None, "b is gone, a still waiting");
        assert_eq!(run.settle(|_| false, SEC, DEADLINE), Some(vec![]));
    }

    #[test]
    fn a_decline_is_an_answer_and_is_reported() {
        let mut run = CloseAppsRun::new(vec![t("a"), t("b")], (), 0);
        run.decline(&t("a"));
        run.decline(&t("not ours"));
        assert_eq!(run.settle(|x| *x == t("a"), SEC, DEADLINE), Some(vec![t("a")]));
        assert!(!run.declined.contains(&t("not ours")));
    }

    #[test]
    fn a_window_that_declined_and_then_closed_is_not_reported() {
        let mut run = CloseAppsRun::new(vec![t("a")], (), 0);
        run.decline(&t("a"));
        assert_eq!(run.settle(|_| false, SEC, DEADLINE), Some(vec![]));
    }

    #[test]
    fn the_run_answers_after_the_deadline_and_grace_whatever_happens() {
        let run = CloseAppsRun::new(vec![t("a")], (), 0);
        assert_eq!(run.settle(|_| true, 4 * SEC, DEADLINE), None);
        assert_eq!(
            run.settle(|_| true, 5 * SEC, DEADLINE),
            Some(vec![]),
            "not declined, so not reported"
        );
    }

    #[test]
    fn no_windows_settles_at_once() {
        let run: CloseAppsRun<()> = CloseAppsRun::new(vec![], (), 0);
        assert_eq!(run.settle(|_| true, 0, DEADLINE), Some(vec![]));
    }
}
