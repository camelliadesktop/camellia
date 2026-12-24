// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! T1: runs a compiled `wm-ctl input` script against
//! `fuchsia.ui.test.input.Registry` (served by `core/ui/input-helper`, which
//! T0 puts in the product). See `documentation/t0_t1_scripted_input.md`.

use crate::script::{Action, Button, MediaButton};
use anyhow::{Context as _, Error, anyhow};
use fidl::endpoints::{DiscoverableProtocolMarker as _, create_proxy};
use fidl_fuchsia_ui_test_input as finput;
use fuchsia_async as fasync;
use fuchsia_component::client::connect_to_protocol_at_path;
use std::time::Duration;

/// How long the devices stay open after the last report. `input-helper`
/// replies to `Simulate*` once a report is *queued* for the pipeline
/// (`input_helper/src/input_device.rs:82`), not once it has been read, and
/// closing the device can drop what is still queued: on FEMU the last report
/// of a run was lost often enough to fail the T1 acceptance. There is no
/// read receipt to wait on; T2's WM counter is the real fix (design doc
/// §0.9), this is the floor.
const TEARDOWN_GRACE: Duration = Duration::from_millis(250);

/// Where `Registry` may be found, in order. `/svc` is for a namespace that
/// routes it; `/exposed` is `ffx component explore core/ui`'s default
/// (nested) layout, which is how it is reached today.
fn registry_paths() -> [String; 2] {
    let name = finput::RegistryMarker::PROTOCOL_NAME;
    [format!("/svc/{name}"), format!("/exposed/{name}")]
}

fn connect_registry() -> Result<finput::RegistryProxy, Error> {
    for path in registry_paths() {
        if std::fs::metadata(&path).is_ok() {
            return connect_to_protocol_at_path::<finput::RegistryMarker>(&path)
                .with_context(|| format!("connecting to {path}"));
        }
    }
    Err(anyhow!(
        "fuchsia.ui.test.input.Registry not found in /svc or /exposed.\n\
         Run wm-ctl input from core/ui with the default layout:\n  \
         ffx component explore core/ui --tools fuchsia-pkg://fuchsia.com/camellia_wm_ctl \\\n    \
         -c \"wm-ctl input 'chord Mod+Up'\"\n\
         and check the image has synthetic input (T0: platform.ui.with_synthetic_device_support\n\
         in //local:camellia_standalone; `ffx component show core/ui/input-helper`)."
    ))
}

fn to_fidl_button(b: Button) -> finput::MouseButton {
    match b {
        Button::Left => finput::MouseButton::First,
        Button::Right => finput::MouseButton::Second,
        Button::Middle => finput::MouseButton::Third,
    }
}

/// The devices of one run, registered on first use.
struct Devices {
    registry: finput::RegistryProxy,
    keyboard: Option<finput::KeyboardProxy>,
    mouse: Option<finput::MouseProxy>,
    media: Option<finput::MediaButtonsDeviceProxy>,
}

impl Devices {
    async fn keyboard(&mut self) -> Result<&finput::KeyboardProxy, Error> {
        if self.keyboard.is_none() {
            let (proxy, server) = create_proxy::<finput::KeyboardMarker>();
            self.registry
                .register_keyboard(finput::RegistryRegisterKeyboardRequest {
                    device: Some(server),
                    ..Default::default()
                })
                .await
                .context("Registry.RegisterKeyboard")?;
            self.keyboard = Some(proxy);
        }
        Ok(self.keyboard.as_ref().unwrap())
    }

    async fn mouse(&mut self) -> Result<&finput::MouseProxy, Error> {
        if self.mouse.is_none() {
            let (proxy, server) = create_proxy::<finput::MouseMarker>();
            self.registry
                .register_mouse(finput::RegistryRegisterMouseRequest {
                    device: Some(server),
                    ..Default::default()
                })
                .await
                .context("Registry.RegisterMouse")?;
            self.mouse = Some(proxy);
        }
        Ok(self.mouse.as_ref().unwrap())
    }

