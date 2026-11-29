// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Pointer-event pump for the WM's own view.
//!
//! Scenic hit-tests pointer events against the deepest view at each cursor
//! position. Before G4 that meant only chrome regions reached the WM — a click
//! inside a child viewport went straight to the child, and the WM never saw
//! the pointer move over a window body.
//!
//! **G4 changes which pixels the WM is the top hit for, not this pump.** With
//! the interposer engaged the WM publishes an infinite hit region, so `watch`
//! below returns the *entire* mouse stream; `wm.rs` then decides per sample
//! whether the WM consumes it (chrome) or re-injects it into the child
//! ([`crate::render::injection`]). That is why the mouse pump now forwards a
//! whole [`MouseSample`] — position alone is not enough to reconstruct an
//! injectable event.
//!
//! Touch is deliberately untouched (G4 §7.2): the touch pump still emits the
//! simple `MessageInternal::Pointer*` messages and is never re-injected.
//!
//! Same `viewport_to_view_transform` story as `iced_fuchsia::input`:
//! `position_in_viewport` is in the input viewport's coordinate space,
//! not the view's. For the WM's root view the transform is typically
//! identity, but we apply it anyway for correctness.

use crate::MessageInternal;
use fidl_fuchsia_ui_pointer::{
    EventPhase, MouseDeviceInfo, MouseEvent, MouseSourceProxy, TouchEvent, TouchResponse,
    TouchResponseType, TouchSourceProxy,
};
use futures::channel::mpsc::UnboundedSender;

const IDENTITY_MAT3: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

fn apply_mat3(m: [f32; 9], x: f32, y: f32) -> (f32, f32) {
    let nx = m[0] * x + m[3] * y + m[6];
    let ny = m[1] * x + m[4] * y + m[7];
    let w = m[2] * x + m[5] * y + m[8];
    if w.abs() > 1e-6 && (w - 1.0).abs() > 1e-6 { (nx / w, ny / w) } else { (nx, ny) }
}

/// One decoded mouse sample, carrying everything needed both to drive the WM
/// (position, button edges) and to re-inject the event into a child view
/// (scroll, relative motion, timestamp).
///
/// Buttons travel as a bitmask rather than the FIDL's `Vec<u8>` so the pump
/// allocates nothing per sample; the vector is rebuilt only on the rarer path
/// that actually injects.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MouseSample {
    pub timestamp: i64,
    pub device_id: u32,
    /// Position in the WM view's coordinate space.
    pub x: f32,
    pub y: f32,
    pub pressed_mask: u64,
    pub relative_motion: Option<[f32; 2]>,
    pub scroll_v: Option<i64>,
    pub scroll_h: Option<i64>,
    pub scroll_v_physical_pixel: Option<f64>,
    pub scroll_h_physical_pixel: Option<f64>,
    pub is_precision_scroll: Option<bool>,
    pub trace_flow_id: Option<u64>,
}

impl MouseSample {
    /// The pressed-button identifiers, in ascending order — the shape
    /// `fuchsia.ui.pointerinjector` wants.
    pub fn pressed_buttons(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut mask = self.pressed_mask;
        while mask != 0 {
            out.push(mask.trailing_zeros() as u8);
            mask &= mask - 1;
        }
        out
    }
}

pub fn spawn_mouse_pump(proxy: MouseSourceProxy, tx: UnboundedSender<MessageInternal>) {
    crate::scope::input().spawn_local(async move {
        let mut state = MouseDecoder::default();
        log::info!("WM MouseSource pump started");
        loop {
            match proxy.watch().await {
                Ok(events) => {
                    // Per-sample logging here floods the log during any mouse
                    // movement; keep it at debug. Meaningful pointer activity
                    // (button press/release, grab begin/end) is logged in the
                    // main loop instead.
                    log::debug!("WM MouseSource: received {} event(s)", events.len());
                    for ev in &events {
                        state.decode(ev, &tx);
                    }
                }
                Err(fidl::Error::ClientChannelClosed { .. }) => {
                    log::warn!("WM MouseSource channel closed");
                    return;
                }
                Err(e) => {
                    log::warn!("WM MouseSource watch error: {e:?}");
                    return;
                }
            }
        }
    });
}

#[derive(Default)]
struct MouseDecoder {
    last_x: f32,
    last_y: f32,
    viewport_to_view: ViewportTransform,
    /// Sent once per device (and on change), so the per-sample path stays
    /// allocation-free while the injector still learns the device's button
    /// priority and scroll ranges.
    announced_device: Option<u32>,
    /// T1: each device's button identifiers in priority order, as its
    /// `MouseDeviceInfo` declared them, for [`canonical_button`]. Keyed by
    /// device because two mice can be live at once (FEMU's own and a
    /// `wm-ctl input` virtual one) and number their buttons differently.
    button_priority: std::collections::HashMap<u32, Vec<u8>>,
}

