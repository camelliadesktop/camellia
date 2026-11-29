// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Translate the internal `InputMessage` enum into `iced_core::Event`s.
//!
//! iced's event surface is winit-derived: every mouse button press carries
//! the *current* cursor position implicitly (via `mouse::Cursor`, passed
//! to `UserInterface::update`), and modifiers are tracked via a separate
//! `ModifiersChanged` event rather than embedded in each key event. We
//! adapt by keeping a small state struct that remembers cursor position
//! and last-seen modifiers, then emit zero, one, or two iced events per
//! `InputMessage` (e.g. a key press with new modifiers emits both a
//! `ModifiersChanged` and a `KeyPressed`).
//!
//! For HID usages that map to named iced keys, we translate via the table
//! in `hid_to_named`. Anything else falls back to
//! `Key::Character(code_point)` if a code-point came through, or
//! `Key::Unidentified`.

use crate::input::{InputMessage, KeyPhase, Modifiers, TouchPhase};
use iced_core::Point;
use iced_core::event::Event;
use iced_core::keyboard::{self, Key, Location, Modifiers as IcedModifiers, key as iced_key};
use iced_core::mouse::{self, Button, ScrollDelta};
use iced_core::touch::{self, Finger};

/// Cursor + modifier bookkeeping for the translator. One per running view.
#[derive(Debug)]
pub struct IcedInputState {
    pub cursor: Point,
    pub cursor_available: bool,
    /// G1: the desktop's UI scale. Pointer samples arrive in **device**
    /// pixels; iced lays out in logical ones, so every position is divided by
    /// this on the way in. 1.0 leaves the arithmetic exactly as it was.
    pub scale: f32,
    pub focused: bool,
    last_modifiers: IcedModifiers,
}

impl Default for IcedInputState {
    fn default() -> Self {
        Self::with_scale(1.0)
    }
}

impl IcedInputState {
    pub fn new() -> Self {
        Self::default()
    }

    /// G1: a translator for a desktop at `scale`. An unusable factor falls
    /// back to 1.0 rather than dividing every pointer sample by zero.
    pub fn with_scale(scale: f32) -> Self {
        Self {
            cursor: Point::ORIGIN,
            cursor_available: false,
            scale: if scale.is_finite() && scale > 0.0 { scale } else { 1.0 },
            focused: false,
            last_modifiers: IcedModifiers::default(),
        }
    }

    /// G1: a point in **logical** coordinates, from a device-pixel sample.
    fn point(&self, x: f32, y: f32) -> Point {
        if self.scale == 1.0 {
            Point::new(x, y)
        } else {
            Point::new(x / self.scale, y / self.scale)
        }
    }

    /// Current iced `mouse::Cursor`. Used as the `cursor` argument to
    /// `UserInterface::update` / `draw`.
    pub fn iced_cursor(&self) -> mouse::Cursor {
        if self.cursor_available {
            mouse::Cursor::Available(self.cursor)
        } else {
            mouse::Cursor::Unavailable
        }
    }
}

