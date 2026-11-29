// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G4.2 — the pointer interposer's FIDL half.
//!
//! With an infinite hit region on the WM's own view, Scenic delivers every
//! mouse sample to the WM. Samples that belong to a client are handed back to
//! it through `fuchsia.ui.pointerinjector`: one `Device` per window, context =
//! the WM's view, target = that window's view.
//!
//! The decisions live in [`crate::render::injection`] (pure, unit-tested); this
//! module only executes them. The full spike record — why `EXCLUSIVE_TARGET`,
//! why the latch is WM-side, and why the capability is safe to hold — is
//! [documentation/g4_wm_cursor.md](../../documentation/g4_wm_cursor.md) §7.3
//! and §5.
//!
//! **Availability.** `fuchsia.ui.pointerinjector.Registry` is `use`d as
//! optional. Absent, [`Interposer::is_available`] is false, the WM keeps its
//! per-chrome finite hit regions, and the desktop behaves exactly as it did
//! before G4 (with the WM-drawn cursor still tracking hover events). That is
//! the G4 fallback path, reached by routing rather than by a code branch
//! anyone has to remember to test.

use std::collections::HashMap;

use anyhow::{Context, Error};
use fidl_fuchsia_ui_pointer::MouseDeviceInfo;
use fidl_fuchsia_ui_pointerinjector as pi;
use fidl_fuchsia_ui_views as ui_views;
use fuchsia_component::client::connect_to_protocol;
use log::{info, warn};

use crate::layout::TileId;
use crate::pointer::MouseSample;

/// How long a `Registry.Register` may take before the sample is dropped
/// and the window retried on the next one.
const REGISTER_DEADLINE_MS: i64 = 2_000;
use crate::render::injection::{DeviceLedger, DeviceOp, InjectAction};

/// Column-major identity, the `Mat3` `Viewport.viewport_to_context_transform`
/// wants. The WM injects in its own view's coordinate space, so the viewport
/// *is* the context and no mapping is needed; Scenic still hands each child its
/// own `viewport_to_view_transform`, which clients already honor (README §9).
const IDENTITY_MAT3: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

pub struct Interposer {
    registry: Option<pi::RegistryProxy>,
    ledger: DeviceLedger,
    devices: HashMap<TileId, pi::DeviceProxy>,
    /// Mirrored from the upstream device so re-injected events keep the same
    /// button priority and scroll ranges the platform gave us.
    device_info: Option<MouseDeviceInfo>,
    /// Display extent, for the injector viewport.
    viewport: (f32, f32),
    /// Count of successfully registered devices over the session, for the
    /// bring-up log and B7-style accounting.
    pub registrations: u64,
    /// Injection calls that failed (channel closed because the target left the
    /// view tree, typically). Non-fatal; the device is dropped and re-created
    /// on the next sample.
    pub inject_errors: u64,
}

impl Interposer {
    /// Connect to the registry. Never fails the WM: an unroutable capability
    /// leaves the interposer disabled, which is the documented fallback.
    pub fn new() -> Self {
        let registry = match connect_to_protocol::<pi::RegistryMarker>() {
            Ok(p) => {
                info!("G4: pointerinjector.Registry connected; interposer enabled");
                Some(p)
            }
            Err(e) => {
                warn!(
                    "G4: pointerinjector.Registry unavailable ({e:?}); \
                     falling back to chrome-only pointer routing"
                );
                None
            }
        };
        Self {
            registry,
            ledger: DeviceLedger::new(),
            devices: HashMap::new(),
            device_info: None,
            viewport: (1.0, 1.0),
            registrations: 0,
            inject_errors: 0,
        }
    }

    pub fn is_available(&self) -> bool {
        self.registry.is_some()
    }

