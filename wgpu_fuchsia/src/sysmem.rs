// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The sysmem2 collection behind a swapchain (§4.4 steps 1-2): one token for
//! Vulkan and, when there is a compositor, a duplicate registered with
//! Flatland's allocator. sysmem then settles format, tiling and placement
//! between the two; nothing here assumes a driver.

use anyhow::{Context as _, anyhow};
use fidl::endpoints::{ClientEnd, Proxy as _, create_endpoints};
use fidl_fuchsia_sysmem2 as fsysmem2;
use fidl_fuchsia_ui_composition as fland;
use fuchsia_component::client::connect_to_protocol;

/// The tokens one swapchain's collection needs.
pub struct CollectionTokens {
    /// For `vkCreateBufferCollectionFUCHSIA`.
    pub vulkan: ClientEnd<fsysmem2::BufferCollectionTokenMarker>,
    /// For `Flatland.CreateImage`; `None` without a compositor (tests).
    pub import: Option<fland::BufferCollectionImportToken>,
}

/// Allocates a shared collection named `name` and, if `flatland` is given,
/// registers it there. Returns once every participant is known to sysmem, so
/// the Vulkan driver (which binds the token on its own sysmem connection) can
/// take it.
pub async fn shared_collection(
    name: &str,
    flatland: Option<&fland::AllocatorProxy>,
) -> Result<CollectionTokens, anyhow::Error> {
    let allocator =
        connect_to_protocol::<fsysmem2::AllocatorMarker>().context("fuchsia.sysmem2.Allocator")?;
    let me = fuchsia_runtime::process_self();
    let _ = allocator.set_debug_client_info(&fsysmem2::AllocatorSetDebugClientInfoRequest {
        name: me.get_name().ok().map(|n| n.to_string()),
        id: me.koid().ok().map(|k| k.raw_koid()),
        ..Default::default()
    });

    let (token, token_server) = create_endpoints::<fsysmem2::BufferCollectionTokenMarker>();
    allocator.allocate_shared_collection(fsysmem2::AllocatorAllocateSharedCollectionRequest {
        token_request: Some(token_server),
        ..Default::default()
    })?;
    let token = token.into_proxy();
    token.set_name(&fsysmem2::NodeSetNameRequest {
        // Above the drivers' own names, as the CPU path's surface does.
        priority: Some(100),
        name: Some(name.into()),
        ..Default::default()
    })?;

    let flatland_token = if flatland.is_some() {
        let (dup, dup_server) = create_endpoints::<fsysmem2::BufferCollectionTokenMarker>();
        token.duplicate(fsysmem2::BufferCollectionTokenDuplicateRequest {
            rights_attenuation_mask: Some(fidl::Rights::SAME_RIGHTS),
            token_request: Some(dup_server),
            ..Default::default()
        })?;
        Some(dup)
    } else {
        None
    };
    // sysmem must have seen the duplicate (and the token itself) before
    // either is handed to another process or driver.
    token.sync().await.context("BufferCollectionToken.Sync")?;

    let import = match (flatland, flatland_token) {
        (Some(flatland), Some(flatland_token)) => {
            let tokens = fuchsia_scenic::BufferCollectionTokenPair::new();
            flatland
                .register_buffer_collection(fland::RegisterBufferCollectionArgs {
                    export_token: Some(tokens.export_token),
                    buffer_collection_token2: Some(flatland_token),
                    ..Default::default()
                })
                .await
                .context("RegisterBufferCollection")?
                .map_err(|e| anyhow!("RegisterBufferCollection: {e:?}"))?;
            Some(tokens.import_token)
        }
        _ => None,
    };

    let vulkan = ClientEnd::new(
        token.into_channel().map_err(|_| anyhow!("token still in use"))?.into_zx_channel(),
    );
    Ok(CollectionTokens { vulkan, import })
}
