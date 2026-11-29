// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C6 — who draws a window's titlebar, and what follows from the answer.
//!
//! Every libcosmic application draws its own headerbar. Without this, such a
//! window gets two: its own and the WM's. C6 suppresses the WM's, and gives
//! the strip's pixels back to the client rather than reserving a hidden one
//! (design decision 2).
//!
//! **Declared, never detected** (decision 1). The runtime *is* the toolkit
//! bootstrap, so it knows; a foreign application that never declares stays
//! server-decorated, which is the safe default because a window with no
//! titlebar and no headerbar cannot be moved or closed. An application that
//! declares `Csd` and then draws nothing has made its own bug, not one the WM
//! should try to detect.
//!
//! Two things deliberately do **not** follow from the answer: C5's accent ring
//! and C3's drop shadow stay for everyone. They are the WM's signature, its
//! input band and its depth cue — none of which is a decoration.
//!
//! **A third mode was added on 2026-08-29:** [`DecorationMode::None`], for a
//! **fullscreen** window, where the WM draws and reserves *nothing* — no title
//! strip, no gutter, no move band, no resize bands. It is not declared by
//! anyone; it is derived from the A6 state by [`effective`], and it is what
//! makes fullscreen mean what it says.
//!
//! Everything here is pure. Design:
//! [documentation/c6_csd_detection.md](../../../documentation/c6_csd_detection.md).

use crate::layout::WindowState;
use crate::render::hover::ChromeMetrics;

/// Who draws a window's titlebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DecorationMode {
    /// The window manager draws it. The default for anything that does not say
    /// otherwise.
    #[default]
    Ssd,
    /// The application draws it, and the window manager draws none.
    Csd,
    /// **Nobody** draws one, and the WM reserves no pixels and takes no input
    /// band at all — the client owns the whole cell, edge to edge.
    ///
    /// Never declared. Derived from the A6 state by [`effective`], for a
    /// **fullscreen** window: the WM's chrome is an admission that a window is
    /// a window among others, and a fullscreen window is not claiming to be.
    None,
}

impl DecorationMode {
    /// Whether the WM allocates and draws a title tile for this window.
    ///
    /// **This asks about the window's *declared* mode, not its effective one**
    /// — it drives tile *allocation and release*, which must not follow a
    /// transient state. A fullscreen SSD window keeps its tile (hidden) so that
    /// leaving fullscreen does not need an async re-allocation, which C6 §9
    /// already documents as unsupported on the live path.
    pub fn has_title_tile(self) -> bool {
        self == DecorationMode::Ssd
    }

    /// Whether the WM reserves any pixels or claims any input band on this
    /// window — the predicate every geometry and hit-test question reduces to.
    pub fn wm_owns_chrome(self) -> bool {
        self != DecorationMode::None
    }
}

/// The decoration mode that actually governs a window's **geometry and input**,
/// given what it declared and the A6 state it is in.
///
/// Fullscreen suppresses everything. Before this, a fullscreen SSD window kept
/// its 47 px title strip *and* the `floating_border` gutter on its other three
/// sides — and because C5 already gated the ring off for fullscreen, nothing
/// painted that gutter, so four pixels of **desktop** showed down each side and
/// along the bottom. That is the bug this function exists to fix, and it is a
/// good illustration of why the suppression has to be one derived answer rather
/// than a gate per surface: the ring gated itself off correctly and *that made
/// it worse*, because the reservation it was covering stayed behind.
pub fn effective(declared: DecorationMode, state: WindowState) -> DecorationMode {
    match state {
        WindowState::Fullscreen => DecorationMode::None,
        _ => declared,
    }
}

/// Parse a `camellia:decorations` annotation value.
///
/// `None` for anything unrecognised, so the caller falls back to the default
/// rather than guessing: a typo must not silently strip a window's only means
/// of being moved or closed.
pub fn parse_decorations(value: &str) -> Option<DecorationMode> {
    match value.trim().to_ascii_lowercase().as_str() {
        "csd" | "client" | "client_side" => Some(DecorationMode::Csd),
        "ssd" | "server" | "server_side" => Some(DecorationMode::Ssd),
        _ => None,
    }
}

/// Height of the WM's titlebar strip for a window in this mode — the inset the
/// client area starts below.
///
/// Zero for CSD: the client gets those pixels, which is the whole point.
pub fn title_strip_height(m: ChromeMetrics, d: DecorationMode) -> u32 {
    match d {
        DecorationMode::Ssd => m.title_bar_height,
        DecorationMode::Csd | DecorationMode::None => 0,
    }
}

