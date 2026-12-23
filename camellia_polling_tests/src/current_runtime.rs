// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! DEBT10: compio-runtime's current-runtime slot, through compio's public
//! API (`documentation/debt10_compio_scoped_tls.md`, section 3.3). The cases
//! hold for any implementation of the slot: they ran against the
//! `scoped-tls` one before it was replaced.
//!
//! Fuchsia builds Rust with `-Cpanic=abort`, so a panic inside `enter` ends
//! the process: the slot's restore-on-unwind cannot be observed here and has
//! no case (`catch_unwind` never returns).

use std::cell::Cell;
use std::rc::Rc;

use compio::runtime::Runtime;

/// The runtime a handle refers to, comparable across clones.
fn identity(rt: &Runtime) -> *const () {
    std::ptr::from_ref(&**rt).cast()
}

fn current() -> Option<*const ()> {
    Runtime::try_with_current(identity).ok()
}

#[test]
fn enter_makes_the_runtime_current_and_leaving_clears_it() {
    let rt = Runtime::new().unwrap();
    assert_eq!(current(), None);
    rt.enter(|| assert_eq!(current(), Some(identity(&rt))));
    assert_eq!(current(), None);
}

#[test]
fn a_nested_enter_restores_the_outer_runtime() {
    let outer = Runtime::new().unwrap();
    let inner = Runtime::new().unwrap();
    outer.enter(|| {
        inner.enter(|| assert_eq!(current(), Some(identity(&inner))));
        assert_eq!(current(), Some(identity(&outer)));
        // `enter` and `with_current` inside `with_current`.
        Runtime::with_current(|rt| {
            assert_eq!(identity(rt), identity(&outer));
            inner.enter(|| Runtime::with_current(|rt| assert_eq!(identity(rt), identity(&inner))));
        });
        assert_eq!(current(), Some(identity(&outer)));
    });
    assert_eq!(current(), None);
}

#[test]
fn dropping_the_last_runtime_still_clears_its_scheduler() {
    struct SetOnDrop(Rc<Cell<bool>>);
    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    let dropped = Rc::new(Cell::new(false));
    let rt = Runtime::new().unwrap();
    let guard = SetOnDrop(dropped.clone());
    // Queued, never run: only the runtime's `Drop` (its scheduler's clear)
    // can drop it.
    rt.spawn(async move {
        let _guard = guard;
        std::future::pending::<()>().await;
    })
    .detach();
    assert!(!dropped.get());
    drop(rt);
    assert!(dropped.get(), "dropping the runtime left its queued task alive");
    assert_eq!(current(), None);
}

#[test]
#[should_panic(expected = "not in a compio runtime")]
fn with_current_outside_a_runtime_panics_with_compios_message() {
    Runtime::with_current(|_| ());
}
