// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! wgpu on Fuchsia without a platform surface: a process-wide device opened
//! with the Fuchsia extensions, and per-window swapchains of sysmem images
//! shared with Flatland (`documentation/w0_w3a_wgpu_backend.md`, W2).
//!
//! FIDL and ash; no windows, no iced. The runtime (`winit_fuchsia_runtime`,
//! `gpu` builds) owns the Flatland session, creates the images from
//! [`GpuSwapchain::import_token`] and presents with the acquire fences
//! [`GpuSwapchain::submit`] returns.

pub mod context;
pub mod slots;
pub mod swapchain;
pub mod sync;
pub mod sysmem;
pub mod vulkan_import;

pub use context::{ContextError, DeviceInfo, DeviceKind, DevicePolicy, GpuContext, classify};
pub use swapchain::{AcquireError, Frame, GpuSwapchain, IMAGE_COUNT, Submitted, SwapchainConfig};
pub use sync::SyncMode;