/// Depth of the band at a window's top edge that drags the window.
///
/// For SSD that is the titlebar, unchanged. For CSD it is a thin band the WM
/// keeps over the client's own headerbar, because **a client cannot move
/// itself**: libcosmic's header-bar drag reaches `winit`'s `drag_window()`,
/// which the Fuchsia runtime does not implement. Without this band a
/// client-decorated window would be unmovable.
///
/// Both modes therefore obey one rule — top is move, sides and bottom are
/// resize — rather than CSD being a special case.
pub fn move_band(m: ChromeMetrics, d: DecorationMode) -> u32 {
    match d {
        DecorationMode::Ssd => m.title_bar_height,
        DecorationMode::Csd => m.csd_drag_band,
        // A fullscreen window has nowhere to be moved to, and a band here would
        // silently eat the top ten pixels of a video player's input.
        DecorationMode::None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §8.8.1 — the parse table. The unrecognised cases matter most: falling
    /// back to `Ssd` keeps a window movable, where guessing `Csd` on a typo
    /// would strip a foreign app of its only titlebar.
    #[test]
    fn decorations_parse_is_forgiving_but_never_guesses() {
        for (input, want) in [
            ("csd", Some(DecorationMode::Csd)),
            ("CSD", Some(DecorationMode::Csd)),
            ("  Csd \n", Some(DecorationMode::Csd)),
            ("client", Some(DecorationMode::Csd)),
            ("client_side", Some(DecorationMode::Csd)),
            ("ssd", Some(DecorationMode::Ssd)),
            ("SERVER_SIDE", Some(DecorationMode::Ssd)),
            ("", None),
            ("   ", None),
            ("client-side", None),
            ("true", None),
            ("csd!", None),
        ] {
            assert_eq!(parse_decorations(input), want, "input {input:?}");
        }
        // The fallback a `None` feeds is server-side.
        assert_eq!(DecorationMode::default(), DecorationMode::Ssd);
    }

    /// A fullscreen window gets **no WM chrome at all**, whatever it declared:
    /// no title strip, no move band. Both declared modes collapse to the same
    /// answer, which is the point — fullscreen is about the display, not about
    /// who draws a titlebar.
    #[test]
    fn decorations_fullscreen_suppresses_everything() {
        let m = ChromeMetrics::default();
        for declared in [DecorationMode::Ssd, DecorationMode::Csd] {
            let d = effective(declared, WindowState::Fullscreen);
            assert_eq!(d, DecorationMode::None, "declared={declared:?}");
            assert_eq!(title_strip_height(m, d), 0);
            assert_eq!(move_band(m, d), 0);
            assert!(!d.wm_owns_chrome());
        }
    }

    /// Every other state passes the declared mode straight through — including
    /// maximized and snapped, which keep their chrome and (since 2026-08-29)
    /// their rounded corners.
    #[test]
    fn decorations_only_fullscreen_is_effective_none() {
        use crate::layout::{SnapEdge, SnapFraction};
        let states = [
            WindowState::Normal,
            WindowState::Minimized,
            WindowState::Maximized,
            WindowState::Snapped(SnapEdge::Left, SnapFraction::Half),
            WindowState::Snapped(SnapEdge::Right, SnapFraction::Half),
        ];
        for state in states {
            for declared in [DecorationMode::Ssd, DecorationMode::Csd] {
                assert_eq!(effective(declared, state), declared, "{state:?} / {declared:?}");
            }
        }
    }

    /// The lifecycle predicate must stay keyed on the **declared** mode: a
    /// fullscreen SSD window keeps its title tile (hidden), because releasing
    /// it would make leaving fullscreen an async re-allocation, which C6 does
    /// not support on the live path.
    #[test]
    fn decorations_fullscreen_does_not_release_the_title_tile() {
        assert!(DecorationMode::Ssd.has_title_tile());
        assert!(!DecorationMode::None.has_title_tile());
        // The point: the *declared* mode is what the lifecycle asks.
        assert!(DecorationMode::Ssd.has_title_tile());
        assert!(!effective(DecorationMode::Ssd, WindowState::Fullscreen).has_title_tile());
    }

    /// §8.8.2 — CSD gets the strip's pixels back; SSD is untouched.
    #[test]
    fn decorations_csd_gives_the_title_strip_back_to_the_client() {
        let m = ChromeMetrics::default();
        assert_eq!(title_strip_height(m, DecorationMode::Ssd), m.title_bar_height);
        assert_eq!(title_strip_height(m, DecorationMode::Csd), 0);
        assert!(DecorationMode::Ssd.has_title_tile());
        assert!(!DecorationMode::Csd.has_title_tile());
    }

    /// A CSD window must still be movable, and by a band as deep as the ones
    /// that resize it — otherwise the top edge is either dead or a resize
    /// target the user cannot escape.
    #[test]
    fn decorations_csd_keeps_a_move_band_as_deep_as_its_resize_bands() {
        let m = ChromeMetrics::default();
        assert_eq!(move_band(m, DecorationMode::Ssd), m.title_bar_height);
        let csd = move_band(m, DecorationMode::Csd);
        assert!(csd > 0, "a CSD window with no move band cannot be moved");
        assert_eq!(csd, m.grab_band(), "the top band should match the side bands");
        // And it is always shallower than an SSD titlebar, or it would eat
        // more of the client than the strip it replaced.
        assert!(csd < m.title_bar_height);
    }
}