    /// Record the display extent. The injector viewport must cover the region
    /// events are injected in, so it tracks the WM's own logical size.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = (width.max(1.0), height.max(1.0));
    }

    pub fn set_device_info(&mut self, info: MouseDeviceInfo) {
        self.device_info = Some(info);
    }

    /// Perform one routing decision's [`InjectAction`]s.
    ///
    /// `view_ref_for` resolves a window to its `ViewRef` — the WM holds these
    /// from `ChildViewWatcher.get_view_ref()`. A window whose view ref has not
    /// resolved yet simply gets no injection: it cannot be the target of a
    /// `Config` without one, and dropping the *sample* is correct (the window
    /// is not on screen yet either) -- but the **router must be told**, which
    /// is what the return value is for.
    ///
    /// Returns the windows whose actions were **not delivered**, covering all
    /// three ways one can be dropped: the view ref has not resolved, the device
    /// would not register, and the write failed.
    ///
    /// That return value is not decoration. An undelivered action leaves the
    /// router believing the stream is open, so the next sample emits `Change`
    /// -- and a `Change` with no preceding `Add` is not a stream Scenic
    /// accepts: it answers `invalid event stream: invalid-start` and **closes
    /// the channel**. Without this the window takes pointer input again only if
    /// something happens to close and reopen its stream, which is to say:
    /// never, while the pointer stays inside it.
    pub async fn apply(
        &mut self,
        actions: &[InjectAction],
        sample: &MouseSample,
        wm_view_ref: &ui_views::ViewRef,
        view_ref_for: &dyn Fn(&TileId) -> Option<ui_views::ViewRef>,
    ) -> Vec<TileId> {
        let mut failed = Vec::new();
        if self.registry.is_none() || actions.is_empty() {
            return failed;
        }
        for action in actions {
            let id = action.tile();
            let phase = match action {
                InjectAction::Add(_) => pi::EventPhase::Add,
                InjectAction::Change(_) => pi::EventPhase::Change,
                InjectAction::Remove(_) => pi::EventPhase::Remove,
                InjectAction::Cancel(_) => pi::EventPhase::Cancel,
            };
            // A stream being closed for a window that has already gone needs no
            // device; skip rather than registering one just to say goodbye.
            if matches!(phase, pi::EventPhase::Remove | pi::EventPhase::Cancel)
                && !self.ledger.is_registered(id)
            {
                continue;
            }
            if let Some(DeviceOp::Register(_)) = self.ledger.ensure(id) {
                let target = match view_ref_for(id) {
                    Some(vr) => vr,
                    None => {
                        // Undo the ledger entry so a later sample retries once
                        // the view ref resolves -- and **report it**, so the
                        // router stops believing this window has an open
                        // stream. A dropped `Add` used to be silent here, and
                        // the next sample then made a `Change` the first event
                        // a freshly registered device ever saw.
                        self.ledger.remove(id);
                        failed.push(id.clone());
                        continue;
                    }
                };
                if let Err(e) = self.register_device(id, wm_view_ref, target, sample).await {
                    warn!("G4: failed to register injector for {id}: {e:?}");
                    self.ledger.remove(id);
                    failed.push(id.clone());
                    continue;
                }
            }
            if let Some(device) = self.devices.get(id) {
                let event = build_event(sample, phase);
                if let Err(e) = device.inject_events(vec![event]) {
                    // The injector channel closes when the target leaves the
                    // view tree (the FIDL's connectivity invariant). Drop the
                    // device; the next sample re-registers if the window is
                    // somehow still alive.
                    warn!("G4: inject into {id} failed ({e:?}); dropping its device");
                    self.inject_errors += 1;
                    self.forget(id);
                    failed.push(id.clone());
                }
            }
        }
        failed
    }

    async fn register_device(
        &mut self,
        id: &TileId,
        context: &ui_views::ViewRef,
        target: ui_views::ViewRef,
        sample: &MouseSample,
    ) -> Result<(), Error> {
        let registry = self.registry.as_ref().expect("checked by the caller");
        let (device_proxy, device_server) = fidl::endpoints::create_proxy::<pi::DeviceMarker>();
        let context = fuchsia_scenic::duplicate_view_ref(context)
            .context("duplicate WM view ref for injector context")?;
        let (w, h) = self.viewport;
        let info = self.device_info.as_ref();
        let config = pi::Config {
            device_id: Some(sample.device_id),
            device_type: Some(pi::DeviceType::Mouse),
            context: Some(pi::Context::View(context)),
            target: Some(pi::Target::View(target)),
            viewport: Some(pi::Viewport {
                extents: Some([[0.0, 0.0], [w, h]]),
                viewport_to_context_transform: Some(IDENTITY_MAT3),
                ..Default::default()
            }),
            // The WM has already hit-tested and resolved the target window, so
            // Scenic must not hit-test again: with the WM holding an infinite
            // hit region, a re-test could resolve back to the WM. EXCLUSIVE
            // dispatch delivers to the target and nothing else. Latching is
            // ours (render::injection::Router), which is why we do not need
            // MOUSE_HOVER_AND_LATCH_IN_TARGET. See g4 §7.3.
            dispatch_policy: Some(pi::DispatchPolicy::ExclusiveTarget),
            scroll_v_range: info.and_then(|i| i.scroll_v_range),
            scroll_h_range: info.and_then(|i| i.scroll_h_range),
            buttons: info.and_then(|i| i.buttons.clone()),
            relative_motion_range: info.and_then(|i| i.relative_motion_range),
            ..Default::default()
        };
        // **Never await the reply alone.** Scenic answers a config it
        // rejects -- a target not (yet) a descendant of the context, which a
        // window re-attaching mid-swipe can be for one frame (B12a + D5) --
        // by closing the *device* channel with an epitaph and returning
        // without ever calling the `Register` callback
        // (`pointerinjector_registry.cc`). A bare await parks the whole
        // message loop on it forever: the desktop stays painted and answers
        // nothing, which is how this was found. Race the reply against the
        // device closing, with a deadline behind both.
        {
            use fidl::endpoints::Proxy;
            use futures::FutureExt;
            let deadline = fuchsia_async::Timer::new(
                fuchsia_async::MonotonicDuration::from_millis(REGISTER_DEADLINE_MS),
            );
            let reply = registry.register(config, device_server).fuse();
            let closed = device_proxy.on_closed().fuse();
            futures::pin_mut!(reply, closed, deadline);
            futures::select! {
                r = reply => r.context("Registry.Register")?,
                _ = closed => {
                    anyhow::bail!("Scenic closed the device channel (target not in the scene yet)")
                }
                _ = deadline => anyhow::bail!("Registry.Register did not answer in {REGISTER_DEADLINE_MS} ms"),
            }
        }
        self.devices.insert(id.clone(), device_proxy);
        self.registrations += 1;
        info!("G4: registered pointer injector for {id} (device {} total)", self.devices.len());
        Ok(())
    }

    /// Drop the device for a window that has gone away.
    pub fn forget(&mut self, id: &TileId) {
        self.ledger.remove(id);
        self.devices.remove(id);
    }

    /// Reconcile against the live window set, dropping any device whose window
    /// vanished without a removal being observed.
    /// Returns the windows it dropped, for the same reason [`Self::apply`]
    /// does: a device can go away without the router noticing, and a router
    /// that still believes the stream is open will open the next one with a
    /// `Change`.
    pub fn retain_live(&mut self, live: &std::collections::HashSet<TileId>) -> Vec<TileId> {
        let mut dropped = Vec::new();
        for op in self.ledger.retain_live(live) {
            if let DeviceOp::Unregister(id) = op {
                self.devices.remove(&id);
                dropped.push(id);
            }
        }
        dropped
    }
}

