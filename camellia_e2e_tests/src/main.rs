// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! T4: hermetic end-to-end tests for the window manager.
//!
//! Every case builds a fresh realm:
//!
//! ```text
//!   test (this component)
//!     realm_builder:<n>/
//!       ui        the platform's test UI stack: Scenic on a fake display,
//!                 scene_manager, the input pipeline, input-helper
//!       wm        the real camellia_wm, from the package this test was built with
//!       icons     camellia_icons (the WM and the puppets `use` its directory)
//!       scene     local: serves `fuchsia.session.scene.Manager` to the WM and
//!                 forwards `PresentRootView` to the stack's `GraphicalPresenter`
//!       settings  local: serves `camellia.settings.Config` -- the shipped
//!                 defaults under `test_overrides(scale)`
//!       commands  local: one `camellia.test.puppet.Controller` per puppet (T5a)
//!       intl      local: `fuchsia.intl.PropertyProvider`, when the case asks (N1)
//!       a, b, ..  camellia_test_puppet (T5), as many as the case asks for
//! ```
//!
//! The scene shim is why the WM needs no test mode. In a session it presents
//! its root view through `fuchsia.session.scene.Manager.PresentRootView`; the
//! test UI stack does not expose that protocol, but its `GraphicalPresenter`
//! (`//src/ui/testing/scene_provider`) does exactly that with the token it is
//! given, so one call bridges them.
//!
//! A case presents a puppet the way `element_manager` does, waits on facts --
//! the WM's (T2: `input/*`, `windows/by_id/*`) and the puppet's
//! (`root/puppet/*`) -- read in-process through the test's `ArchiveAccessor`,
//! and never sleeps for an outcome. Design:
//! documentation/t4_t5_hermetic_e2e.md.

/// The settings provider's pure store: the same deep merge the real
/// provider publishes, so a realm's configuration is "the shipped defaults
/// plus these deltas" exactly as B8's harness states its own.
#[allow(dead_code)]
#[path = "../../camellia_settings/src/store.rs"]
mod store;

mod chooser;
mod cursor;
mod dialogs;
mod helpers;
mod locale;
mod popups;
mod realm;
mod windows;