/// Translate one `InputMessage` into zero, one, or two iced events. Also
/// updates `state` so callers can read the current cursor before passing
/// the events to `UserInterface::update`.
pub fn to_iced_events(msg: &InputMessage, state: &mut IcedInputState) -> Vec<Event> {
    match msg {
        InputMessage::CursorMoved { x, y } => {
            state.cursor = state.point(*x, *y);
            state.cursor_available = true;
            vec![Event::Mouse(mouse::Event::CursorMoved { position: state.cursor })]
        }
        InputMessage::MouseButton { button, pressed, x, y } => {
            state.cursor = state.point(*x, *y);
            state.cursor_available = true;
            // Fuchsia mouse buttons are 1-indexed: 1 = primary (left),
            // 2 = secondary (right), 3 = middle (see Carnelian's
            // PRIMARY_BUTTON and input_pipeline's mouse_binding).
            let iced_button = match *button {
                1 => Button::Left,
                2 => Button::Right,
                3 => Button::Middle,
                4 => Button::Back,
                5 => Button::Forward,
                other => Button::Other(other as u16),
            };
            let evt = if *pressed {
                mouse::Event::ButtonPressed(iced_button)
            } else {
                mouse::Event::ButtonReleased(iced_button)
            };
            // iced expects a CursorMoved before button events if the
            // cursor wasn't already at this location. Emit both so widgets
            // that snapshot cursor position on press see the right value.
            vec![
                Event::Mouse(mouse::Event::CursorMoved { position: state.cursor }),
                Event::Mouse(evt),
            ]
        }
        InputMessage::Wheel { dx, dy } => {
            vec![Event::Mouse(mouse::Event::WheelScrolled {
                delta: ScrollDelta::Lines { x: *dx, y: *dy },
            })]
        }
        InputMessage::Touch { pointer_id, phase, x, y } => {
            let position = state.point(*x, *y);
            let finger = Finger(*pointer_id as u64);
            // iced's button checks the *global* cursor (via
            // `cursor.is_over(bounds)`) even for `touch::Event::FingerPressed` —
            // it does not extract position from the touch event. Update the
            // cursor so hit-tests work for touch input on FEMU (which
            // delivers all pointer input as Touch, not Mouse).
            state.cursor = position;
            state.cursor_available = true;
            let evt = match phase {
                TouchPhase::Down => touch::Event::FingerPressed { id: finger, position },
                TouchPhase::Move => touch::Event::FingerMoved { id: finger, position },
                TouchPhase::Up => touch::Event::FingerLifted { id: finger, position },
                TouchPhase::Cancel => touch::Event::FingerLost { id: finger, position },
            };
            vec![Event::Touch(evt)]
        }
        InputMessage::Key { hid_usage, code_point, phase, modifiers } => {
            let new_mods = fuchsia_to_iced_modifiers(modifiers);
            let mut events = Vec::with_capacity(2);
            if new_mods != state.last_modifiers {
                events.push(Event::Keyboard(keyboard::Event::ModifiersChanged(new_mods)));
                state.last_modifiers = new_mods;
            }

            let key = derive_key(*hid_usage, *code_point);
            let physical = iced_key::Physical::Unidentified(iced_key::NativeCode::Unidentified);
            let text = code_point
                .and_then(|cp| char::from_u32(cp))
                .filter(|c| !c.is_control())
                .map(|c| iced_core::SmolStr::from(c.to_string()));

            let key_event = match phase {
                KeyPhase::Pressed => keyboard::Event::KeyPressed {
                    key: key.clone(),
                    modified_key: key,
                    physical_key: physical,
                    location: Location::Standard,
                    modifiers: new_mods,
                    text,
                    repeat: false,
                },
                KeyPhase::Released | KeyPhase::Cancelled => keyboard::Event::KeyReleased {
                    key: key.clone(),
                    modified_key: key,
                    physical_key: physical,
                    location: Location::Standard,
                    modifiers: new_mods,
                },
            };
            events.push(Event::Keyboard(key_event));
            events
        }
        InputMessage::Focus(focused) => {
            state.focused = *focused;
            // iced has no top-level Focus event; widgets observe focus via
            // their own state. Returning empty is correct.
            Vec::new()
        }
    }
}

fn fuchsia_to_iced_modifiers(m: &Modifiers) -> IcedModifiers {
    let mut out = IcedModifiers::empty();
    if m.shift {
        out |= IcedModifiers::SHIFT;
    }
    if m.ctrl {
        out |= IcedModifiers::CTRL;
    }
    if m.alt {
        out |= IcedModifiers::ALT;
    }
    if m.meta {
        out |= IcedModifiers::LOGO;
    }
    out
}

/// Map a Fuchsia HID usage (`fuchsia.ui.input3` page-7 usage) and the
/// resolved code-point to an iced `Key`. Falls back to
/// `Key::Character(text)` for printable characters or
/// `Key::Unidentified` otherwise.
fn derive_key(hid_usage: u32, code_point: Option<u32>) -> Key {
    use iced_key::Named;
    // HID usage table — page 7 (keyboard / keypad).
    let named = match hid_usage {
        0x28 => Some(Named::Enter),
        0x29 => Some(Named::Escape),
        0x2A => Some(Named::Backspace),
        0x2B => Some(Named::Tab),
        0x39 => Some(Named::CapsLock),
        0x4F => Some(Named::ArrowRight),
        0x50 => Some(Named::ArrowLeft),
        0x51 => Some(Named::ArrowDown),
        0x52 => Some(Named::ArrowUp),
        0x4A => Some(Named::Home),
        0x4B => Some(Named::PageUp),
        0x4D => Some(Named::End),
        0x4E => Some(Named::PageDown),
        0x4C => Some(Named::Delete),
        0x49 => Some(Named::Insert),
        0x3A => Some(Named::F1),
        0x3B => Some(Named::F2),
        0x3C => Some(Named::F3),
        0x3D => Some(Named::F4),
        0x3E => Some(Named::F5),
        0x3F => Some(Named::F6),
        0x40 => Some(Named::F7),
        0x41 => Some(Named::F8),
        0x42 => Some(Named::F9),
        0x43 => Some(Named::F10),
        0x44 => Some(Named::F11),
        0x45 => Some(Named::F12),
        _ => None,
    };
    if let Some(n) = named {
        return Key::Named(n);
    }
    if hid_usage == 0x2C {
        return Key::Character(iced_core::SmolStr::from(" "));
    }
    if let Some(cp) = code_point {
        if let Some(c) = char::from_u32(cp) {
            if !c.is_control() {
                return Key::Character(iced_core::SmolStr::from(c.to_string()));
            }
        }
    }
    Key::Unidentified
}
