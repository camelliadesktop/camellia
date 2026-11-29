// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Input plumbing. Each of the four async sources (mouse, touch, focus,
//! keyboard) is spawned as its own `fasync::Task::local` that pushes
//! `InputMessage`s into the event loop's mpsc channel.
//!
//! `InputMessage` is an `iced_fuchsia`-internal representation; the event
//! loop is responsible for translating it into `iced_core::Event` for the
//! current vendored iced version. Keeping that translation at one
//! boundary means iced API churn affects only `event_loop.rs`.
//!
//! Reference: `//src/lib/ui/carnelian/src/input/flatland.rs` (mouse + touch)
//! and `//src/lib/ui/carnelian/src/input/key3.rs` (keyboard).

use crate::error::{Error, Result};
use fidl::endpoints::create_request_stream;
use fidl_fuchsia_ui_input3 as input3;
use fidl_fuchsia_ui_pointer::{MouseEvent, MouseSourceProxy, TouchEvent, TouchSourceProxy};
use fidl_fuchsia_ui_views::ViewRef;
use fuchsia_component::client::connect_to_protocol;
use futures::TryStreamExt;
use futures::channel::mpsc::UnboundedSender;
use std::collections::HashSet;

/// Internal message emitted by the input pumps. Translated into iced
/// events in `event_loop.rs`.
#[derive(Debug)]
pub enum InputMessage {
    /// Cursor moved within the view, in view-local pixels.
    CursorMoved { x: f32, y: f32 },
    /// Mouse button transition. `button` follows Linux input button
    /// numbering: 0 = primary, 1 = secondary, 2 = middle.
    MouseButton { button: u8, pressed: bool, x: f32, y: f32 },
    /// Scroll wheel. Carnelian reports h/v scroll in i32 ticks.
    Wheel { dx: f32, dy: f32 },
    /// Touch event. We deliver one per pointer-id per fidl event.
    Touch { pointer_id: u32, phase: TouchPhase, x: f32, y: f32 },
    /// Keyboard key, with the modifiers active at event time.
    Key { hid_usage: u32, code_point: Option<u32>, phase: KeyPhase, modifiers: Modifiers },
    /// Focus changed.
    Focus(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPhase {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPhase {
    Pressed,
    Released,
    Cancelled,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
    pub caps_lock: bool,
}

/// Spawn the mouse watcher. Carnelian's pattern: call `watch()` in a
/// loop until the channel closes.
pub fn spawn_mouse_pump(proxy: MouseSourceProxy, tx: UnboundedSender<InputMessage>) {
    fuchsia_async::Scope::current().spawn_local(async move {
        let mut state = MouseDecoder::default();
        loop {
            match proxy.watch().await {
                Ok(events) => {
                    for ev in &events {
                        state.decode(ev, &tx);
                    }
                }
                Err(fidl::Error::ClientChannelClosed { .. }) => return,
                Err(e) => {
                    log::warn!("MouseSource watch error: {e:?}");
                    return;
                }
            }
        }
    });
}

/// Column-major identity 3×3. Matches `fuchsia.ui.pointer.Mat3` layout.
const IDENTITY_MAT3: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// Apply a column-major 3×3 affine to (x, y, 1).
fn apply_mat3(m: [f32; 9], x: f32, y: f32) -> (f32, f32) {
    let nx = m[0] * x + m[3] * y + m[6];
    let ny = m[1] * x + m[4] * y + m[7];
    let w = m[2] * x + m[5] * y + m[8];
    if w.abs() > 1e-6 && (w - 1.0).abs() > 1e-6 { (nx / w, ny / w) } else { (nx, ny) }
}

struct MouseDecoder {
    pressed_mask: u64,
    last_x: f32,
    last_y: f32,
    /// Most recent `viewport_to_view_transform` from `view_parameters`,
    /// applied to every `position_in_viewport` before dispatch.
    /// Without this, embedded views (non-fullscreen tiles) get clicks
    /// mapped into the wrong half of the widget tree.
    viewport_to_view: [f32; 9],
}

impl Default for MouseDecoder {
    fn default() -> Self {
        Self { pressed_mask: 0, last_x: 0.0, last_y: 0.0, viewport_to_view: IDENTITY_MAT3 }
    }
}

impl MouseDecoder {
    fn decode(&mut self, ev: &MouseEvent, tx: &UnboundedSender<InputMessage>) {
        if let Some(vp) = ev.view_parameters.as_ref() {
            self.viewport_to_view = vp.viewport_to_view_transform;
        }
        let sample = match ev.pointer_sample.as_ref() {
            Some(s) => s,
            None => return,
        };
        if let Some(pos) = sample.position_in_viewport {
            let (x, y) = apply_mat3(self.viewport_to_view, pos[0], pos[1]);
            if x != self.last_x || y != self.last_y {
                let _ = tx.unbounded_send(InputMessage::CursorMoved { x, y });
                self.last_x = x;
                self.last_y = y;
            }
        }
        let mut pressed_mask = 0u64;
        if let Some(buttons) = &sample.pressed_buttons {
            for &btn in buttons {
                if btn < 64 {
                    pressed_mask |= 1 << btn;
                }
            }
        }

        let newly_pressed = pressed_mask & !self.pressed_mask;
        let newly_released = self.pressed_mask & !pressed_mask;

        let mut temp = newly_pressed;
        while temp != 0 {
            let button = temp.trailing_zeros() as u8;
            let _ = tx.unbounded_send(InputMessage::MouseButton {
                button,
                pressed: true,
                x: self.last_x,
                y: self.last_y,
            });
            temp &= temp - 1;
        }

        let mut temp = newly_released;
        while temp != 0 {
            let button = temp.trailing_zeros() as u8;
            let _ = tx.unbounded_send(InputMessage::MouseButton {
                button,
                pressed: false,
                x: self.last_x,
                y: self.last_y,
            });
            temp &= temp - 1;
        }
        self.pressed_mask = pressed_mask;

        let dx = sample.scroll_h.unwrap_or(0) as f32;
        let dy = sample.scroll_v.unwrap_or(0) as f32;
        if dx != 0.0 || dy != 0.0 {
            let _ = tx.unbounded_send(InputMessage::Wheel { dx, dy });
        }
    }
}

pub fn spawn_touch_pump(proxy: TouchSourceProxy, tx: UnboundedSender<InputMessage>) {
    fuchsia_async::Scope::current().spawn_local(async move {
        let mut state = TouchDecoder::default();
        let mut responses: Vec<fidl_fuchsia_ui_pointer::TouchResponse> = Vec::new();
        loop {
            match proxy.watch(&responses).await {
                Ok(events) => {
                    responses = events
                        .iter()
                        .map(|e| fidl_fuchsia_ui_pointer::TouchResponse {
                            trace_flow_id: e.pointer_sample.as_ref().and(e.trace_flow_id),
                            response_type: e
                                .pointer_sample
                                .as_ref()
                                .map(|_| fidl_fuchsia_ui_pointer::TouchResponseType::Yes),
                            ..Default::default()
                        })
                        .collect();
                    for e in &events {
                        state.decode(e, &tx);
                    }
                }
                Err(fidl::Error::ClientChannelClosed { .. }) => return,
                Err(e) => {
                    log::warn!("TouchSource watch error: {e:?}");
                    return;
                }
            }
        }
    });
}

struct TouchDecoder {
    viewport_to_view: [f32; 9],
}

impl Default for TouchDecoder {
    fn default() -> Self {
        Self { viewport_to_view: IDENTITY_MAT3 }
    }
}

impl TouchDecoder {
    fn decode(&mut self, ev: &TouchEvent, tx: &UnboundedSender<InputMessage>) {
        if let Some(vp) = ev.view_parameters.as_ref() {
            self.viewport_to_view = vp.viewport_to_view_transform;
        }
        let sample = match ev.pointer_sample.as_ref() {
            Some(s) => s,
            None => return,
        };
        let interaction = match sample.interaction {
            Some(i) => i,
            None => return,
        };
        let pos = match sample.position_in_viewport {
            Some(p) => p,
            None => return,
        };
        let phase = match sample.phase {
            Some(fidl_fuchsia_ui_pointer::EventPhase::Add) => TouchPhase::Down,
            Some(fidl_fuchsia_ui_pointer::EventPhase::Change) => TouchPhase::Move,
            Some(fidl_fuchsia_ui_pointer::EventPhase::Remove) => TouchPhase::Up,
            Some(fidl_fuchsia_ui_pointer::EventPhase::Cancel) => TouchPhase::Cancel,
            None => return,
        };
        let (x, y) = apply_mat3(self.viewport_to_view, pos[0], pos[1]);
        let _ = tx.unbounded_send(InputMessage::Touch {
            pointer_id: interaction.pointer_id,
            phase,
            x,
            y,
        });
    }
}

/// How many times to re-open `WindowSelf` before giving up on focus, and how
/// long to wait between tries. The window manager rejects `WatchFocused` for a
/// koid until its `ChildViewWatcher` has resolved the view, and at start-up we
/// race it -- the same bound the libcosmic runtime uses.
const FOCUS_PUMP_MAX_RETRIES: u32 = 100;
const FOCUS_PUMP_RETRY_DELAY_MS: i64 = 100;

/// Feed the view its focus state from `camellia.window/WindowSelf.WatchFocused`
/// (E0; B32 for this path).
///
/// Not `fuchsia.ui.views/ViewRefFocused`, which this path used before B32: A11
/// measured zero notifications for a window-manager child, because the window
/// manager holds Scenic focus and forwards keys, so a child is never the
/// resting focus leaf.
///
/// SEC2: the window is named by its own `ViewRef` (`view_ref`), a duplicate
/// of which every call carries.
pub fn spawn_focus_pump(
    view_ref: fidl_fuchsia_ui_views::ViewRef,
    tx: UnboundedSender<InputMessage>,
) {
    let koid = view_ref.reference.koid().map(|k| k.raw_koid()).unwrap_or(0);
    fuchsia_async::Scope::current().spawn_local(async move {
        for attempt in 0..FOCUS_PUMP_MAX_RETRIES {
            let proxy = match connect_to_protocol::<fidl_camellia_window::WindowSelfMarker>() {
                Ok(proxy) => proxy,
                Err(e) => {
                    log::warn!("Failed to connect to camellia.window/WindowSelf: {e:?}");
                    return;
                }
            };
            let mut served_any = false;
            loop {
                let Ok(dup) = fuchsia_scenic::duplicate_view_ref(&view_ref) else {
                    log::warn!(
                        "SEC2: cannot duplicate the window's ViewRef; focus will not be reported"
                    );
                    return;
                };
                match proxy.watch_focused(dup).await {
                    Ok(focused) => {
                        served_any = true;
                        let _ = tx.unbounded_send(InputMessage::Focus(focused));
                    }
                    Err(fidl::Error::ClientChannelClosed { .. }) => break,
                    Err(e) => {
                        log::warn!("WatchFocused error: {e:?}");
                        return;
                    }
                }
            }
            if served_any {
                // The window manager knew us and then hung up: it is going
                // away. Reconnecting would spin.
                return;
            }
            if attempt + 1 == FOCUS_PUMP_MAX_RETRIES {
                log::warn!("WatchFocused never accepted koid {koid}; focus will not be reported");
                return;
            }
            fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(
                FOCUS_PUMP_RETRY_DELAY_MS,
            ))
            .await;
        }
    });
}

/// Connect to `fuchsia.ui.input3.Keyboard`, register a listener bound to
/// `view_ref`, and pump `OnKeyEvent` callbacks into `tx`.
///
/// The `view_ref` must be the exact one minted via
/// `ViewIdentityOnCreation::from(viewref_pair)` and passed to
/// `CreateView2` — otherwise Scenic registers the listener against a
/// view it doesn't know about and never delivers events.
pub fn spawn_keyboard_listener(view_ref: ViewRef, tx: UnboundedSender<InputMessage>) -> Result<()> {
    let keyboard = connect_to_protocol::<input3::KeyboardMarker>().map_err(Error::Connect)?;
    let (listener_client, mut listener_stream) =
        create_request_stream::<input3::KeyboardListenerMarker>();
    fuchsia_async::Scope::current().spawn_local(async move {
        if let Err(e) = keyboard.add_listener(view_ref, listener_client).await {
            log::warn!("Keyboard.add_listener failed: {e:?}");
            return;
        }
        let mut pressed: HashSet<fidl_fuchsia_input::Key> = HashSet::new();
        while let Ok(Some(req)) = listener_stream.try_next().await {
            match req {
                input3::KeyboardListenerRequest::OnKeyEvent { event, responder } => {
                    // CRITICAL: every OnKeyEvent must be responded to or
                    // the channel stalls. See plan §Troubleshooting.
                    let _ = responder.send(input3::KeyEventStatus::Handled);

                    let key = match event.key {
                        Some(k) => k,
                        None => continue,
                    };
                    let phase = match event.type_ {
                        Some(input3::KeyEventType::Pressed) => KeyPhase::Pressed,
                        Some(input3::KeyEventType::Released) => KeyPhase::Released,
                        // B25: a `CANCEL` for a key this view does not hold is
                        // news to nobody -- deliver it only when it releases
                        // something.
                        Some(input3::KeyEventType::Cancel) => {
                            if !pressed.contains(&key) {
                                continue;
                            }
                            KeyPhase::Cancelled
                        }
                        // B25: `SYNC` means the key is down as this view gains
                        // the keyboard. Record it so the modifiers the next
                        // key carries are right, but deliver no press: it
                        // types nothing.
                        Some(input3::KeyEventType::Sync) => {
                            pressed.insert(key);
                            continue;
                        }
                        _ => continue,
                    };
                    match phase {
                        KeyPhase::Pressed => {
                            pressed.insert(key);
                        }
                        KeyPhase::Released | KeyPhase::Cancelled => {
                            pressed.remove(&key);
                        }
                    }
                    let modifiers = compute_modifiers(&pressed);
                    let hid_usage = keymaps::usages::input3_key_to_hid_usage(key);
                    let code_point = match event.key_meaning {
                        Some(input3::KeyMeaning::Codepoint(cp)) if cp != 0 => Some(cp),
                        _ => keymaps::US_QWERTY.hid_usage_to_code_point_for_mods(
                            hid_usage,
                            modifiers.shift,
                            modifiers.caps_lock,
                        ),
                    };
                    let _ = tx.unbounded_send(InputMessage::Key {
                        hid_usage,
                        code_point,
                        phase,
                        modifiers,
                    });
                }
            }
        }
    });
    Ok(())
}

fn compute_modifiers(pressed: &HashSet<fidl_fuchsia_input::Key>) -> Modifiers {
    use fidl_fuchsia_input::Key;
    let shift = pressed.contains(&Key::LeftShift) || pressed.contains(&Key::RightShift);
    let ctrl = pressed.contains(&Key::LeftCtrl) || pressed.contains(&Key::RightCtrl);
    let alt = pressed.contains(&Key::LeftAlt) || pressed.contains(&Key::RightAlt);
    let meta = pressed.contains(&Key::LeftMeta) || pressed.contains(&Key::RightMeta);
    let caps_lock = pressed.contains(&Key::CapsLock);
    Modifiers { shift, ctrl, alt, meta, caps_lock }
}
