// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_supervisor` (H7): restarts the window manager when it dies, and
//! relaunches the apps that were open. See
//! //src/camellia/documentation/h7_wm_restart.md.
//!
//! A `fuchsia.component.Binder` connection to the window manager starts it if
//! it is not running, and the component framework closes it when the window
//! manager stops, for any reason. So: hold one, remember what `WatchWindows`
//! last said, and when the `Binder` closes, connect again after the policy's
//! delay and relaunch the remembered apps through the app host.

mod policy;

use anyhow::Error;
use fidl::endpoints::Proxy;
use fidl_camellia_apps as fapps;
use fidl_camellia_window as fwin;
use fidl_fuchsia_component as fcomponent;
use fuchsia_async as fasync;
use fuchsia_component::client::{connect_to_protocol, connect_to_protocol_at_path};
use fuchsia_inspect::{IntProperty, NumericProperty, Property, UintProperty};
use futures::FutureExt;
use std::cell::RefCell;
use std::rc::Rc;

use crate::policy::Policy;

/// The window manager's `Binder`, as the session offers it.
const WM_BINDER: &str = "/svc/camellia_wm.Binder";
/// Per-app timeout for `Launcher.Launch` so a stalled app host cannot block
/// relaunching the remaining apps.
const LAUNCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

struct Stats {
    restarts: UintProperty,
    last_restart_monotonic_ns: IntProperty,
    last_relaunched: UintProperty,
    safe_mode: fuchsia_inspect::BoolProperty,
}

/// One run of the window manager: keep the last window list, and once it
/// first answers, launch `relaunch`. Reconnects `WatchWindows` with backoff
/// if the channel drops while the WM `Binder` is still open; the caller
/// cancels this future as soon as `Binder` closes.
async fn follow(relaunch: Vec<String>, last: Rc<RefCell<Vec<String>>>, stats: Rc<Stats>) {
    let mut pending = Some(relaunch);
    let mut relaunch_task: Option<fasync::Task<()>> = None;
    let mut backoff = std::time::Duration::from_millis(500);
    loop {
        let windows = match connect_to_protocol::<fwin::WindowManagerMarker>() {
            Ok(p) => p,
            Err(e) => {
                log::warn!("H7: no WindowManager to watch ({e:#}); retrying");
                fasync::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
                continue;
            }
        };
        loop {
            match windows.watch_windows().await {
                Ok(list) => {
                    backoff = std::time::Duration::from_millis(500);
                    *last.borrow_mut() =
                        list.into_iter().map(|w| w.app_id.unwrap_or_default()).collect();
                    if let Some(apps) = pending.take() {
                        if !apps.is_empty() {
                            let stats = stats.clone();
                            relaunch_task = Some(fasync::Task::local(async move {
                                let count = relaunch_all(&apps).await;
                                stats.last_relaunched.set(count as u64);
                            }));
                        } else {
                            stats.last_relaunched.set(0);
                        }
                    }
                }
                Err(e) => {
                    log::info!("H7: WatchWindows ended ({e:?}); reconnecting if WM stays up");
                    break;
                }
            }
        }
        // Keep `relaunch_task` alive across a transient WatchWindows reconnect
        // (it is dropped automatically if `follow` is cancelled on Binder close).
        let _ = &relaunch_task;
        fasync::Timer::new(backoff).await;
        backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
    }
}

/// Launches each app through the app host; returns how many launched.
async fn relaunch_all(apps: &[String]) -> usize {
    if apps.is_empty() {
        return 0;
    }
    let launcher = match connect_to_protocol::<fapps::LauncherMarker>() {
        Ok(l) => l,
        Err(e) => {
            log::warn!("H7: no Launcher; not relaunching {} app(s): {e:#}", apps.len());
            return 0;
        }
    };
    let mut launched = 0;
    for app in apps {
        let launch_fut = launcher.launch(app).fuse();
        let timeout = fasync::Timer::new(LAUNCH_TIMEOUT).fuse();
        futures::pin_mut!(launch_fut, timeout);
        futures::select_biased! {
            result = launch_fut => match result {
                Ok(Ok(())) => {
                    launched += 1;
                    log::info!("H7: relaunched {app}");
                }
                other => log::warn!("H7: relaunching {app}: {other:?}"),
            },
            _ = timeout => {
                log::warn!("H7: relaunching {app} timed out after {LAUNCH_TIMEOUT:?}");
            }
        }
    }
    launched
}

#[fuchsia::main(logging_tags = ["camellia_supervisor"])]
async fn main() -> Result<(), Error> {
    let inspector = fuchsia_inspect::component::inspector();
    let _inspect = inspect_runtime::publish(inspector, inspect_runtime::PublishOptions::default());
    let root = inspector.root();
    let stats = Rc::new(Stats {
        restarts: root.create_uint("restarts", 0),
        last_restart_monotonic_ns: root.create_int("last_restart_monotonic_ns", 0),
        last_relaunched: root.create_uint("last_relaunched", 0),
        safe_mode: root.create_bool("safe_mode", false),
    });

    let mut policy = Policy::new();
    let last: Rc<RefCell<Vec<String>>> = Rc::default();
    let mut relaunch = Vec::new();
    loop {
        let binder = match connect_to_protocol_at_path::<fcomponent::BinderMarker>(WM_BINDER) {
            Ok(b) => b,
            Err(e) => {
                let now = zx::MonotonicInstant::get();
                let decision = policy.on_crash(now);
                log::error!(
                    "H7: connecting to {WM_BINDER} failed ({e:#}); retrying in {:?}",
                    decision.delay
                );
                let wait = decision.delay.max(policy::FIRST_DELAY);
                fasync::Timer::new(wait).await;
                continue;
            }
        };
        policy.on_start(zx::MonotonicInstant::get());
        // The Binder closing is the authority that the WM stopped: cancel
        // `follow` (and any in-flight relaunches) immediately when it closes
        // so a stalled Launcher cannot wedge WM recovery or launch into a dead WM.
        let apps = std::mem::take(&mut relaunch);
        let follow_fut = follow(apps, last.clone(), stats.clone()).fuse();
        let closed_fut = binder.on_closed().fuse();
        futures::pin_mut!(follow_fut, closed_fut);
        futures::select_biased! {
            _ = closed_fut => {}
            _ = follow_fut => {
                let _ = closed_fut.await;
            }
        }

        let now = zx::MonotonicInstant::get();
        let decision = policy.on_crash(now);
        stats.restarts.add(1);
        stats.last_restart_monotonic_ns.set(now.into_nanos());
        stats.safe_mode.set(!decision.relaunch);
        let open: Vec<String> = last.borrow().clone();
        if decision.relaunch {
            relaunch = policy::launch_order(open.iter().map(String::as_str));
            log::warn!(
                "H7: the window manager stopped; restarting in {:?} and relaunching {} app(s)",
                decision.delay,
                relaunch.len()
            );
        } else {
            log::warn!(
                "H7: the window manager stopped again within {:?}; restarting in {:?} without \
                 relaunching {} app(s) (safe mode)",
                policy::WINDOW,
                decision.delay,
                open.len()
            );
        }
        last.borrow_mut().clear();
        if !decision.delay.is_zero() {
            fasync::Timer::new(fasync::MonotonicDuration::from_nanos(
                decision.delay.as_nanos() as i64
            ))
            .await;
        }
    }
}
