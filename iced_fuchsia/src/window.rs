// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `FuchsiaWindow` owns the Flatland session and the input channels
//! that Scenic hands us through `view_bound_protocols` when we call
//! `CreateView2`. It is constructed once per `CreateView2` invocation —
//! Scene Manager calls `fuchsia.ui.app.ViewProvider.CreateView2` on us,
//! and we route the args into here.
//!
//! Reference: `//src/lib/ui/carnelian/src/view/strategies/flatland.rs`
//! (see `create_parent_viewport_watcher`).

use crate::error::{Error, Result};
use fidl::endpoints::{create_endpoints, create_proxy};
use fidl_fuchsia_ui_app::CreateView2Args;
use fidl_fuchsia_ui_composition as flatland;
use fidl_fuchsia_ui_pointer::{MouseSourceProxy, TouchSourceProxy};
use fidl_fuchsia_ui_views::ViewRef;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_scenic::ViewRefPair;

/// The transform id we attach all rendered content to. Mirrors
/// Carnelian's `TRANSFORM_ID = TransformId { value: 1 }`.
pub(crate) const ROOT_TRANSFORM_ID: flatland::TransformId = flatland::TransformId { value: 1 };

/// Everything the rest of `iced_fuchsia` needs to talk to Scenic for a
/// single view.
pub struct FuchsiaWindow {
    pub flatland: flatland::FlatlandProxy,
    pub allocator: flatland::AllocatorProxy,
    pub parent_viewport_watcher: flatland::ParentViewportWatcherProxy,
    pub touch_source: TouchSourceProxy,
    pub mouse_source: MouseSourceProxy,
    /// The `ViewRef` we pass to `Keyboard.add_listener`. Must be the same
    /// one we put into `ViewIdentityOnCreation` in `create_view2` —
    /// otherwise Scenic delivers no key events.
    pub view_ref: ViewRef,
    /// Initial size. The real size comes from the first `get_layout`
    /// response on `parent_viewport_watcher` — see `event_loop.rs`.
    pub width: u32,
    pub height: u32,
}

impl FuchsiaWindow {
    /// Build the `raw_window_handle::FuchsiaWindowHandle` that softbuffer
    /// (and any other raw-window-handle consumer) will receive. Carries
    /// the view's `ViewRef` koid as the identifying token.
    pub fn raw_window_handle(&self) -> raw_window_handle::FuchsiaWindowHandle {
        let koid =
            self.view_ref.reference.as_handle_ref().koid().map(|k| k.raw_koid()).unwrap_or(0);
        raw_window_handle::FuchsiaWindowHandle::new(koid)
    }

    /// Matching display handle.
    pub fn raw_display_handle(&self) -> raw_window_handle::FuchsiaDisplayHandle {
        raw_window_handle::FuchsiaDisplayHandle::new()
    }
}

impl FuchsiaWindow {
    /// Set up a Flatland session, create the view, and bind the input
    /// protocols. Called from `event_loop::run` once we've received
    /// `CreateView2Args` over the `ViewProvider` channel.
    pub async fn new(args: CreateView2Args, debug_name: &str) -> Result<Self> {
        let flatland = connect_to_protocol::<flatland::FlatlandMarker>().map_err(Error::Connect)?;
        flatland.set_debug_name(debug_name)?;

        let allocator =
            connect_to_protocol::<flatland::AllocatorMarker>().map_err(Error::Connect)?;

        // Mirror Carnelian: create a root transform and set it as root.
        flatland.create_transform(&ROOT_TRANSFORM_ID)?;
        flatland.set_root_transform(&ROOT_TRANSFORM_ID)?;

        let view_creation_token =
            args.view_creation_token.ok_or(Error::MissingViewCreationToken)?;

        // Build view-bound protocol endpoints. Carnelian only attaches
        // these when `Config::input` is true; we always want input.
        let (parent_viewport_watcher, parent_viewport_server) =
            create_proxy::<flatland::ParentViewportWatcherMarker>();
        let (touch_client, touch_server) = create_endpoints();
        let (mouse_client, mouse_server) = create_endpoints();

        let viewref_pair = ViewRefPair::new()
            .map_err(|e| Error::SurfaceCreationFailed(format!("ViewRefPair::new: {e}")))?;
        let view_ref = fuchsia_scenic::duplicate_view_ref(&viewref_pair.view_ref)
            .map_err(|e| Error::SurfaceCreationFailed(format!("duplicate_view_ref: {e}")))?;
        let view_identity = fidl_fuchsia_ui_views::ViewIdentityOnCreation::from(viewref_pair);

        let view_bound_protocols = flatland::ViewBoundProtocols {
            touch_source: Some(touch_server),
            mouse_source: Some(mouse_server),
            // No `view_ref_focused`: a window-manager child is never the
            // resting Scenic focus (A11), so it never fired. Focus comes from
            // `camellia.window/WindowSelf.WatchFocused` instead (B32).
            ..Default::default()
        };

        flatland.create_view2(
            view_creation_token,
            view_identity,
            view_bound_protocols,
            parent_viewport_server,
        )?;

        Ok(Self {
            flatland,
            allocator,
            parent_viewport_watcher,
            touch_source: touch_client.into_proxy(),
            mouse_source: mouse_client.into_proxy(),
            view_ref,
            // Sensible defaults; the parent viewport will overwrite via
            // a SizeChanged message on the first layout response.
            width: 1280,
            height: 800,
        })
    }
}
