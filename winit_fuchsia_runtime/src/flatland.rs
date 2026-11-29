// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use fidl::endpoints::{create_endpoints, create_proxy};
use fidl_fuchsia_ui_app::CreateView2Args;
use fidl_fuchsia_ui_composition as flatland;
use fidl_fuchsia_ui_pointer::{MouseSourceProxy, TouchSourceProxy};
use fidl_fuchsia_ui_views::{ViewRef, ViewRefFocusedProxy};
use fuchsia_component::client::connect_to_protocol;
use fuchsia_scenic::ViewRefPair;

pub(crate) const ROOT_TRANSFORM_ID: flatland::TransformId = flatland::TransformId { value: 1 };

pub struct FuchsiaWindow {
    pub flatland: flatland::FlatlandProxy,
    pub allocator: flatland::AllocatorProxy,
    pub parent_viewport_watcher: flatland::ParentViewportWatcherProxy,
    pub touch_source: TouchSourceProxy,
    pub mouse_source: MouseSourceProxy,
    pub view_ref_focused: ViewRefFocusedProxy,
    pub view_ref: ViewRef,
    pub width: u32,
    pub height: u32,
}

impl FuchsiaWindow {
    pub async fn new(args: CreateView2Args, debug_name: &str) -> Result<Self, anyhow::Error> {
        let flatland = connect_to_protocol::<flatland::FlatlandMarker>()?;
        flatland.set_debug_name(debug_name)?;

        let allocator = connect_to_protocol::<flatland::AllocatorMarker>()?;

        flatland.create_transform(&ROOT_TRANSFORM_ID)?;
        flatland.set_root_transform(&ROOT_TRANSFORM_ID)?;

        let view_creation_token = args
            .view_creation_token
            .ok_or_else(|| anyhow::anyhow!("Missing view_creation_token"))?;

        let (parent_viewport_watcher, parent_viewport_server) =
            create_proxy::<flatland::ParentViewportWatcherMarker>();
        let (touch_client, touch_server) = create_endpoints();
        let (mouse_client, mouse_server) = create_endpoints();
        let (view_ref_focused_client, view_ref_focused_server) = create_endpoints();

        let viewref_pair =
            ViewRefPair::new().map_err(|e| anyhow::anyhow!("ViewRefPair::new: {e}"))?;
        let view_ref = fuchsia_scenic::duplicate_view_ref(&viewref_pair.view_ref)
            .map_err(|e| anyhow::anyhow!("duplicate_view_ref: {e}"))?;
        // SEC2: known to the process before anything can call on its behalf.
        crate::views::register(&view_ref);
        let view_identity = fidl_fuchsia_ui_views::ViewIdentityOnCreation::from(viewref_pair);

        let view_bound_protocols = flatland::ViewBoundProtocols {
            touch_source: Some(touch_server),
            mouse_source: Some(mouse_server),
            view_ref_focused: Some(view_ref_focused_server),
            ..Default::default()
        };

        flatland.create_view2(
            view_creation_token,
            view_identity,
            view_bound_protocols,
            parent_viewport_server,
        )?;

        let parent_viewport_watcher = parent_viewport_watcher;
        let mut width = 1280;
        let mut height = 800;
        match parent_viewport_watcher.get_layout().await {
            Ok(info) => {
                if let Some(size) = info.logical_size {
                    if size.width > 0 && size.height > 0 {
                        width = size.width;
                        height = size.height;
                    }
                }
            }
            Err(e) => {
                log::warn!("Failed to get initial layout: {:?}", e);
            }
        }

        Ok(Self {
            flatland,
            allocator,
            parent_viewport_watcher,
            touch_source: touch_client.into_proxy(),
            mouse_source: mouse_client.into_proxy(),
            view_ref_focused: view_ref_focused_client.into_proxy(),
            view_ref,
            width,
            height,
        })
    }
}
