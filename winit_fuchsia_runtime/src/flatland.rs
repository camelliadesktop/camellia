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
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

pub(crate) const ROOT_TRANSFORM_ID: flatland::TransformId = flatland::TransformId { value: 1 };

/// BR2: the transform that carries the window's picture once a child view is
/// embedded *under* it (`shell::embed_interactive_child_viewport_under`).
///
/// Flatland draws a transform's own content before its children, so a child
/// view of the root always covers the picture while the picture is the root's
/// content. Moved onto this child of the root, kept last, the picture covers
/// the views beneath it, and the app's own overlays (menus, tooltips) draw
/// over them; the app leaves the view's slot transparent.
pub(crate) const PICTURE_TRANSFORM_ID: flatland::TransformId = flatland::TransformId { value: 2 };

/// Where the window's picture is, [`Picture`]'s state.
const PICTURE_ON_ROOT: u8 = 0;
/// Lifted: [`PICTURE_TRANSFORM_ID`] exists and is the root's last child, but
/// the root still shows the previous frame until the next present moves it.
const PICTURE_LIFTING: u8 = 1;
const PICTURE_LIFTED: u8 = 2;

/// BR2: which transform shows this window's picture. Shared between the
/// render thread (every present) and the worker (embedding a child view).
#[derive(Clone, Default)]
pub struct Picture(Arc<AtomicU8>);

impl Picture {
    /// Show `content` as the window's picture (`ContentId { value: 0 }`
    /// shows none, before its images are released).
    pub(crate) fn show(
        &self,
        flatland: &flatland::FlatlandProxy,
        content: &flatland::ContentId,
    ) -> Result<(), fidl::Error> {
        match self.0.load(Ordering::Acquire) {
            PICTURE_ON_ROOT => flatland.set_content(&ROOT_TRANSFORM_ID, content),
            PICTURE_LIFTING => {
                // In one batch: the picture appears above the children as it
                // leaves the root, so no frame shows neither.
                flatland.set_content(&PICTURE_TRANSFORM_ID, content)?;
                flatland.set_content(&ROOT_TRANSFORM_ID, &flatland::ContentId { value: 0 })?;
                self.0.store(PICTURE_LIFTED, Ordering::Release);
                Ok(())
            }
            _ => flatland.set_content(&PICTURE_TRANSFORM_ID, content),
        }
    }

    /// Put the picture above every child of the root added so far. The first
    /// call creates its transform; a later one moves it back to the top,
    /// after another child view was added.
    pub(crate) fn lift(&self, flatland: &flatland::FlatlandProxy) {
        if self.0.load(Ordering::Acquire) == PICTURE_ON_ROOT {
            let _ = flatland.create_transform(&PICTURE_TRANSFORM_ID);
            let _ = flatland.add_child(&ROOT_TRANSFORM_ID, &PICTURE_TRANSFORM_ID);
            self.0.store(PICTURE_LIFTING, Ordering::Release);
        } else {
            let _ = flatland.remove_child(&ROOT_TRANSFORM_ID, &PICTURE_TRANSFORM_ID);
            let _ = flatland.add_child(&ROOT_TRANSFORM_ID, &PICTURE_TRANSFORM_ID);
        }
    }
}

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
    /// BR2: which transform shows the window's picture.
    pub picture: Picture,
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
            picture: Picture::default(),
        })
    }
}