/// The canonical identifier of a raw button: its 1-based position in the
/// device's priority order, so the primary button is always `1`, the
/// secondary `2`, and so on.
///
/// `fuchsia.ui.pointer.MouseDeviceInfo.buttons` is "button identifiers issued
/// by the device, **in priority order**" -- the identifiers themselves carry no
/// meaning. Everything downstream of this decoder (the press-to-grab path, C6a's
/// `move_button`/`resize_button`, and every client runtime the G4 interposer
/// re-injects into) assumes HID numbering, `1` = primary. A HID mouse happens
/// to issue `1, 2, 3`, so the assumption held until T1's virtual mouse, which
/// issues `0, 1, 2` (`input_helper`'s `MouseButton::First.into_primitive()`):
/// its left press arrived as button 0, which no WM path treats as primary, and
/// its right press would have reached an app as *left* (winit's `try_from_u8`).
/// Canonicalising once, here, fixes every consumer at once. An identifier the
/// device never declared (or a device with no description) passes through.
pub fn canonical_button(raw: u8, priority: Option<&[u8]>) -> u8 {
    priority
        .and_then(|p| p.iter().position(|&b| b == raw))
        .map(|i| (i + 1).min(u8::MAX as usize) as u8)
        .unwrap_or(raw)
}

/// Newtype so `MouseDecoder` can derive `Default` with an identity matrix.
struct ViewportTransform([f32; 9]);

impl Default for ViewportTransform {
    fn default() -> Self {
        Self(IDENTITY_MAT3)
    }
}

impl MouseDecoder {
    fn decode(&mut self, ev: &MouseEvent, tx: &UnboundedSender<MessageInternal>) {
        if let Some(vp) = ev.view_parameters.as_ref() {
            self.viewport_to_view = ViewportTransform(vp.viewport_to_view_transform);
        }
        // The device description arrives once per device. Forward it so the
        // G4 interposer can mirror this device's button priority and scroll
        // ranges into every injector Config it registers — otherwise a
        // re-injected click could arrive at the app with a different button
        // identity than the platform gave it.
        if let Some(info) = ev.device_info.as_ref() {
            if let (Some(id), Some(buttons)) = (info.id, info.buttons.as_ref()) {
                self.button_priority.insert(id, buttons.clone());
            }
            if self.announced_device != info.id {
                self.announced_device = info.id;
                let _ = tx.unbounded_send(MessageInternal::MouseDeviceInfo {
                    info: clone_device_info(info),
                });
            }
        }
        let sample = match ev.pointer_sample.as_ref() {
            Some(s) => s,
            None => return,
        };
        if let Some(pos) = sample.position_in_viewport {
            let (x, y) = apply_mat3(self.viewport_to_view.0, pos[0], pos[1]);
            self.last_x = x;
            self.last_y = y;
        }
        let device_id = sample.device_id.or(self.announced_device).unwrap_or(0);
        let priority = self.button_priority.get(&device_id).map(Vec::as_slice);
        let mut pressed_mask = 0u64;
        if let Some(buttons) = &sample.pressed_buttons {
            for &raw in buttons {
                let btn = canonical_button(raw, priority);
                if btn < 64 {
                    pressed_mask |= 1 << btn;
                }
            }
        }
        let _ = tx.unbounded_send(MessageInternal::MouseSample(MouseSample {
            timestamp: ev.timestamp.unwrap_or(0),
            device_id,
            x: self.last_x,
            y: self.last_y,
            pressed_mask,
            relative_motion: sample.relative_motion,
            scroll_v: sample.scroll_v,
            scroll_h: sample.scroll_h,
            scroll_v_physical_pixel: sample.scroll_v_physical_pixel,
            scroll_h_physical_pixel: sample.scroll_h_physical_pixel,
            is_precision_scroll: sample.is_precision_scroll,
            trace_flow_id: ev.trace_flow_id,
        }));
    }
}

/// `MouseDeviceInfo` is a FIDL table with no `Clone`, and it is small; copy the
/// fields we mirror into an injector `Config`. The buttons are the
/// **canonical** list `1..=n` ([`canonical_button`]), because that is what the
/// samples we re-inject carry: the injector must declare the identifiers it
/// will actually send.
fn clone_device_info(info: &MouseDeviceInfo) -> MouseDeviceInfo {
    MouseDeviceInfo {
        id: info.id,
        scroll_v_range: info.scroll_v_range,
        scroll_h_range: info.scroll_h_range,
        buttons: info.buttons.as_ref().map(|b| canonical_buttons(b.len())),
        relative_motion_range: info.relative_motion_range,
        ..Default::default()
    }
}

/// The canonical identifiers of a device with `n` buttons: `1..=n`.
fn canonical_buttons(n: usize) -> Vec<u8> {
    (1..=n.min(u8::MAX as usize)).map(|b| b as u8).collect()
}

