// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! SEC2: the views this process owns, by koid -- each one's `ViewRef` (a
//! duplicate; the window keeps its own).
//!
//! A view's `ViewRef` is the proof of owning it: `camellia.window.WindowSelf`
//! acts on the view whose `ViewRef` a call carries, and `camellia.clipboard`
//! (B36) asks for the caller's on every call. A view is registered where it
//! is made (`flatland::FuchsiaWindow::new`), before anything can call on its
//! behalf, and forgotten when its window goes.
//!
//! [`view_ref`] answers only for this process's own views: a koid it does not
//! own has no `ViewRef` here, so a call naming one is never sent.

use fidl_fuchsia_ui_views as views;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

static VIEWS: LazyLock<Mutex<HashMap<u64, views::ViewRef>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The session's window (or shell surface), once known: the clipboard's
/// fallback caller.
static MAIN: AtomicU64 = AtomicU64::new(0);

/// The koid of a `ViewRef`: the view it names.
pub fn koid_of(view_ref: &views::ViewRef) -> Option<u64> {
    view_ref.reference.koid().ok().map(|k| k.raw_koid())
}

/// A view this process has just made. Its koid, or `None` if the `ViewRef`
/// could not be kept (logged).
pub(crate) fn register(view_ref: &views::ViewRef) -> Option<u64> {
    let koid = koid_of(view_ref)?;
    match fuchsia_scenic::duplicate_view_ref(view_ref) {
        Ok(dup) => {
            VIEWS.lock().unwrap().insert(koid, dup);
            Some(koid)
        }
        Err(e) => {
            log::warn!("SEC2: cannot keep view {koid}'s ViewRef ({e:?}); it cannot be named");
            None
        }
    }
}

/// The process's session window: the clipboard's caller when no window of
/// this process has focus.
pub(crate) fn set_main(koid: u64) {
    MAIN.store(koid, Ordering::Relaxed);
}

pub(crate) fn main_koid() -> u64 {
    MAIN.load(Ordering::Relaxed)
}

/// A view is gone: its `ViewRef` is dropped (B36 §8: kept no longer than
/// needed).
pub(crate) fn forget(koid: u64) {
    VIEWS.lock().unwrap().remove(&koid);
}

pub(crate) fn owns(koid: u64) -> bool {
    VIEWS.lock().unwrap().contains_key(&koid)
}

/// A fresh duplicate of view `koid`'s `ViewRef`, to send in a call; `None`
/// for a view this process does not own (or a duplicate that failed, which
/// is logged).
pub fn view_ref(koid: u64) -> Option<views::ViewRef> {
    let guard = VIEWS.lock().unwrap();
    let held = guard.get(&koid)?;
    match fuchsia_scenic::duplicate_view_ref(held) {
        Ok(dup) => Some(dup),
        Err(e) => {
            log::warn!("SEC2: cannot duplicate view {koid}'s ViewRef ({e:?})");
            None
        }
    }
}

/// [`view_ref`] for a `WindowSelf` call, logging why `what` is not sent
/// when there is none.
pub fn for_call(koid: u64, what: &str) -> Option<views::ViewRef> {
    let view_ref = view_ref(koid);
    if view_ref.is_none() {
        log::warn!("SEC2: no ViewRef for view {koid}; {what} not sent");
    }
    view_ref
}

#[cfg(test)]
mod tests {
    use super::*;

    #[fuchsia::test]
    fn a_registered_view_is_named_by_duplicates_until_forgotten() {
        let pair = fuchsia_scenic::ViewRefPair::new().unwrap();
        let koid = register(&pair.view_ref).unwrap();
        assert_eq!(Some(koid), koid_of(&pair.view_ref));
        assert!(owns(koid));
        let dup = view_ref(koid).unwrap();
        assert_eq!(koid_of(&dup), Some(koid), "a duplicate names the same view");
        forget(koid);
        assert!(!owns(koid));
        assert!(view_ref(koid).is_none());
    }

    #[fuchsia::test]
    fn a_view_this_process_never_made_has_no_view_ref() {
        let other = fuchsia_scenic::ViewRefPair::new().unwrap();
        let koid = koid_of(&other.view_ref).unwrap();
        assert!(view_ref(koid).is_none());
        assert!(view_ref(0).is_none());
    }
}
