// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use futures::TryStreamExt;

const IDENTITY_MAT3: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

fn apply_mat3(m: [f32; 9], x: f32, y: f32) -> (f32, f32) {
    let nx = m[0] * x + m[3] * y + m[6];
    let ny = m[1] * x + m[4] * y + m[7];
    let w = m[2] * x + m[5] * y + m[8];
    if w.abs() > 1e-6 && (w - 1.0).abs() > 1e-6 { (nx / w, ny / w) } else { (nx, ny) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputState {
    Idle,
    MouseActive { press_timestamp: i64 },
    TouchActive { press_timestamp: i64 },
}

struct InputEventTracker {
    state: std::cell::Cell<InputState>,
    last_mouse_release_timestamp: std::cell::Cell<i64>,
    last_touch_release_timestamp: std::cell::Cell<i64>,
}

impl InputEventTracker {
    fn new() -> Self {
        Self {
            state: std::cell::Cell::new(InputState::Idle),
            last_mouse_release_timestamp: std::cell::Cell::new(0),
            last_touch_release_timestamp: std::cell::Cell::new(0),
        }
    }
}

struct MouseDecoder {
    pressed_mask: u64,
    last_x: f32,
    last_y: f32,
    viewport_to_view: [f32; 9],
    /// A8 phase 4c: whether the last sample went to an applet, so the toolkit
    /// is told the pointer left exactly once per crossing.
    in_applet: Option<bool>,
    tracker: std::rc::Rc<InputEventTracker>,
}

impl MouseDecoder {
    fn new(tracker: std::rc::Rc<InputEventTracker>) -> Self {
        Self {
            pressed_mask: 0,
            last_x: 0.0,
            last_y: 0.0,
            viewport_to_view: IDENTITY_MAT3,
            in_applet: None,
            tracker,
        }
    }
}

impl MouseDecoder {
    /// S6c: while a drag lasts, the pointer is the drag's (as a Wayland
    /// compositor holds it): moves and the primary release go to the
    /// drag-and-drop provider, in logical coordinates, and none reach the
    /// toolkit, so a drop never also clicks what is under it.
    fn drag(&mut self, x: f32, y: f32, pressed_mask: u64, timestamp: i64) {
        const PRIMARY: u64 = 1 << 1;
        let scale = f64::from(crate::ui_scale()).max(0.01);
        let (lx, ly) = (f64::from(x) / scale, f64::from(y) / scale);
        let released = self.pressed_mask & PRIMARY != 0 && pressed_mask & PRIMARY == 0;
        // A drag the toolkit started after the button was already up (its
        // start crossed the release) would never end: no button, no drag, as
        // a Wayland compositor refuses a drag without its press.
        if self.pressed_mask & PRIMARY == 0 && pressed_mask & PRIMARY == 0 {
            window_clipboard::fuchsia::dnd_pointer(
                window_clipboard::fuchsia::DndPointer::Cancelled,
            );
            log::info!("S6c: a drag began with no button held; cancelled");
            self.last_x = x;
            self.last_y = y;
            return;
        }
        let event = if released {
            window_clipboard::fuchsia::DndPointer::Released { x: lx, y: ly }
        } else {
            window_clipboard::fuchsia::DndPointer::Moved { x: lx, y: ly }
        };
        window_clipboard::fuchsia::dnd_pointer(event);
        if released {
            log::info!(
                "S6c: drag released at ({lx:.0}, {ly:.0}): {}",
                window_clipboard::fuchsia::dnd_outcome()
            );
        }
        if released && matches!(self.tracker.state.get(), InputState::MouseActive { .. }) {
            self.tracker.state.set(InputState::Idle);
            self.tracker.last_mouse_release_timestamp.set(timestamp);
        }
        self.last_x = x;
        self.last_y = y;
        self.pressed_mask = pressed_mask;
    }

    fn decode(&mut self, ev: &fidl_fuchsia_ui_pointer::MouseEvent, koid: u64) {
        if let Some(vp) = ev.view_parameters.as_ref() {
            self.viewport_to_view = vp.viewport_to_view_transform;
        }
        // BR1: the mouse's buttons and ranges, which a re-injector into a
        // child view must declare as the device does (a client may rely on
        // them: Chromium aborts on a mouse with no `buttons`).
        if let Some(info) = ev.device_info.as_ref() {
            crate::shell::note_mouse_device(info);
        }
        // E3: the stream's own leave. The window manager's router emits a
        // farewell `Remove` when the pointer moves off this view (G4), which
        // Scenic delivers as `EXITED` here -- and it is the only way a client
        // ever learns the pointer left, since no further samples come. Told
        // to the toolkit as `PointerLeft`, so a hover it is showing can end.
        if ev.stream_info.as_ref().map(|s| s.status)
            == Some(fidl_fuchsia_ui_pointer::MouseViewStatus::Exited)
        {
            // S6c: a drag that leaves the window is abandoned (S6d makes it
            // a drop elsewhere).
            window_clipboard::fuchsia::dnd_pointer(
                window_clipboard::fuchsia::DndPointer::Cancelled,
            );
            winit_fuchsia::inject_window_event(
                koid,
                winit_core::event::WindowEvent::PointerLeft {
                    device_id: None,
                    position: None,
                    primary: true,
                    kind: winit_core::event::PointerKind::Mouse,
                },
            );
            // T1: forget where the pointer was. `PointerMoved` below is sent
            // only when the position *changes*, so a pointer that re-entered at
            // the exact pixel it left from was never re-announced to a toolkit
            // that had just been told `PointerLeft`. A hand on a mouse almost
            // never re-enters on the same pixel; a `wm-ctl input` script does
            // it routinely. NaN compares unequal to everything, so the next
            // sample always reports its position.
            self.last_x = f32::NAN;
            self.last_y = f32::NAN;
        }
        let sample = match ev.pointer_sample.as_ref() {
            Some(s) => s,
            None => return,
        };
        // A8 phase 4c: decode the whole sample *before* deciding who it is
        // for, because the position and the buttons are both inputs to that
        // decision -- a press latches to whatever the pointer was over.
        let mut pressed_mask = 0u64;
        if let Some(buttons) = &sample.pressed_buttons {
            for &btn in buttons {
                if btn < 64 {
                    pressed_mask |= 1 << btn;
                }
            }
        }
        let (sx, sy) = match sample.position_in_viewport {
            Some(pos) => apply_mat3(self.viewport_to_view, pos[0], pos[1]),
            None => (self.last_x, self.last_y),
        };
        // An applet is a separate view inside this surface, and the window
        // manager injected into *this* view with `EXCLUSIVE_TARGET`, so the
        // panel is the only thing that can pass a press one hop further down.
        // A delivered sample must not also become a toolkit event: a press
        // cannot belong to two views at once.
        if crate::shell::route_mouse(
            koid,
            &crate::shell::MouseSample {
                timestamp: ev.timestamp.unwrap_or(0),
                x: sx,
                y: sy,
                pressed_mask,
                pressed: pressed_mask != 0,
                scroll: crate::shell::Scroll {
                    v: sample.scroll_v,
                    h: sample.scroll_h,
                    v_physical_pixel: sample.scroll_v_physical_pixel,
                    h_physical_pixel: sample.scroll_h_physical_pixel,
                    is_precision: sample.is_precision_scroll,
                },
            },
        ) {
            self.last_x = sx;
            self.last_y = sy;
            // The toolkit is told the pointer left, so it drops any hover it
            // is showing under what is now someone else's rectangle.
            if self.pressed_mask != 0 || self.in_applet != Some(true) {
                self.in_applet = Some(true);
                winit_fuchsia::inject_window_event(
                    koid,
                    winit_core::event::WindowEvent::PointerLeft {
                        device_id: None,
                        position: Some(dpi::PhysicalPosition::new(sx as f64, sy as f64)),
                        primary: true,
                        kind: winit_core::event::PointerKind::Mouse,
                    },
                );
            }
            // The buttons are the applet's now; forget them here so a release
            // delivered to the applet is not also seen as one of ours.
            self.pressed_mask = 0;
            return;
        }
        self.in_applet = Some(false);
        if window_clipboard::fuchsia::dnd_active() {
            self.drag(sx, sy, pressed_mask, ev.timestamp.unwrap_or(0));
            return;
        }
        if let Some(pos) = sample.position_in_viewport {
            let (x, y) = apply_mat3(self.viewport_to_view, pos[0], pos[1]);
            if x != self.last_x || y != self.last_y {
                winit_fuchsia::inject_window_event(
                    koid,
                    winit_core::event::WindowEvent::PointerMoved {
                        device_id: None,
                        position: dpi::PhysicalPosition::new(x as f64, y as f64),
                        primary: true,
                        source: winit_core::event::PointerSource::Mouse,
                    },
                );
                self.last_x = x;
                self.last_y = y;
            }
        }
        let newly_pressed = pressed_mask & !self.pressed_mask;
        let newly_released = self.pressed_mask & !pressed_mask;

        // G4.2 (2026-08-22): the cooperative body-click-to-raise call that used
        // to sit here is **gone**. With the WM's pointer interposer live, the
        // window manager sees the press first, resolves the target itself, and
        // raises *before* re-injecting the click — unforgeable, correctly
        // ordered, and universal (it works for Chromium and carnelian clients
        // that will never speak `camellia.window`). Raising from the client was
        // always marked interim for exactly this moment.
        //
        // `WindowSelf.ActivateSelf` itself survives and is still served: it is
        // the verb for activation with **no pointer behind it** — single-
        // instance relaunch, notification click-through, job completion, and
        // touch (which the interposer deliberately does not interpose).
        // See documentation/e0_camellia_window_fidl.md §1.1 and
        // documentation/g4_wm_cursor.md §2 (G4.2).

        let timestamp = ev.timestamp.unwrap_or(0);

        let mut temp = newly_pressed;
        while temp != 0 {
            let newly = temp.trailing_zeros() as u8;
            let button = match newly {
                // Fuchsia mouse buttons are 1-indexed: 1 = primary (left),
                // 2 = secondary (right), 3 = middle.
                1 => winit_core::event::MouseButton::Left,
                2 => winit_core::event::MouseButton::Right,
                3 => winit_core::event::MouseButton::Middle,
                other => winit_core::event::MouseButton::try_from_u8(other)
                    .unwrap_or(winit_core::event::MouseButton::Left),
            };

            let mut is_duplicate = false;
            if button == winit_core::event::MouseButton::Left {
                match self.tracker.state.get() {
                    InputState::Idle => {
                        let last_touch = self.tracker.last_touch_release_timestamp.get();
                        if last_touch != 0
                            && timestamp != 0
                            && timestamp.abs_diff(last_touch) < 300_000_000
                        {
                            is_duplicate = true;
                        } else {
                            self.tracker
                                .state
                                .set(InputState::MouseActive { press_timestamp: timestamp });
                        }
                    }
                    InputState::TouchActive { .. } => {
                        is_duplicate = true;
                    }
                    InputState::MouseActive { .. } => {}
                }
            }

            if !is_duplicate {
                winit_fuchsia::inject_window_event(
                    koid,
                    winit_core::event::WindowEvent::PointerButton {
                        device_id: None,
                        state: winit_core::event::ElementState::Pressed,
                        position: dpi::PhysicalPosition::new(
                            self.last_x as f64,
                            self.last_y as f64,
                        ),
                        primary: true,
                        button: winit_core::event::ButtonSource::Mouse(button),
                    },
                );
            }
            temp &= temp - 1;
        }
        let mut temp = newly_released;
        while temp != 0 {
            let released = temp.trailing_zeros() as u8;
            let button = match released {
                // Fuchsia mouse buttons are 1-indexed: 1 = primary (left),
                // 2 = secondary (right), 3 = middle.
                1 => winit_core::event::MouseButton::Left,
                2 => winit_core::event::MouseButton::Right,
                3 => winit_core::event::MouseButton::Middle,
                other => winit_core::event::MouseButton::try_from_u8(other)
                    .unwrap_or(winit_core::event::MouseButton::Left),
            };

            let mut is_duplicate = false;
            if button == winit_core::event::MouseButton::Left {
                match self.tracker.state.get() {
                    InputState::MouseActive { .. } => {
                        self.tracker.state.set(InputState::Idle);
                        self.tracker.last_mouse_release_timestamp.set(timestamp);
                    }
                    _ => {
                        is_duplicate = true;
                    }
                }
            }

            if !is_duplicate {
                winit_fuchsia::inject_window_event(
                    koid,
                    winit_core::event::WindowEvent::PointerButton {
                        device_id: None,
                        state: winit_core::event::ElementState::Released,
                        position: dpi::PhysicalPosition::new(
                            self.last_x as f64,
                            self.last_y as f64,
                        ),
                        primary: true,
                        button: winit_core::event::ButtonSource::Mouse(button),
                    },
                );
            }
            temp &= temp - 1;
        }
        self.pressed_mask = pressed_mask;

        let dx = sample.scroll_h.unwrap_or(0) as f32;
        let dy = sample.scroll_v.unwrap_or(0) as f32;
        if dx != 0.0 || dy != 0.0 {
            winit_fuchsia::inject_window_event(
                koid,
                winit_core::event::WindowEvent::MouseWheel {
                    device_id: None,
                    delta: winit_core::event::MouseScrollDelta::LineDelta(dx, dy),
                    phase: winit_core::event::TouchPhase::Moved,
                },
            );
        }
    }
}

fn spawn_mouse_pump(
    proxy: fidl_fuchsia_ui_pointer::MouseSourceProxy,
    koid: u64,
    tracker: std::rc::Rc<InputEventTracker>,
    scope: &fuchsia_async::ScopeHandle,
) {
    scope.spawn_local(async move {
        let mut state = MouseDecoder::new(tracker);
        loop {
            match proxy.watch().await {
                Ok(events) => {
                    for ev in &events {
                        state.decode(ev, koid);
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

struct TouchDecoder {
    viewport_to_view: [f32; 9],
    tracker: std::rc::Rc<InputEventTracker>,
}

impl TouchDecoder {
    fn new(tracker: std::rc::Rc<InputEventTracker>) -> Self {
        Self { viewport_to_view: IDENTITY_MAT3, tracker }
    }
}

impl TouchDecoder {
    fn decode(&mut self, ev: &fidl_fuchsia_ui_pointer::TouchEvent, koid: u64) {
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
        let raw_phase = match sample.phase {
            Some(fidl_fuchsia_ui_pointer::EventPhase::Add) => {
                winit_core::event::TouchPhase::Started
            }
            Some(fidl_fuchsia_ui_pointer::EventPhase::Change) => {
                winit_core::event::TouchPhase::Moved
            }
            Some(fidl_fuchsia_ui_pointer::EventPhase::Remove) => {
                winit_core::event::TouchPhase::Ended
            }
            Some(fidl_fuchsia_ui_pointer::EventPhase::Cancel) => {
                winit_core::event::TouchPhase::Cancelled
            }
            None => return,
        };
        let (x, y) = apply_mat3(self.viewport_to_view, pos[0], pos[1]);

        let mut is_duplicate = false;
        let timestamp = ev.timestamp.unwrap_or(0);
        let is_primary = interaction.pointer_id == 0;

        if is_primary && timestamp != 0 {
            if raw_phase == winit_core::event::TouchPhase::Started {
                match self.tracker.state.get() {
                    InputState::Idle => {
                        let last_mouse = self.tracker.last_mouse_release_timestamp.get();
                        if last_mouse != 0 && timestamp.abs_diff(last_mouse) < 300_000_000 {
                            is_duplicate = true;
                        } else {
                            self.tracker
                                .state
                                .set(InputState::TouchActive { press_timestamp: timestamp });
                        }
                    }
                    InputState::MouseActive { .. } => {
                        is_duplicate = true;
                    }
                    InputState::TouchActive { .. } => {}
                }
            } else if raw_phase == winit_core::event::TouchPhase::Ended
                || raw_phase == winit_core::event::TouchPhase::Cancelled
            {
                match self.tracker.state.get() {
                    InputState::TouchActive { .. } => {
                        self.tracker.state.set(InputState::Idle);
                        self.tracker.last_touch_release_timestamp.set(timestamp);
                    }
                    _ => {
                        is_duplicate = true;
                    }
                }
            }
        }

        let finger_id = winit_core::event::FingerId::from_raw(interaction.pointer_id as usize);
        let position = dpi::PhysicalPosition::new(x as f64, y as f64);

        match raw_phase {
            winit_core::event::TouchPhase::Started => {
                winit_fuchsia::inject_window_event(
                    koid,
                    winit_core::event::WindowEvent::PointerEntered {
                        device_id: None,
                        primary: is_primary,
                        position,
                        kind: winit_core::event::PointerKind::Touch(finger_id),
                    },
                );
                if !is_duplicate {
                    winit_fuchsia::inject_window_event(
                        koid,
                        winit_core::event::WindowEvent::PointerButton {
                            device_id: None,
                            state: winit_core::event::ElementState::Pressed,
                            position,
                            primary: is_primary,
                            button: winit_core::event::ButtonSource::Touch {
                                finger_id,
                                force: None,
                            },
                        },
                    );
                }
            }
            winit_core::event::TouchPhase::Moved => {
                winit_fuchsia::inject_window_event(
                    koid,
                    winit_core::event::WindowEvent::PointerMoved {
                        device_id: None,
                        position,
                        primary: is_primary,
                        source: winit_core::event::PointerSource::Touch { finger_id, force: None },
                    },
                );
            }
            winit_core::event::TouchPhase::Ended => {
                if !is_duplicate {
                    winit_fuchsia::inject_window_event(
                        koid,
                        winit_core::event::WindowEvent::PointerButton {
                            device_id: None,
                            state: winit_core::event::ElementState::Released,
                            position,
                            primary: is_primary,
                            button: winit_core::event::ButtonSource::Touch {
                                finger_id,
                                force: None,
                            },
                        },
                    );
                }
                winit_fuchsia::inject_window_event(
                    koid,
                    winit_core::event::WindowEvent::PointerLeft {
                        device_id: None,
                        primary: is_primary,
                        position: Some(position),
                        kind: winit_core::event::PointerKind::Touch(finger_id),
                    },
                );
            }
            winit_core::event::TouchPhase::Cancelled => {
                winit_fuchsia::inject_window_event(
                    koid,
                    winit_core::event::WindowEvent::PointerLeft {
                        device_id: None,
                        primary: is_primary,
                        position: None,
                        kind: winit_core::event::PointerKind::Touch(finger_id),
                    },
                );
            }
        }
    }
}

fn spawn_touch_pump(
    proxy: fidl_fuchsia_ui_pointer::TouchSourceProxy,
    koid: u64,
    tracker: std::rc::Rc<InputEventTracker>,
    scope: &fuchsia_async::ScopeHandle,
) {
    scope.spawn_local(async move {
        let mut state = TouchDecoder::new(tracker);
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
                        state.decode(e, koid);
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

/// How many times to re-open `WindowSelf` before giving up on focus.
///
/// The window manager rejects `WatchFocused` for a koid that is not (yet) one
/// of its live windows, and at start-up we race it: the app connects before
/// the WM's `ChildViewWatcher` has resolved this view's `ViewRef`. Rejection
/// closes the channel, so the pump simply reconnects until the WM knows us.
const FOCUS_PUMP_MAX_RETRIES: u32 = 100;
const FOCUS_PUMP_RETRY_DELAY_MS: i64 = 100;

/// Feed winit this window's focus state.
///
/// The source is `camellia.window/WindowSelf.WatchFocused` (ROADMAP E0),
/// **not** `fuchsia.ui.views/ViewRefFocused`: A11 measured zero
/// `ViewRefFocused` notifications for a child view, because camellia_wm holds
/// Scenic focus and forwards input, so a child is never the resting focus
/// leaf. The injection call is unchanged — only where the bit comes from.
/// Without this a libcosmic window cannot focus a widget on activation and is
/// not typeable until something inside it is clicked.
fn spawn_focus_pump(koid: u64, keys: SharedKeys, scope: &fuchsia_async::ScopeHandle) {
    scope.spawn_local(async move {
        for attempt in 0..FOCUS_PUMP_MAX_RETRIES {
            let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
                Ok(proxy) => proxy,
                Err(e) => {
                    log::warn!("Failed to connect to camellia.window/WindowSelf: {e:?}");
                    return;
                }
            };
            let mut served_any = false;
            loop {
                let Some(view_ref) = crate::views::for_call(koid, "WatchFocused") else { return };
                match proxy.watch_focused(view_ref).await {
                    Ok(focused) => {
                        served_any = true;
                        // B25: release what this window held *before* telling
                        // it it lost focus, which is the order winit's own
                        // backends use.
                        if !focused {
                            release_held_keys(koid, &keys);
                        } else {
                            crate::chooser::note_focused(koid);
                        }
                        winit_fuchsia::inject_focus(koid, focused);
                    }
                    Err(fidl::Error::ClientChannelClosed { .. }) => break,
                    Err(e) => {
                        log::warn!("WatchFocused error: {e:?}");
                        return;
                    }
                }
            }
            if served_any {
                // The WM knew us and then hung up — it is going away, and so
                // are we. Reconnecting would spin, and (H7) would deadlock
                // the window manager's stop if we are below it.
                crate::wm_link::mark_gone("WatchFocused ended");
                return;
            }
            if attempt + 1 == FOCUS_PUMP_MAX_RETRIES {
                log::warn!(
                    "WatchFocused never accepted koid {koid}; this window will not know when \
                     it is focused"
                );
                return;
            }
            fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(
                FOCUS_PUMP_RETRY_DELAY_MS,
            ))
            .await;
        }
    });
}

/// C6c: how one `camellia.window` state reads to winit, whose view of window
/// state is two booleans.
///
/// Every state that is not the window's natural size collapses to
/// **maximized**, because that is exactly when a *restore* affordance is the
/// right thing to draw — a snapped or fullscreen window is no more "normal"
/// than a maximized one, and pressing restore on any of the three sends
/// `NORMAL`, which is what the window manager already does for all of them.
///
/// The collapse lives here, on the winit side, rather than in the protocol:
/// the two booleans are a winit detail, and the wire format keeps the real
/// state for clients that want it (a dock, a taskbar).
pub(crate) fn winit_state_flags(state: fidl_camellia_window::WindowState) -> (bool, bool, bool) {
    use fidl_camellia_window::WindowState as S;
    // `maximized` is deliberately the collapsed flag: the restore glyph
    // wants every non-natural size to read as restorable. Corners (C9) want
    // the narrow fact, so fullscreen travels on its own.
    let maximized = matches!(state, S::Maximized | S::Snapped | S::Fullscreen);
    let minimized = matches!(state, S::Minimized);
    let fullscreen = matches!(state, S::Fullscreen);
    (maximized, minimized, fullscreen)
}

/// C6c: feed winit this window's *state*, so its own headerbar can draw a
/// maximize-or-restore affordance that matches reality.
///
/// Same shape as [`spawn_focus_pump`], and for the same reason: the window
/// manager owns the fact and a child view is told nothing by Scenic. It also
/// needs the retry for the same reason — the window manager rejects a koid
/// whose `ViewRef` it has not resolved yet.
///
/// Why a client-side mirror will not do: `RequestState` is advisory and may be
/// declined, and the window manager changes state on its own (`Mod+Up`, a
/// shell's `WindowManager.Minimize`, a drag-to-edge snap). iced implements
/// "toggle maximize" as `set_maximized(!is_maximized())`, so a stale answer
/// here does not mis-draw an icon, it makes the button one-way.
/// A8 phase 2b: ask to be consulted before this window is closed, and turn the
/// window manager's request into the event winit already has for it.
///
/// **Calling this is the opt-in** -- a window whose client never asks is closed
/// unconditionally, exactly as before -- which is why the runtime always asks:
/// the toolkit above decides what to do with the event, and iced already knows
/// how (`window::Settings::exit_on_close_request` closes for an app that has
/// not opted out, and delivers `window::Event::CloseRequested` for one that
/// has). Before this, nothing on Fuchsia generated that event at all, so the
/// setting was inert and no application could say "you have unsaved changes".
/// How long to let the toolkit act on a close request before reading whether
/// the window survived. Two frames at 60 Hz, and far inside the window
/// manager's own deadline, so a decline always beats it.
const CLOSE_ANSWER_GRACE_MS: i64 = 33;

fn spawn_close_pump(koid: u64, scope: &fuchsia_async::ScopeHandle) {
    scope.spawn_local(async move {
        let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
            Ok(proxy) => proxy,
            Err(e) => {
                log::warn!("A8: failed to connect to WindowSelf for WatchCloseRequested: {e:?}");
                return;
            }
        };
        loop {
            let Some(view_ref) = crate::views::for_call(koid, "WatchCloseRequested") else {
                return;
            };
            match proxy.watch_close_requested(view_ref).await {
                Ok(()) => {
                    log::info!("A8: window manager asked window {koid} to close");
                    winit_fuchsia::inject_window_event(
                        koid,
                        winit_core::event::WindowEvent::CloseRequested,
                    );
                    // winit has no "decline" API: an application declines by
                    // simply not closing. So give the toolkit a moment to act
                    // and then read the only observable difference -- whether
                    // the window still exists.
                    //
                    // Answering here rather than letting the window manager's
                    // deadline expire is what keeps that deadline meaning
                    // "the client is wedged" instead of "the client is
                    // thinking", which is the distinction that makes forcing a
                    // close after it defensible.
                    fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(
                        CLOSE_ANSWER_GRACE_MS,
                    ))
                    .await;
                    if winit_fuchsia::is_registered(koid) {
                        log::info!("A8: window {koid} did not close; declining");
                        if let Some(view_ref) = crate::views::for_call(koid, "CancelClose") {
                            let _ = proxy.cancel_close(view_ref);
                        }
                    }
                }
                Err(fidl::Error::ClientChannelClosed { .. }) => return,
                Err(e) => {
                    log::warn!("A8: WatchCloseRequested closed: {e:?}");
                    return;
                }
            }
        }
    });
}

/// G4c (g4c_unresponsive_window.md): answers the window manager's "are you
/// there?" from the event loop, where the application's `update` and `view`
/// run -- this worker would say yes for a frozen one. The answer is the next
/// `WatchPing`.
fn spawn_ping_pump(koid: u64, scope: &fuchsia_async::ScopeHandle) {
    scope.spawn_local(async move {
        let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
            Ok(proxy) => proxy,
            Err(e) => {
                log::warn!("G4c: failed to connect to WindowSelf for WatchPing: {e:?}");
                return;
            }
        };
        loop {
            let Some(view_ref) = crate::views::for_call(koid, "WatchPing") else { return };
            if let Err(e) = proxy.watch_ping(view_ref).await {
                if !e.is_closed() {
                    log::warn!("G4c: WatchPing: {e:?}");
                }
                return;
            }
            let (there, answer) = futures::channel::oneshot::channel();
            winit_fuchsia::run_on_loop(Box::new(move || {
                let _ = there.send(());
            }));
            if answer.await.is_err() {
                return;
            }
        }
    });
}

/// The windows the window manager last reported minimized, by koid: an
/// "un-minimize" means something only for them (see `unminimize_request`).
static MINIMIZED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<u64>>> =
    std::sync::LazyLock::new(Default::default);

/// Whether the window manager last reported window `koid` minimized.
pub(crate) fn is_minimized(koid: u64) -> bool {
    MINIMIZED.lock().unwrap().contains(&koid)
}

/// What an un-minimize (`set_minimized(false)`) asks of the window manager:
/// a minimized window returns to normal; any other window is left as it is.
/// libcosmic un-minimizes on every activation (an Open With document, a
/// second launch) in case the window was minimized, and on Wayland that does
/// nothing to a window that is not; asking for NORMAL instead took a snapped
/// or maximized window out of its place.
pub(crate) fn unminimize_request(minimized: bool) -> Option<fidl_camellia_window::WindowState> {
    minimized.then_some(fidl_camellia_window::WindowState::Normal)
}

fn spawn_state_pump(koid: u64, scope: &fuchsia_async::ScopeHandle) {
    scope.spawn_local(async move {
        for attempt in 0..FOCUS_PUMP_MAX_RETRIES {
            let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
                Ok(proxy) => proxy,
                Err(e) => {
                    log::warn!("C6c: failed to connect to camellia.window/WindowSelf: {e:?}");
                    return;
                }
            };
            let mut served_any = false;
            loop {
                let Some(view_ref) = crate::views::for_call(koid, "WatchState") else { return };
                match proxy.watch_state(view_ref).await {
                    Ok(state) => {
                        served_any = true;
                        let (maximized, minimized, fullscreen) = winit_state_flags(state);
                        {
                            let mut set = MINIMIZED.lock().unwrap();
                            if minimized {
                                set.insert(koid);
                            } else {
                                set.remove(&koid);
                            }
                        }
                        log::info!(
                            "C6c: window state {state:?} (maximized={maximized}, \
                             minimized={minimized}, fullscreen={fullscreen})"
                        );
                        winit_fuchsia::inject_window_state(koid, maximized, minimized, fullscreen);
                    }
                    Err(fidl::Error::ClientChannelClosed { .. }) => break,
                    Err(e) => {
                        log::warn!("C6c: WatchState error: {e:?}");
                        return;
                    }
                }
            }
            if served_any {
                return;
            }
            if attempt + 1 == FOCUS_PUMP_MAX_RETRIES {
                log::warn!(
                    "C6c: WatchState never accepted koid {koid}; this window's maximize \
                     button will not toggle"
                );
                return;
            }
            fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(
                FOCUS_PUMP_RETRY_DELAY_MS,
            ))
            .await;
        }
    });
}

fn compute_winit_modifiers(
    pressed: &std::collections::HashSet<fidl_fuchsia_input::Key>,
) -> winit_core::event::Modifiers {
    use winit_core::keyboard::{ModifiersKeys, ModifiersState};

    let mut state = ModifiersState::empty();
    let mut pressed_mods = ModifiersKeys::empty();

    let lshift = pressed.contains(&fidl_fuchsia_input::Key::LeftShift);
    let rshift = pressed.contains(&fidl_fuchsia_input::Key::RightShift);
    if lshift || rshift {
        state |= ModifiersState::SHIFT;
    }
    pressed_mods.set(ModifiersKeys::LSHIFT, lshift);
    pressed_mods.set(ModifiersKeys::RSHIFT, rshift);

    let lctrl = pressed.contains(&fidl_fuchsia_input::Key::LeftCtrl);
    let rctrl = pressed.contains(&fidl_fuchsia_input::Key::RightCtrl);
    if lctrl || rctrl {
        state |= ModifiersState::CONTROL;
    }
    pressed_mods.set(ModifiersKeys::LCONTROL, lctrl);
    pressed_mods.set(ModifiersKeys::RCONTROL, rctrl);

    let lalt = pressed.contains(&fidl_fuchsia_input::Key::LeftAlt);
    let ralt = pressed.contains(&fidl_fuchsia_input::Key::RightAlt);
    if lalt || ralt {
        state |= ModifiersState::ALT;
    }
    pressed_mods.set(ModifiersKeys::LALT, lalt);
    pressed_mods.set(ModifiersKeys::RALT, ralt);

    let lmeta = pressed.contains(&fidl_fuchsia_input::Key::LeftMeta);
    let rmeta = pressed.contains(&fidl_fuchsia_input::Key::RightMeta);
    if lmeta || rmeta {
        state |= ModifiersState::META;
    }
    pressed_mods.set(ModifiersKeys::LMETA, lmeta);
    pressed_mods.set(ModifiersKeys::RMETA, rmeta);

    winit_core::event::Modifiers::new(state, pressed_mods)
}

fn hid_usage_to_winit_keycode(
    hid: u32,
) -> (winit_core::keyboard::PhysicalKey, Option<winit_core::keyboard::NamedKey>) {
    use winit_core::keyboard::{KeyCode, NamedKey, PhysicalKey};
    let (code, named) = match hid {
        0x04 => (KeyCode::KeyA, None),
        0x05 => (KeyCode::KeyB, None),
        0x06 => (KeyCode::KeyC, None),
        0x07 => (KeyCode::KeyD, None),
        0x08 => (KeyCode::KeyE, None),
        0x09 => (KeyCode::KeyF, None),
        0x0a => (KeyCode::KeyG, None),
        0x0b => (KeyCode::KeyH, None),
        0x0c => (KeyCode::KeyI, None),
        0x0d => (KeyCode::KeyJ, None),
        0x0e => (KeyCode::KeyK, None),
        0x0f => (KeyCode::KeyL, None),
        0x10 => (KeyCode::KeyM, None),
        0x11 => (KeyCode::KeyN, None),
        0x12 => (KeyCode::KeyO, None),
        0x13 => (KeyCode::KeyP, None),
        0x14 => (KeyCode::KeyQ, None),
        0x15 => (KeyCode::KeyR, None),
        0x16 => (KeyCode::KeyS, None),
        0x17 => (KeyCode::KeyT, None),
        0x18 => (KeyCode::KeyU, None),
        0x19 => (KeyCode::KeyV, None),
        0x1a => (KeyCode::KeyW, None),
        0x1b => (KeyCode::KeyX, None),
        0x1c => (KeyCode::KeyY, None),
        0x1d => (KeyCode::KeyZ, None),
        0x1e => (KeyCode::Digit1, None),
        0x1f => (KeyCode::Digit2, None),
        0x20 => (KeyCode::Digit3, None),
        0x21 => (KeyCode::Digit4, None),
        0x22 => (KeyCode::Digit5, None),
        0x23 => (KeyCode::Digit6, None),
        0x24 => (KeyCode::Digit7, None),
        0x25 => (KeyCode::Digit8, None),
        0x26 => (KeyCode::Digit9, None),
        0x27 => (KeyCode::Digit0, None),
        0x28 => (KeyCode::Enter, Some(NamedKey::Enter)),
        0x29 => (KeyCode::Escape, Some(NamedKey::Escape)),
        0x2a => (KeyCode::Backspace, Some(NamedKey::Backspace)),
        0x2b => (KeyCode::Tab, Some(NamedKey::Tab)),
        0x2c => (KeyCode::Space, None),
        0x2d => (KeyCode::Minus, None),
        0x2e => (KeyCode::Equal, None),
        0x2f => (KeyCode::BracketLeft, None),
        0x30 => (KeyCode::BracketRight, None),
        0x31 => (KeyCode::Backslash, None),
        0x33 => (KeyCode::Semicolon, None),
        0x34 => (KeyCode::Quote, None),
        0x35 => (KeyCode::Backquote, None),
        0x36 => (KeyCode::Comma, None),
        0x37 => (KeyCode::Period, None),
        0x38 => (KeyCode::Slash, None),
        0x39 => (KeyCode::CapsLock, Some(NamedKey::CapsLock)),
        0x3a => (KeyCode::F1, Some(NamedKey::F1)),
        0x3b => (KeyCode::F2, Some(NamedKey::F2)),
        0x3c => (KeyCode::F3, Some(NamedKey::F3)),
        0x3d => (KeyCode::F4, Some(NamedKey::F4)),
        0x3e => (KeyCode::F5, Some(NamedKey::F5)),
        0x3f => (KeyCode::F6, Some(NamedKey::F6)),
        0x40 => (KeyCode::F7, Some(NamedKey::F7)),
        0x41 => (KeyCode::F8, Some(NamedKey::F8)),
        0x42 => (KeyCode::F9, Some(NamedKey::F9)),
        0x43 => (KeyCode::F10, Some(NamedKey::F10)),
        0x44 => (KeyCode::F11, Some(NamedKey::F11)),
        0x45 => (KeyCode::F12, Some(NamedKey::F12)),
        0x49 => (KeyCode::Insert, Some(NamedKey::Insert)),
        0x4a => (KeyCode::Home, Some(NamedKey::Home)),
        0x4b => (KeyCode::PageUp, Some(NamedKey::PageUp)),
        0x4c => (KeyCode::Delete, Some(NamedKey::Delete)),
        0x4d => (KeyCode::End, Some(NamedKey::End)),
        0x4e => (KeyCode::PageDown, Some(NamedKey::PageDown)),
        0x4f => (KeyCode::ArrowRight, Some(NamedKey::ArrowRight)),
        0x50 => (KeyCode::ArrowLeft, Some(NamedKey::ArrowLeft)),
        0x51 => (KeyCode::ArrowDown, Some(NamedKey::ArrowDown)),
        0x52 => (KeyCode::ArrowUp, Some(NamedKey::ArrowUp)),
        0xe0 => (KeyCode::ControlLeft, Some(NamedKey::Control)),
        0xe1 => (KeyCode::ShiftLeft, Some(NamedKey::Shift)),
        0xe2 => (KeyCode::AltLeft, Some(NamedKey::Alt)),
        0xe3 => (KeyCode::MetaLeft, Some(NamedKey::Meta)),
        0xe4 => (KeyCode::ControlRight, Some(NamedKey::Control)),
        0xe5 => (KeyCode::ShiftRight, Some(NamedKey::Shift)),
        0xe6 => (KeyCode::AltRight, Some(NamedKey::Alt)),
        0xe7 => (KeyCode::MetaRight, Some(NamedKey::Meta)),
        _ => {
            return (
                PhysicalKey::Unidentified(winit_core::keyboard::NativeKeyCode::Unidentified),
                None,
            );
        }
    };
    (PhysicalKey::Code(code), named)
}

/// Convert one `fuchsia.ui.input3` key into the winit `KeyEvent` the runtime
/// injects into the event loop.
///
/// Kept pure (no FIDL I/O, no globals) so the conversion is unit-testable
/// off-device. Two properties this path depends on are load-bearing enough to
/// have their own tests (see `mod tests`):
///
/// * `key_meaning` wins over the US_QWERTY fallback, so a non-US layout's
///   codepoint survives the WM's input3 interposer intact (ROADMAP_WM A11/A12).
/// * both `text` and `text_with_all_modifiers` are populated for printable
///   keys — cosmic's `iced_winit` builds the *inserted* text from the latter
///   (README.md §9), so dropping it silently breaks all text entry.
fn to_winit_key_event(
    key: fidl_fuchsia_input::Key,
    key_meaning: Option<fidl_fuchsia_ui_input3::KeyMeaning>,
    phase: winit_core::event::ElementState,
    mods: winit_core::event::Modifiers,
) -> winit_core::event::KeyEvent {
    let hid_usage = keymaps::usages::input3_key_to_hid_usage(key);
    let code_point = match key_meaning {
        Some(fidl_fuchsia_ui_input3::KeyMeaning::Codepoint(cp)) if cp != 0 => Some(cp),
        _ => keymaps::US_QWERTY.hid_usage_to_code_point_for_mods(
            hid_usage,
            mods.state().shift_key(),
            false,
        ),
    };

    let (physical_key, named_key_opt) = hid_usage_to_winit_keycode(hid_usage);

    let mut logical_key =
        winit_core::keyboard::Key::Unidentified(winit_core::keyboard::NativeKey::Unidentified);
    let mut key_without_modifiers = logical_key.clone();
    let mut text = None;

    if let Some(named) = named_key_opt {
        logical_key = winit_core::keyboard::Key::Named(named);
        key_without_modifiers = logical_key.clone();
        if let Some(t) = logical_key.to_text() {
            text = Some(smol_str::SmolStr::new(t));
        }
    } else if let Some(cp) = code_point {
        if let Some(ch) = char::from_u32(cp) {
            if !ch.is_control() {
                let mut tmp = [0u8; 4];
                let s = &*ch.encode_utf8(&mut tmp);
                logical_key = winit_core::keyboard::Key::Character(smol_str::SmolStr::new(s));
                text = Some(smol_str::SmolStr::new(s));
            }
        }

        let cp_no_mods =
            keymaps::US_QWERTY.hid_usage_to_code_point_for_mods(hid_usage, false, false);
        if let Some(cp_no) = cp_no_mods {
            if let Some(ch_no) = char::from_u32(cp_no) {
                if !ch_no.is_control() {
                    let mut tmp = [0u8; 4];
                    let s_no = ch_no.encode_utf8(&mut tmp);
                    key_without_modifiers =
                        winit_core::keyboard::Key::Character(smol_str::SmolStr::new(s_no));
                }
            }
        }
    }

    let location = match physical_key {
        winit_core::keyboard::PhysicalKey::Code(
            winit_core::keyboard::KeyCode::ShiftLeft
            | winit_core::keyboard::KeyCode::ControlLeft
            | winit_core::keyboard::KeyCode::AltLeft
            | winit_core::keyboard::KeyCode::MetaLeft,
        ) => winit_core::keyboard::KeyLocation::Left,
        winit_core::keyboard::PhysicalKey::Code(
            winit_core::keyboard::KeyCode::ShiftRight
            | winit_core::keyboard::KeyCode::ControlRight
            | winit_core::keyboard::KeyCode::AltRight
            | winit_core::keyboard::KeyCode::MetaRight,
        ) => winit_core::keyboard::KeyLocation::Right,
        _ => winit_core::keyboard::KeyLocation::Standard,
    };

    winit_core::event::KeyEvent {
        physical_key,
        logical_key,
        // cosmic's iced_winit conversion (iced/winit/src/conversion.rs) builds
        // the *inserted* text from `text_with_all_modifiers`, not `text`, on
        // non-wasm targets. If this is None, iced's `KeyPressed.text` is None
        // and `text_input` never inserts a character (you get a blinking cursor
        // but no typing). Our `text` already reflects shift, and text_input
        // filters control chars, so mirror it here.
        text: text.clone(),
        location,
        state: phase,
        repeat: false,
        text_with_all_modifiers: text,
        key_without_modifiers,
    }
}

/// B25: the held-key state one window's keyboard listener and focus pump
/// share. Both run on the runtime's single-threaded executor.
type SharedKeys = std::rc::Rc<std::cell::RefCell<KeyboardState>>;

#[derive(Default)]
struct KeyboardState {
    tracker: crate::keys::KeyTracker,
    /// The modifiers last reported to winit, so `ModifiersChanged` fires only
    /// on a change -- whichever of the two paths caused it.
    last_mods: winit_core::event::Modifiers,
}

impl KeyboardState {
    /// The modifiers now in effect, if they differ from the last reported.
    fn modifiers_changed(&mut self) -> Option<winit_core::event::Modifiers> {
        let now = compute_winit_modifiers(self.tracker.held());
        if now == self.last_mods {
            return None;
        }
        self.last_mods = now;
        Some(now)
    }
}

/// B25: the window lost the keyboard, so release every key it holds --
/// synthetically, as winit's own backends do -- and report the modifiers
/// empty. Without this a key held across a focus change stayed held here.
fn release_held_keys(koid: u64, keys: &SharedKeys) {
    let mut state = keys.borrow_mut();
    let released = state.tracker.focus_lost();
    if released.is_empty() {
        return;
    }
    log::info!("B25: focus lost with {} held key(s); releasing them", released.len());
    let mods = state.modifiers_changed();
    let empty = compute_winit_modifiers(state.tracker.held());
    drop(state);
    for key in released {
        winit_fuchsia::inject_window_event(
            koid,
            winit_core::event::WindowEvent::KeyboardInput {
                device_id: None,
                event: to_winit_key_event(
                    key,
                    None,
                    winit_core::event::ElementState::Released,
                    empty,
                ),
                is_synthetic: true,
            },
        );
    }
    if let Some(mods) = mods {
        winit_fuchsia::inject_window_event(
            koid,
            winit_core::event::WindowEvent::ModifiersChanged(mods),
        );
    }
}

/// U5: every key this process's windows were sent, process-wide
/// (`input/keys_received_total`): what proves a key behind the lock screen
/// reached no app.
static KEYS_RECEIVED: std::sync::OnceLock<fuchsia_inspect::UintProperty> =
    std::sync::OnceLock::new();

/// BR1: interactive child viewports whose pointer injector is registered
/// (`input/child_injectors_total`): a press there now reaches the child.
static CHILD_INJECTORS: std::sync::OnceLock<fuchsia_inspect::UintProperty> =
    std::sync::OnceLock::new();

pub(crate) fn child_injector_registered() {
    if let Some(count) = CHILD_INJECTORS.get() {
        use fuchsia_inspect::NumericProperty;
        count.add(1);
    }
}

pub(crate) fn publish_input_metrics(root: &fuchsia_inspect::Node) {
    let node = root.create_child("input");
    let _ = KEYS_RECEIVED.set(node.create_uint("keys_received_total", 0));
    let _ = CHILD_INJECTORS.set(node.create_uint("child_injectors_total", 0));
    root.record(node);
}

fn spawn_keyboard_listener(
    view_ref: fidl_fuchsia_ui_views::ViewRef,
    koid: u64,
    keys: SharedKeys,
    scope: &fuchsia_async::ScopeHandle,
) -> Result<(), anyhow::Error> {
    let keyboard =
        fuchsia_component::client::connect_to_protocol::<fidl_fuchsia_ui_input3::KeyboardMarker>()?;
    let (listener_client, mut listener_stream) =
        fidl::endpoints::create_request_stream::<fidl_fuchsia_ui_input3::KeyboardListenerMarker>();

    scope.spawn_local(async move {
        if let Err(e) = keyboard.add_listener(view_ref, listener_client).await {
            log::warn!("Keyboard.add_listener failed: {:?}", e);
            return;
        }
        let mut sink_generation = crate::key_sink::generation(koid);
        while let Ok(Some(req)) = listener_stream.try_next().await {
            match req {
                fidl_fuchsia_ui_input3::KeyboardListenerRequest::OnKeyEvent {
                    event,
                    responder,
                } => {
                    let _ = responder.send(fidl_fuchsia_ui_input3::KeyEventStatus::Handled);
                    if let Some(count) = KEYS_RECEIVED.get() {
                        use fuchsia_inspect::NumericProperty;
                        count.add(1);
                    }
                    // BR6 (#8): a sink installed since the last event takes
                    // the releases of keys the toolkit holds, so release
                    // them here first (B25's synthetic releases).
                    let generation = crate::key_sink::generation(koid);
                    if generation != sink_generation {
                        sink_generation = generation;
                        if crate::key_sink::has_key_sink_for(koid) {
                            release_held_keys(koid, &keys);
                        }
                    }
                    // BR1: an embedded view that has the keyboard takes the
                    // event before the toolkit sees it (`key_sink.rs`).
                    if crate::key_sink::offer(koid, &event) {
                        continue;
                    }

                    let key = match event.key {
                        Some(k) => k,
                        None => continue,
                    };

                    let Some(type_) = event.type_ else { continue };

                    // B25: `SYNC`/`CANCEL` are honoured (synthetic press /
                    // release) and deduplicated against what this window
                    // already believes, so a `CANCEL` the window manager sends
                    // after a focus loss already released the key is silent.
                    let (edge, changed, mods) = {
                        let mut state = keys.borrow_mut();
                        let Some(edge) = state.tracker.on_event(key, type_) else { continue };
                        let changed = state.modifiers_changed();
                        (edge, changed, state.last_mods)
                    };

                    if let Some(mods) = changed {
                        winit_fuchsia::inject_window_event(
                            koid,
                            winit_core::event::WindowEvent::ModifiersChanged(mods),
                        );
                    }

                    // A synthetic edge states that a key is or is no longer
                    // down; it types nothing, so it carries no meaning.
                    let meaning = if edge.synthetic { None } else { event.key_meaning };
                    winit_fuchsia::inject_window_event(
                        koid,
                        winit_core::event::WindowEvent::KeyboardInput {
                            device_id: None,
                            event: to_winit_key_event(key, meaning, edge.state, mods),
                            is_synthetic: edge.synthetic,
                        },
                    );
                }
            }
        }
    });
    Ok(())
}

pub fn spawn_input_pumps(
    window: &crate::flatland::FuchsiaWindow,
    koid: u64,
    scope: &fuchsia_async::ScopeHandle,
) {
    let tracker = std::rc::Rc::new(InputEventTracker::new());
    spawn_mouse_pump(window.mouse_source.clone(), koid, tracker.clone(), scope);
    spawn_touch_pump(window.touch_source.clone(), koid, tracker, scope);
    let keys = SharedKeys::default();
    spawn_focus_pump(koid, keys.clone(), scope);
    spawn_state_pump(koid, scope);
    spawn_close_pump(koid, scope);
    spawn_ping_pump(koid, scope);
    if let Ok(kb_view_ref) = fuchsia_scenic::duplicate_view_ref(&window.view_ref) {
        if let Err(e) = spawn_keyboard_listener(kb_view_ref, koid, keys, scope) {
            log::warn!("Failed to spawn keyboard listener: {:?}", e);
        }
    }
}

/// A8 phase 4a: pointer and keyboard, for an E1 shell surface.
///
/// A panel is clicked and can host a menu, so it wants both input streams. It
/// has no focus, no window state and no close negotiation, so
/// `spawn_focus_pump`, `spawn_state_pump`, `spawn_close_pump` and
/// `spawn_ping_pump` are omitted —
/// they would ask the window manager about a koid it has no window for, and
/// the focus pump's retry budget turns that into 200 rejected round trips.
pub fn spawn_shell_input_pumps(
    window: &crate::flatland::FuchsiaWindow,
    koid: u64,
    scope: &fuchsia_async::ScopeHandle,
) {
    let tracker = std::rc::Rc::new(InputEventTracker::new());
    spawn_mouse_pump(window.mouse_source.clone(), koid, tracker.clone(), scope);
    spawn_touch_pump(window.touch_source.clone(), koid, tracker, scope);
    // No focus pump for a shell surface, so only the window manager's
    // `CANCEL`/`SYNC` move this tracker (B25).
    if let Ok(kb_view_ref) = fuchsia_scenic::duplicate_view_ref(&window.view_ref) {
        if let Err(e) = spawn_keyboard_listener(kb_view_ref, koid, SharedKeys::default(), scope) {
            log::warn!("Failed to spawn keyboard listener: {:?}", e);
        }
    }
}

/// A8 phase 3: pointer only.
///
/// A popup needs its mouse and touch streams -- a menu whose items cannot be
/// clicked is not a menu -- and none of the rest. It never holds keyboard
/// focus, has no window state, and is closed by `Popup.OnDismissed` rather
/// than by the close negotiation, so `spawn_focus_pump`, `spawn_state_pump`,
/// `spawn_close_pump` and the keyboard listener would all be asking the window
/// manager about a koid it does not have a window for.
pub fn spawn_popup_input_pumps(
    window: &crate::flatland::FuchsiaWindow,
    koid: u64,
    scope: &fuchsia_async::ScopeHandle,
) {
    let tracker = std::rc::Rc::new(InputEventTracker::new());
    spawn_mouse_pump(window.mouse_source.clone(), koid, tracker.clone(), scope);
    spawn_touch_pump(window.touch_source.clone(), koid, tracker, scope);
}

#[cfg(test)]
mod tests {
    use super::*;
    use fidl_fuchsia_input::Key;
    use fidl_fuchsia_ui_input3::KeyMeaning;
    use winit_core::event::ElementState;
    use winit_core::keyboard::{Key as WKey, ModifiersState};

    /// Found on FEMU: an Open With took the Text Editor out of its snapped
    /// half, because libcosmic un-minimizes on every activation.
    #[test]
    fn un_minimizing_moves_only_a_minimized_window() {
        assert_eq!(unminimize_request(true), Some(fidl_camellia_window::WindowState::Normal));
        assert_eq!(unminimize_request(false), None);
    }

    fn mods(state: ModifiersState) -> winit_core::event::Modifiers {
        winit_core::event::Modifiers::new(state, winit_core::keyboard::ModifiersKeys::empty())
    }

    /// README.md §9 / ROADMAP_WM A11: cosmic's `iced_winit` builds the text it
    /// inserts from `text_with_all_modifiers`. If this regresses to `None`,
    /// every libcosmic text field silently stops accepting input (blinking
    /// cursor, no characters) — so assert both fields are populated and equal.
    #[test]
    fn printable_key_populates_text_and_text_with_all_modifiers() {
        let ev = to_winit_key_event(
            Key::A,
            Some(KeyMeaning::Codepoint('a' as u32)),
            ElementState::Pressed,
            mods(ModifiersState::empty()),
        );
        assert_eq!(ev.text.as_deref(), Some("a"));
        assert_eq!(ev.text_with_all_modifiers.as_deref(), Some("a"));
    }

    /// Shift must reach the inserted text, not just the modifier state.
    #[test]
    fn shifted_key_inserts_uppercase_but_keeps_unmodified_key() {
        let ev = to_winit_key_event(
            Key::A,
            Some(KeyMeaning::Codepoint('A' as u32)),
            ElementState::Pressed,
            mods(ModifiersState::SHIFT),
        );
        assert_eq!(ev.text_with_all_modifiers.as_deref(), Some("A"));
        assert_eq!(ev.logical_key, WKey::Character("A".into()));
        assert_eq!(ev.key_without_modifiers, WKey::Character("a".into()));
    }

    /// A11 E7 / A12: `key_meaning` is authoritative and must beat the
    /// US_QWERTY fallback, otherwise a non-US layout's characters are lost the
    /// moment the WM's input3 interposer forwards them.
    #[test]
    fn key_meaning_wins_over_us_qwerty_fallback() {
        // Physical US_QWERTY `Q`, but the layout means `a` (AZERTY).
        let ev = to_winit_key_event(
            Key::Q,
            Some(KeyMeaning::Codepoint('a' as u32)),
            ElementState::Pressed,
            mods(ModifiersState::empty()),
        );
        assert_eq!(ev.text_with_all_modifiers.as_deref(), Some("a"));
    }

    /// With no usable meaning, fall back to the US_QWERTY keymap rather than
    /// dropping the character.
    #[test]
    fn absent_key_meaning_falls_back_to_us_qwerty() {
        let ev =
            to_winit_key_event(Key::Q, None, ElementState::Pressed, mods(ModifiersState::empty()));
        assert_eq!(ev.text_with_all_modifiers.as_deref(), Some("q"));

        // A zero codepoint is "no meaning", not the NUL character.
        let ev = to_winit_key_event(
            Key::Q,
            Some(KeyMeaning::Codepoint(0)),
            ElementState::Pressed,
            mods(ModifiersState::empty()),
        );
        assert_eq!(ev.text_with_all_modifiers.as_deref(), Some("q"));
    }

    /// Named keys (Enter/Escape/arrows) must not masquerade as inserted text
    /// beyond what winit itself defines, and must carry a `Named` logical key.
    #[test]
    fn named_keys_map_to_named_logical_keys() {
        let ev = to_winit_key_event(
            Key::Escape,
            Some(KeyMeaning::NonPrintableKey(fidl_fuchsia_ui_input3::NonPrintableKey::Escape)),
            ElementState::Pressed,
            mods(ModifiersState::empty()),
        );
        assert!(matches!(ev.logical_key, WKey::Named(_)));
        assert_eq!(ev.key_without_modifiers, ev.logical_key);
    }

    // --- C6c ---------------------------------------------------------

    /// The state collapse, and with it the toggle round-trip that the whole
    /// feature turns on: iced implements "toggle maximize" as
    /// `set_maximized(!is_maximized())`, so if a maximized window reported
    /// `false` the button could only ever maximize — which is precisely how
    /// this path behaved before C6c, when `is_maximized` was a hard-coded
    /// `false`.
    #[test]
    fn window_state_collapses_to_winit_booleans() {
        use fidl_camellia_window::WindowState as S;

        assert_eq!(winit_state_flags(S::Normal), (false, false, false));
        assert_eq!(winit_state_flags(S::Maximized), (true, false, false));
        assert_eq!(winit_state_flags(S::Minimized), (false, true, false));
        // Decision 4: not at its natural size, so it wants a restore
        // affordance, same as maximized.
        assert_eq!(winit_state_flags(S::Snapped), (true, false, false));
        // C9: fullscreen is *also* maximized for the glyph, and the only state
        // that squares a window's corners -- two questions, two flags.
        assert_eq!(winit_state_flags(S::Fullscreen), (true, false, true));
    }

    /// The round trip a user performs: normal -> click maximize -> maximized ->
    /// click again -> normal. The second click is only correct if the state
    /// reported back in between says `true`.
    #[test]
    fn maximize_toggles_rather_than_latching() {
        use fidl_camellia_window::WindowState as S;

        // Starting at Normal, iced's toggle asks for maximize.
        let (is_max, _, _) = winit_state_flags(S::Normal);
        assert!(!is_max, "a normal window must not claim to be maximized");
        let requested = !is_max; // what set_maximized receives
        assert!(requested, "the first click asks to maximize");

        // The window manager honours it and reports back.
        let (is_max, _, _) = winit_state_flags(S::Maximized);
        assert!(is_max);
        let requested = !is_max;
        assert!(!requested, "the second click must ask to restore, not to re-maximize");
    }
}