/// Build one injectable event from a decoded WM sample. Position is passed
/// through in WM-view coordinates, which is the injector viewport's space
/// (identity `viewport_to_context_transform`).
fn build_event(sample: &MouseSample, phase: pi::EventPhase) -> pi::Event {
    pi::Event {
        timestamp: Some(sample.timestamp),
        data: Some(pi::Data::PointerSample(pi::PointerSample {
            pointer_id: Some(0),
            phase: Some(phase),
            position_in_viewport: Some([sample.x, sample.y]),
            relative_motion: sample.relative_motion,
            scroll_v: sample.scroll_v,
            scroll_h: sample.scroll_h,
            scroll_v_physical_pixel: sample.scroll_v_physical_pixel,
            scroll_h_physical_pixel: sample.scroll_h_physical_pixel,
            is_precision_scroll: sample.is_precision_scroll,
            // A REMOVE ends the stream; reporting buttons still held on the way
            // out would leave a client believing a button is down forever.
            pressed_buttons: Some(if phase == pi::EventPhase::Remove {
                Vec::new()
            } else {
                sample.pressed_buttons()
            }),
            ..Default::default()
        })),
        trace_flow_id: sample.trace_flow_id,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> MouseSample {
        MouseSample {
            timestamp: 42,
            device_id: 7,
            x: 100.0,
            y: 200.0,
            pressed_mask: (1 << 1) | (1 << 3),
            scroll_v: Some(-1),
            ..Default::default()
        }
    }

    #[test]
    fn event_carries_position_buttons_and_scroll() {
        let ev = build_event(&sample(), pi::EventPhase::Change);
        assert_eq!(ev.timestamp, Some(42));
        let pi::Data::PointerSample(s) = ev.data.expect("data") else {
            panic!("expected a pointer sample");
        };
        assert_eq!(s.phase, Some(pi::EventPhase::Change));
        assert_eq!(s.position_in_viewport, Some([100.0, 200.0]));
        assert_eq!(s.pressed_buttons, Some(vec![1, 3]));
        assert_eq!(s.scroll_v, Some(-1));
    }

    /// A stream that ends while a button is held must not leave the client
    /// believing the button is still down.
    #[test]
    fn remove_clears_pressed_buttons() {
        let ev = build_event(&sample(), pi::EventPhase::Remove);
        let pi::Data::PointerSample(s) = ev.data.expect("data") else {
            panic!("expected a pointer sample");
        };
        assert_eq!(s.pressed_buttons, Some(vec![]));
    }

    #[test]
    fn button_mask_decodes_in_ascending_order() {
        let mut s = sample();
        s.pressed_mask = (1 << 5) | (1 << 1) | (1 << 2);
        assert_eq!(s.pressed_buttons(), vec![1, 2, 5]);
        s.pressed_mask = 0;
        assert!(s.pressed_buttons().is_empty());
    }
}
