// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Camellia's layout engine — a Fuchsia-agnostic, unit-tested model of
//! the tiling + floating hybrid, modeled on cosmic-comp's `src/shell/`
//! separation.
//!
//! - [`tiling`] — the BSP dwindle tree (the original `bsp.rs`).
//! - [`floating`] — a free-placement, z-ordered layer.
//! - [`states`] — the window-state machine (minimize/maximize/fullscreen/
//!   restore + edge-snap), pure geometry math (ROADMAP A6).
//! - [`mru`] — the most-recently-used focus order behind `Mod+Tab`
//!   (ROADMAP A13).
//! - [`shell`] — anchored shell surfaces with exclusive zones (ROADMAP E1):
//!   placement, work-area struts, config diffing and relaunch backoff.
//! - [`stacking`] — the layer-band z-order model (ROADMAP A7): app windows
//!   live in the `App` band; shell surfaces slot above/below without being
//!   occluded by app windows.
//! - [`workspace`] — a [`workspace::Workspace`] pairing one tiling layout
//!   with one floating layout, tracking each window's
//!   [`workspace::WindowMode`], [`states::WindowState`], and shared focus,
//!   and exposing the single [`workspace::Workspace::arrange`] entry point.
//!
//! `main.rs` owns all Flatland/FIDL state and drives this model; the
//! model itself performs no I/O so it is fully testable off-device
//! (`fx test camellia_wm_tests`).

pub mod annotations;
pub mod autohide;
pub mod closing;
pub mod drag;
pub mod floating;
pub mod hosted;
pub mod intl_gate;
pub mod mru;
pub mod popup;
pub mod shell;
pub mod stacking;
pub mod states;
pub mod tiling;
pub mod transients;
pub mod workspace;
pub mod workspace_set;

pub use stacking::Layer;
pub use states::{SnapEdge, SnapFraction, WindowState};
pub use tiling::{Dir, Rect, TileId};
pub use workspace::{WindowMode, Workspace};
pub use workspace_set::WorkspaceSet;

/// The arrangement of one window, produced by
/// [`workspace::Workspace::arrange`]. `rect` is the window's full cell
/// (chrome included); `main.rs` insets it for the child viewport. `z` is
/// the intra-band stacking order (only meaningful for floating windows;
/// tiled windows never overlap and report `0`). `layer` is the window's
/// stacking band (A7); the returned vector is ordered bottom-to-top
/// **across** bands (by [`Layer::rank`] first, intra-band z second), so
/// its order is the authoritative paint/attach order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    pub id: TileId,
    pub rect: Rect,
    pub mode: WindowMode,
    pub layer: Layer,
    pub z: u32,
    pub focused: bool,
}
