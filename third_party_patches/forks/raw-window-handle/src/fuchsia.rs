// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Fuchsia variant for raw-window-handle. Added as part of Camellia's
// Fuchsia support for softbuffer + iced. See //src/camellia/iced_fuchsia/ and
// //src/camellia/third_party_patches/README.md.

use super::DisplayHandle;

/// Raw display handle for Fuchsia.
///
/// Fuchsia has no global display object. Each component connects
/// directly to `fuchsia.ui.composition.Flatland`, so this struct carries
/// no fields.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FuchsiaDisplayHandle {}

impl FuchsiaDisplayHandle {
    /// Create a new empty Fuchsia display handle.
    pub fn new() -> Self {
        Self {}
    }
}

impl DisplayHandle<'static> {
    /// Create a Fuchsia-based display handle.
    ///
    /// As no data is borrowed, this is safe to construct.
    pub fn fuchsia() -> Self {
        // SAFETY: No data is borrowed.
        unsafe { Self::borrow_raw(FuchsiaDisplayHandle::new().into()) }
    }
}

/// Raw window handle for a Fuchsia Flatland view.
///
/// Carries the koid of the view's `ViewRef` (the one created via
/// `fidl_fuchsia_ui_views::ViewIdentityOnCreation::from(viewref_pair)`
/// and passed to `Flatland::CreateView2`). The koid uniquely identifies
/// the view across the component boundary; consumer crates (e.g.
/// softbuffer's Fuchsia backend) use it to verify or look up the
/// associated session via their own FIDL channel.
///
/// This handle does **not** own any FIDL channels. The Flatland session
/// must be obtained separately via
/// `fuchsia_component::client::connect_to_protocol`.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FuchsiaWindowHandle {
    /// koid of the `ViewRef` created via `ViewIdentityOnCreation` and
    /// passed to `Flatland::CreateView2`.
    pub view_ref_koid: u64,
}

impl FuchsiaWindowHandle {
    /// Create a new handle to a Fuchsia Flatland view.
    pub fn new(view_ref_koid: u64) -> Self {
        Self { view_ref_koid }
    }
}