    /// F5: a synthetic media-buttons device (volume keys).
    async fn media(&mut self) -> Result<&finput::MediaButtonsDeviceProxy, Error> {
        if self.media.is_none() {
            let (proxy, server) = create_proxy::<finput::MediaButtonsDeviceMarker>();
            self.registry
                .register_media_buttons_device(finput::RegistryRegisterMediaButtonsDeviceRequest {
                    device: Some(server),
                    ..Default::default()
                })
                .await
                .context("Registry.RegisterMediaButtonsDevice")?;
            self.media = Some(proxy);
        }
        Ok(self.media.as_ref().unwrap())
    }

    async fn send(&mut self, action: &Action) -> Result<(), Error> {
        match action {
            Action::Keys(keys) => self
                .keyboard()
                .await?
                .simulate_key_event(&finput::KeyboardSimulateKeyEventRequest {
                    pressed_keys: Some(keys.clone()),
                    ..Default::default()
                })
                .await
                .context("Keyboard.SimulateKeyEvent")?,
            Action::Text(text) => self
                .keyboard()
                .await?
                .simulate_us_ascii_text_entry(&finput::KeyboardSimulateUsAsciiTextEntryRequest {
                    text: Some(text.clone()),
                    ..Default::default()
                })
                .await
                .context("Keyboard.SimulateUsAsciiTextEntry")?,
            Action::Mouse { buttons, dx, dy, scroll_v, scroll_h } => self
                .mouse()
                .await?
                .simulate_mouse_event(&finput::MouseSimulateMouseEventRequest {
                    pressed_buttons: Some(buttons.iter().copied().map(to_fidl_button).collect()),
                    movement_x: Some(*dx),
                    movement_y: Some(*dy),
                    scroll_v_detent: Some(*scroll_v),
                    scroll_h_detent: Some(*scroll_h),
                    ..Default::default()
                })
                .await
                .context("Mouse.SimulateMouseEvent")?,
            Action::Wait(ms) => fasync::Timer::new(Duration::from_millis(*ms)).await,
            Action::Media(button) => self
                .media()
                .await?
                .simulate_button_press(&finput::MediaButtonsDeviceSimulateButtonPressRequest {
                    button: Some(match button {
                        MediaButton::VolumeUp => {
                            fidl_fuchsia_input::ConsumerControlButton::VolumeUp
                        }
                        MediaButton::VolumeDown => {
                            fidl_fuchsia_input::ConsumerControlButton::VolumeDown
                        }
                    }),
                    ..Default::default()
                })
                .await
                .context("MediaButtonsDevice.SimulateButtonPress")?,
        }
        Ok(())
    }

    /// Best effort, after an error: an empty report to each device this run
    /// registered, so nothing stays held (design doc §0.7).
    async fn release_all(&mut self) {
        if let Some(k) = &self.keyboard {
            let _ = k
                .simulate_key_event(&finput::KeyboardSimulateKeyEventRequest {
                    pressed_keys: Some(Vec::new()),
                    ..Default::default()
                })
                .await;
        }
        if let Some(m) = &self.mouse {
            let _ = m
                .simulate_mouse_event(&finput::MouseSimulateMouseEventRequest {
                    pressed_buttons: Some(Vec::new()),
                    ..Default::default()
                })
                .await;
        }
        fasync::Timer::new(TEARDOWN_GRACE).await;
    }
}

/// Run `actions` in order. `verbose` prints one line per action.
pub async fn run(actions: &[Action], verbose: bool) -> Result<(), Error> {
    let mut devices =
        Devices { registry: connect_registry()?, keyboard: None, mouse: None, media: None };
    for (i, action) in actions.iter().enumerate() {
        if verbose {
            println!("{i}\t{action:?}");
        }
        if let Err(e) = devices.send(action).await {
            devices.release_all().await;
            return Err(e.context(format!("action {i}: {action:?}")));
        }
    }
    if devices.keyboard.is_some() || devices.mouse.is_some() || devices.media.is_some() {
        fasync::Timer::new(TEARDOWN_GRACE).await;
    }
    Ok(())
}