/// Pump for the WM view's `TouchSource`. FEMU's pointing device may be a
/// touchscreen (or a mouse synthesizing touch), and a view that binds only
/// `MouseSource` receives nothing from a touch device, so we bind and pump
/// both. Touch requires the gesture-disambiguation contract: every `Watch`
/// must answer the previous batch with one `TouchResponse` per event
/// (`Yes` claims ownership of the interaction so chrome taps reach us).
pub fn spawn_touch_pump(proxy: TouchSourceProxy, tx: UnboundedSender<MessageInternal>) {
    crate::scope::input().spawn_local(async move {
        // The first Watch must pass an empty response vector.
        let mut responses: Vec<TouchResponse> = Vec::new();
        let mut viewport_to_view = IDENTITY_MAT3;
        let mut last = (0.0f32, 0.0f32);
        log::info!("WM TouchSource pump started");
        loop {
            match proxy.watch(&responses).await {
                Ok(events) => {
                    log::debug!("WM TouchSource: received {} event(s)", events.len());
                    // Pair a response to each event before the next Watch:
                    // claim sample events, empty-respond to the rest.
                    responses = events
                        .iter()
                        .map(|ev| TouchResponse {
                            response_type: ev
                                .pointer_sample
                                .as_ref()
                                .map(|_| TouchResponseType::Yes),
                            trace_flow_id: ev.pointer_sample.as_ref().and(ev.trace_flow_id),
                            ..Default::default()
                        })
                        .collect();
                    for ev in &events {
                        decode_touch(ev, &mut viewport_to_view, &mut last, &tx);
                    }
                }
                Err(fidl::Error::ClientChannelClosed { .. }) => {
                    log::warn!("WM TouchSource channel closed");
                    return;
                }
                Err(e) => {
                    log::warn!("WM TouchSource watch error: {e:?}");
                    return;
                }
            }
        }
    });
}

/// Translate one touch event into the same `Pointer*` messages the mouse pump
/// emits, so chrome hit-testing in the main loop is input-source-agnostic. A
/// finger-down (`ADD`) maps to a primary button-press, a lift (`REMOVE`) /
/// `CANCEL` to a release; `CHANGE` is a move.
fn decode_touch(
    ev: &TouchEvent,
    viewport_to_view: &mut [f32; 9],
    last: &mut (f32, f32),
    tx: &UnboundedSender<MessageInternal>,
) {
    if let Some(vp) = ev.view_parameters.as_ref() {
        *viewport_to_view = vp.viewport_to_view_transform;
    }
    let sample = match ev.pointer_sample.as_ref() {
        Some(s) => s,
        None => return,
    };
    if let Some(pos) = sample.position_in_viewport {
        let (x, y) = apply_mat3(*viewport_to_view, pos[0], pos[1]);
        *last = (x, y);
        let _ = tx.unbounded_send(MessageInternal::PointerMove { x, y });
    }
    match sample.phase {
        Some(EventPhase::Add) => {
            let _ = tx.unbounded_send(MessageInternal::PointerButton {
                button: 1,
                pressed: true,
                x: last.0,
                y: last.1,
            });
        }
        Some(EventPhase::Remove) | Some(EventPhase::Cancel) => {
            let _ = tx.unbounded_send(MessageInternal::PointerButton {
                button: 1,
                pressed: false,
                x: last.0,
                y: last.1,
            });
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hid_mouse_is_unchanged() {
        let hid = [1u8, 2, 3];
        for b in hid {
            assert_eq!(canonical_button(b, Some(&hid)), b);
        }
    }

    #[test]
    fn a_zero_based_device_maps_its_primary_to_one() {
        // input-helper's virtual mouse (T1): First/Second/Third = 0/1/2.
        let helper = [0u8, 1, 2];
        assert_eq!(canonical_button(0, Some(&helper)), 1, "primary");
        assert_eq!(canonical_button(1, Some(&helper)), 2, "secondary");
        assert_eq!(canonical_button(2, Some(&helper)), 3, "tertiary");
    }

    #[test]
    fn priority_order_not_numeric_order_decides() {
        let odd = [7u8, 3, 9];
        assert_eq!(canonical_button(7, Some(&odd)), 1);
        assert_eq!(canonical_button(3, Some(&odd)), 2);
        assert_eq!(canonical_button(9, Some(&odd)), 3);
    }

    #[test]
    fn unknown_devices_and_undeclared_buttons_pass_through() {
        assert_eq!(canonical_button(1, None), 1);
        assert_eq!(canonical_button(5, Some(&[1, 2, 3])), 5);
    }

    #[test]
    fn the_mirrored_device_info_declares_the_canonical_ids() {
        let info =
            MouseDeviceInfo { id: Some(4), buttons: Some(vec![0, 1, 2]), ..Default::default() };
        assert_eq!(clone_device_info(&info).buttons, Some(vec![1, 2, 3]));
    }
}
