// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G4b: the cursor a window asks the window manager for.
//!
//! iced decides a `mouse::Interaction` every frame (a text input answers
//! `Text`, a link `Pointer`) and hands it to winit as a `CursorIcon`, or hides
//! the cursor. winit-fuchsia forwards both calls here; this keeps the two
//! together and sends `camellia.window/WindowSelf.SetCursor` only when the
//! answer changes. The window manager draws the shape from its own theme --
//! Wayland's cursor-shape-v1 model (documentation/g4b_app_cursor_shapes.md).

use fidl_camellia_window as fwin;
use winit_core::cursor::CursorIcon;

/// What a window wants as its cursor, and what was last sent.
#[derive(Debug)]
pub struct CursorWanted {
    icon: CursorIcon,
    visible: bool,
    sent: Option<Option<CursorIcon>>,
}

impl Default for CursorWanted {
    fn default() -> Self {
        Self { icon: CursorIcon::Default, visible: true, sent: None }
    }
}

impl CursorWanted {
    /// The application set a shape. Returns what to send, if it changed.
    pub fn set_icon(&mut self, icon: CursorIcon) -> Option<fwin::Cursor> {
        self.icon = icon;
        self.settle()
    }

    /// The application showed or hid the cursor. Showing it again restores
    /// the icon it last set.
    pub fn set_visible(&mut self, visible: bool) -> Option<fwin::Cursor> {
        self.visible = visible;
        self.settle()
    }

    /// The send failed: send the current answer again next time.
    pub fn unsent(&mut self) {
        self.sent = None;
    }

    fn settle(&mut self) -> Option<fwin::Cursor> {
        let wanted = self.visible.then_some(self.icon);
        if self.sent == Some(wanted) {
            return None;
        }
        self.sent = Some(wanted);
        Some(to_fidl(wanted))
    }
}

/// `None` is no cursor. winit's `CursorIcon` and the wire enum are the same
/// set (CSS's keywords, Wayland's cursor-shape-v1); a shape a newer winit
/// adds is the arrow.
pub fn to_fidl(icon: Option<CursorIcon>) -> fwin::Cursor {
    use fwin::CursorShape as S;
    let Some(icon) = icon else { return fwin::Cursor::Hidden(fwin::Hidden) };
    fwin::Cursor::Shape(match icon {
        CursorIcon::Default => S::Default,
        CursorIcon::ContextMenu => S::ContextMenu,
        CursorIcon::Help => S::Help,
        CursorIcon::Pointer => S::Pointer,
        CursorIcon::Progress => S::Progress,
        CursorIcon::Wait => S::Wait,
        CursorIcon::Cell => S::Cell,
        CursorIcon::Crosshair => S::Crosshair,
        CursorIcon::Text => S::Text,
        CursorIcon::VerticalText => S::VerticalText,
        CursorIcon::Alias => S::Alias,
        CursorIcon::Copy => S::Copy,
        CursorIcon::Move => S::Move,
        CursorIcon::NoDrop => S::NoDrop,
        CursorIcon::NotAllowed => S::NotAllowed,
        CursorIcon::Grab => S::Grab,
        CursorIcon::Grabbing => S::Grabbing,
        CursorIcon::EResize => S::EResize,
        CursorIcon::NResize => S::NResize,
        CursorIcon::NeResize => S::NeResize,
        CursorIcon::NwResize => S::NwResize,
        CursorIcon::SResize => S::SResize,
        CursorIcon::SeResize => S::SeResize,
        CursorIcon::SwResize => S::SwResize,
        CursorIcon::WResize => S::WResize,
        CursorIcon::EwResize => S::EwResize,
        CursorIcon::NsResize => S::NsResize,
        CursorIcon::NeswResize => S::NeswResize,
        CursorIcon::NwseResize => S::NwseResize,
        CursorIcon::ColResize => S::ColResize,
        CursorIcon::RowResize => S::RowResize,
        CursorIcon::AllScroll => S::AllScroll,
        CursorIcon::ZoomIn => S::ZoomIn,
        CursorIcon::ZoomOut => S::ZoomOut,
        CursorIcon::DndAsk => S::DndAsk,
        CursorIcon::AllResize => S::AllResize,
        _ => S::Default,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(s: fwin::CursorShape) -> Option<fwin::Cursor> {
        Some(fwin::Cursor::Shape(s))
    }

    #[test]
    fn only_changes_are_sent_and_showing_restores_the_icon() {
        let mut c = CursorWanted::default();
        assert_eq!(c.set_icon(CursorIcon::Text), shape(fwin::CursorShape::Text));
        assert_eq!(c.set_icon(CursorIcon::Text), None, "unchanged");
        assert_eq!(c.set_visible(false), Some(fwin::Cursor::Hidden(fwin::Hidden)));
        assert_eq!(c.set_icon(CursorIcon::Pointer), None, "hidden: nothing new to show");
        assert_eq!(c.set_visible(true), shape(fwin::CursorShape::Pointer));
        c.unsent();
        assert_eq!(c.set_icon(CursorIcon::Pointer), shape(fwin::CursorShape::Pointer), "resent");
    }

    /// The first answer is always sent, the arrow included: the window
    /// manager knows nothing until then.
    #[test]
    fn the_first_answer_is_sent() {
        let mut c = CursorWanted::default();
        assert_eq!(c.set_icon(CursorIcon::Default), shape(fwin::CursorShape::Default));
    }

    /// Every winit icon maps to the wire shape of the same name: the table
    /// is total, and the wire value is Wayland's.
    #[test]
    fn the_mapping_is_by_name() {
        let pairs = [
            (CursorIcon::Default, 1),
            (CursorIcon::Text, 9),
            (CursorIcon::Pointer, 4),
            (CursorIcon::NwseResize, 29),
            (CursorIcon::DndAsk, 35),
            (CursorIcon::AllResize, 36),
        ];
        for (icon, wire) in pairs {
            let fwin::Cursor::Shape(s) = to_fidl(Some(icon)) else { panic!("{icon:?}") };
            assert_eq!(s.into_primitive(), wire, "{icon:?}");
            assert_eq!(format!("{s:?}"), format!("{icon:?}"), "same name");
        }
        assert_eq!(to_fidl(None), fwin::Cursor::Hidden(fwin::Hidden));
    }
}
