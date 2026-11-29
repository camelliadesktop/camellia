// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! DEBT14: who owns the window manager's tasks.
//!
//! Mirrors `winit_fuchsia_runtime/src/scope.rs`. Every task `camellia_wm`
//! spawns has an owner, and the owner's lifetime is the task's:
//!
//! - **a window's** scope (`ChildView::scope`, child of [`windows`]): its
//!   `ChildViewWatcher`, `ViewController` stream, open/close/default-tile
//!   deadlines, and chrome-tile release-fence watchers end when the window is
//!   removed;
//! - **a popup's** scope (`PopupSurface::scope`, child of [`popups`]): its
//!   `Popup` server, `ChildViewWatcher`, and content-presented deadline end
//!   when the popup is removed;
//! - **a shell surface's** scope (`ShellSurface::scope`, child of [`shell`]):
//!   its `ChildViewWatcher` and autohide timer end when the surface dies or is
//!   torn down on an account switch;
//! - **an active drag's** scope (`ActiveDrag::scope`, child of [`drag`]): its
//!   in-flight `DragTarget` calls and drop deadline end when the drag finishes
//!   or cancels;
//! - **the window manager's** root scope, owned by `main()` for the process's
//!   life, with named children (`services`, `feeds`, `input`, `jobs`, plus the
//!   entity parents above) so task dumps attribute every task and shutdown
//!   cancels all of them together.
//!
//! A handle used after its scope is gone spawns nothing, which is the right
//! outcome during teardown.

use fuchsia_async as fasync;
use std::sync::OnceLock;

/// Named children of the root scope that `main()` owns.
struct Scopes {
    services: fasync::ScopeHandle,
    feeds: fasync::ScopeHandle,
    input: fasync::ScopeHandle,
    jobs: fasync::ScopeHandle,
    windows: fasync::ScopeHandle,
    popups: fasync::ScopeHandle,
    shell: fasync::ScopeHandle,
    drag: fasync::ScopeHandle,
}

static SCOPES: OnceLock<Scopes> = OnceLock::new();

/// Create the named children of `root`. The children are detached into `root`
/// (owned by it, cancelled when it is dropped) so `main()` holds one value for
/// all of them.
pub(crate) fn install(root: &fasync::Scope) {
    let child = |name: &str| {
        let scope = root.new_child_with_name(name.to_string());
        let handle = scope.to_handle();
        scope.detach();
        handle
    };
    let _ = SCOPES.set(Scopes {
        services: child("services"),
        feeds: child("feeds"),
        input: child("input"),
        jobs: child("jobs"),
        windows: child("windows"),
        popups: child("popups"),
        shell: child("shell"),
        drag: child("drag"),
    });
}

fn get(pick: fn(&Scopes) -> &fasync::ScopeHandle) -> fasync::ScopeHandle {
    SCOPES.get().map(|s| pick(s).clone()).unwrap_or_else(fasync::Scope::current)
}

/// `ServiceFs` and per-connection FIDL servers (`GraphicalPresenter`,
/// `WindowManager`, `WindowSelf`, `FocusObserver`, `AppActivator`, `Keyboard`,
/// `WindowGeometryRegistry`, legacy `fuchsia.session.window.Manager`).
pub(crate) fn services() -> fasync::ScopeHandle {
    get(|s| &s.services)
}

/// Long-lived watches (`Session.WatchState`, settings/theme/font feeds,
/// parent viewport layout watcher, idle tick, screen-power worker).
pub(crate) fn feeds() -> fasync::ScopeHandle {
    get(|s| &s.feeds)
}

/// Flatland event pump, keyboard listener, focus chain listener, mouse and
/// touch pumps.
pub(crate) fn input() -> fasync::ScopeHandle {
    get(|s| &s.input)
}

/// Bounded one-shot FIDL calls and timers that outlive any single surface
/// (`request_focus`, `Session.Lock`, `destroy_privileged_child`, `CloseApps`
/// tick, shell relaunch backoff timer, forwarded key-event sends).
pub(crate) fn jobs() -> fasync::ScopeHandle {
    get(|s| &s.jobs)
}

/// A new scope for one window (`ChildView`), cancelled when the window is
/// removed.
pub(crate) fn new_window(id: &str) -> fasync::Scope {
    get(|s| &s.windows).new_child_with_name(format!("window:{id}"))
}

/// A new scope for one popup (`PopupSurface`), cancelled when the popup is
/// removed.
pub(crate) fn new_popup(id: &str) -> fasync::Scope {
    get(|s| &s.popups).new_child_with_name(format!("popup:{id}"))
}

/// A new scope for one shell surface (`ShellSurface`), cancelled when the
/// surface dies or is torn down.
pub(crate) fn new_shell(name: &str) -> fasync::Scope {
    get(|s| &s.shell).new_child_with_name(format!("shell:{name}"))
}

/// A new scope for one drag session (`ActiveDrag`), cancelled when the drag
/// finishes or is cancelled.
pub(crate) fn new_drag(seq: u64) -> fasync::Scope {
    get(|s| &s.drag).new_child_with_name(format!("drag:{seq}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[fuchsia::test]
    async fn dropping_entity_scope_cancels_pending_local_task() {
        let dropped = Rc::new(Cell::new(false));
        struct Guard(Rc<Cell<bool>>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }

        let scope = new_window("test-tile");
        let guard = Guard(dropped.clone());
        scope.spawn_local(async move {
            let _g = guard;
            std::future::pending::<()>().await;
        });

        // Let the spawned task poll once and park on pending().
        fasync::Timer::new(fasync::MonotonicDuration::from_millis(1)).await;
        assert!(!dropped.get(), "task should still be alive while scope lives");

        drop(scope);
        fasync::Timer::new(fasync::MonotonicDuration::from_millis(1)).await;
        assert!(dropped.get(), "dropping entity scope must cancel its tasks");
    }
}
