// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_shell_stub` — E1's shell-surface fixture.
//!
//! A shell surface reduced to the smallest thing that can be one: it hosts
//! `fuchsia.ui.app.ViewProvider`, answers `CreateView2`, and fills its view
//! with a single solid colour at whatever size the window manager gives it.
//!
//! It exists to prove two claims, and it is the whole of E1's client side:
//!
//! 1. **A shell surface needs no new client contract.** This is the same
//!    `ViewProvider` + `CreateView2` + `ParentViewportWatcher.GetLayout`
//!    bootstrap `winit_fuchsia_runtime`, `iced_fuchsia` and `camellia_play`
//!    already run — so E2's panel is an ordinary libcosmic app plus one config
//!    line, not a new kind of component.
//! 2. **The surface is parent-authoritative about its size**, like every other
//!    Camellia client: the WM anchors it and hands it a size, and it repaints
//!    at whatever it is told.
//!
//! It draws with a Flatland **filled rect** (`desktop.rs`'s trick, in a
//! client): no sysmem buffer, no VMO, no raster, so a config change that
//! resizes it is one FIDL call and the fixture cannot be the thing that makes a
//! measurement noisy.
//!
//! The colour comes from the first program argument (`#rrggbb`), so one binary
//! can back several distinguishable surfaces from different manifests. It
//! defaults to the WM's own header background, so the bar reads as shell
//! furniture rather than as a test pattern.
//!
//! E6: the arguments after the colour are properties it asks for itself
//! (`WindowSelf.SetShellProperties`, by its own `ViewRef`) once its view is
//! up -- `layer=overlay`, `pointer=none`, `keyboard=on_demand`,
//! `visible=true`, ... -- and `keys` registers a keyboard listener. What it
//! got is in its Inspect (`root/stub`: `properties`, the answer;
//! `keys_received_total`), so a scenario can see each side.

use anyhow::{Context, Error};
use fidl_camellia_window as fwin;
use fidl_fuchsia_math::SizeU;
use fidl_fuchsia_ui_app::{ViewProviderRequest, ViewProviderRequestStream};
use fidl_fuchsia_ui_composition as ui_comp;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_component::server::ServiceFs;
use fuchsia_inspect::{NumericProperty, Property};
use fuchsia_scenic::ViewRefPair;
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt, TryStreamExt};
use log::{info, warn};

const ROOT_TRANSFORM_ID: ui_comp::TransformId = ui_comp::TransformId { value: 1 };
const RECT_CONTENT_ID: ui_comp::ContentId = ui_comp::ContentId { value: 2 };
const RECT_TRANSFORM_ID: ui_comp::TransformId = ui_comp::TransformId { value: 3 };

/// The window-manager header background (`[theme] focused_color`), so the stub
/// reads as part of the shell rather than as a test pattern — and so E2's panel
/// can keep the same colour when it replaces it.
const DEFAULT_COLOUR: &str = "#1b1b1b";

/// sRGB byte to linear float.
///
/// `SetSolidFill` takes **linear** channels — it carries no format, unlike an
/// image buffer, which is declared sRGB and decoded by Vulkan on sample. This
/// is C0 decision 8, and it is worth the four lines here rather than a
/// dependency: passing sRGB straight through renders `#808080` at 188.
fn srgb_to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn parse_colour(hex: &str) -> Option<ui_comp::ColorRgba> {
    let hex = hex.trim().trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(ui_comp::ColorRgba {
        red: srgb_to_linear(r),
        green: srgb_to_linear(g),
        blue: srgb_to_linear(b),
        alpha: 1.0,
    })
}

/// E6: what the arguments after the colour ask for. `Err` names the
/// argument that is not one (a fixture's manifest is wrong: say so loudly).
fn parse_properties(args: &[String]) -> Result<(fwin::ShellProperties, bool), String> {
    let mut p = fwin::ShellProperties::default();
    let mut keys = false;
    for arg in args {
        if arg == "keys" {
            keys = true;
            continue;
        }
        let (key, value) = arg.split_once('=').ok_or_else(|| arg.clone())?;
        match (key, value) {
            ("layer", "background") => p.layer = Some(fwin::ShellLayer::Background),
            ("layer", "bottom") => p.layer = Some(fwin::ShellLayer::Bottom),
            ("layer", "top") => p.layer = Some(fwin::ShellLayer::Top),
            ("layer", "overlay") => p.layer = Some(fwin::ShellLayer::Overlay),
            ("pointer", "normal") => p.pointer = Some(fwin::ShellPointer::Normal),
            ("pointer", "none") => p.pointer = Some(fwin::ShellPointer::None),
            ("keyboard", "none") => p.keyboard = Some(fwin::ShellKeyboard::None),
            ("keyboard", "on_demand") => p.keyboard = Some(fwin::ShellKeyboard::OnDemand),
            ("keyboard", "exclusive") => p.keyboard = Some(fwin::ShellKeyboard::Exclusive),
            ("visible", v) => p.visible = Some(v.parse().map_err(|_| arg.clone())?),
            ("margin", v) => p.margin = Some(v.parse().map_err(|_| arg.clone())?),
            ("zone", v) => p.exclusive_zone = Some(v.parse().map_err(|_| arg.clone())?),
            _ => return Err(arg.clone()),
        }
    }
    Ok((p, keys))
}

/// E6: ask for `properties` and record the answer (`ok`, or the error).
async fn set_properties(
    view_ref: fidl_fuchsia_ui_views::ViewRef,
    properties: fwin::ShellProperties,
    answer: std::sync::Arc<fuchsia_inspect::StringProperty>,
) {
    let result = match connect_to_protocol::<fwin::WindowSelfMarker>() {
        Ok(proxy) => proxy.set_shell_properties(view_ref, &properties).await,
        Err(e) => {
            warn!("shell stub: no WindowSelf ({e:?})");
            answer.set("no WindowSelf");
            return;
        }
    };
    let text = match result {
        Ok(Ok(())) => "ok".to_string(),
        Ok(Err(e)) => format!("{e:?}"),
        Err(e) => format!("transport: {e:?}"),
    };
    info!("shell stub: SetShellProperties {properties:?}: {text}");
    answer.set(&text);
}

/// E6: count the keys the window manager forwards to this view.
async fn listen_for_keys(
    view_ref: fidl_fuchsia_ui_views::ViewRef,
    received: fuchsia_inspect::UintProperty,
) {
    use fidl_fuchsia_ui_input3 as input3;
    let keyboard = match connect_to_protocol::<input3::KeyboardMarker>() {
        Ok(k) => k,
        Err(e) => return warn!("shell stub: no input3.Keyboard ({e:?})"),
    };
    let (client, mut stream) =
        fidl::endpoints::create_request_stream::<input3::KeyboardListenerMarker>();
    if let Err(e) = keyboard.add_listener(view_ref, client).await {
        return warn!("shell stub: AddListener failed ({e:?})");
    }
    while let Ok(Some(input3::KeyboardListenerRequest::OnKeyEvent { event, responder })) =
        stream.try_next().await
    {
        if matches!(
            event.type_,
            Some(input3::KeyEventType::Pressed | input3::KeyEventType::Released)
        ) {
            received.add(1);
        }
        let _ = responder.send(input3::KeyEventStatus::Handled);
    }
}

#[fuchsia::main(logging = true)]
async fn main() -> Result<(), Error> {
    // DEBT14: every task below is owned here, ended when `main` returns.
    let scope = fuchsia_async::Scope::new_with_name("camellia_shell_stub");
    let inspector = fuchsia_inspect::component::inspector();
    let _inspect = inspect_runtime::publish(inspector, inspect_runtime::PublishOptions::default());
    let node = inspector.root().create_child("stub");
    // Held here for the process's life: an Inspect property leaves the tree
    // when it is dropped, so the task that writes it must not own the only one.
    let answer = std::sync::Arc::new(node.create_string("properties", ""));
    let keys_received = node.create_uint("keys_received_total", 0);
    inspector.root().record(node);
    let extra: Vec<String> = std::env::args().skip(2).collect();
    let (properties, keys) = match parse_properties(&extra) {
        Ok(parsed) => parsed,
        Err(arg) => anyhow::bail!("shell stub: {arg:?} is not a property argument"),
    };
    let colour_arg = std::env::args().nth(1).unwrap_or_else(|| DEFAULT_COLOUR.to_string());
    let colour = parse_colour(&colour_arg).unwrap_or_else(|| {
        warn!("shell stub: could not parse colour {colour_arg:?}; using the default");
        parse_colour(DEFAULT_COLOUR).expect("the default parses")
    });
    info!("camellia_shell_stub starting (colour {colour_arg})");

    // Serve ViewProvider and wait for the window manager's CreateView2. The
    // service is up before anything else so the WM's call is never refused for
    // being early — it queues on the channel.
    let vp_scope = scope.to_handle();
    let (view_tx, mut view_rx) = mpsc::channel::<fidl_fuchsia_ui_app::CreateView2Args>(1);
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(move |stream: ViewProviderRequestStream| {
        let mut tx = view_tx.clone();
        vp_scope.spawn_local(async move {
            let mut stream = stream;
            while let Ok(Some(request)) = stream.try_next().await {
                if let ViewProviderRequest::CreateView2 { args, .. } = request {
                    if tx.send(args).await.is_err() {
                        warn!("shell stub: second CreateView2 ignored — single view only");
                    }
                }
            }
        });
    });
    fs.take_and_serve_directory_handle()?;
    scope.spawn_local(async move {
        fs.collect::<()>().await;
    });

    let args = view_rx.next().await.context("ViewProvider closed before CreateView2")?;
    let view_creation_token =
        args.view_creation_token.context("CreateView2 without a view_creation_token")?;

    let flatland = connect_to_protocol::<ui_comp::FlatlandMarker>()?;
    flatland.set_debug_name("camellia_shell_stub")?;
    flatland.create_transform(&ROOT_TRANSFORM_ID)?;
    flatland.set_root_transform(&ROOT_TRANSFORM_ID)?;
    flatland.create_filled_rect(&RECT_CONTENT_ID)?;
    flatland.create_transform(&RECT_TRANSFORM_ID)?;
    flatland.set_content(&RECT_TRANSFORM_ID, &RECT_CONTENT_ID)?;
    flatland.add_child(&ROOT_TRANSFORM_ID, &RECT_TRANSFORM_ID)?;

    let (parent_viewport_watcher, parent_viewport_server) =
        fidl::endpoints::create_proxy::<ui_comp::ParentViewportWatcherMarker>();
    let viewref_pair = ViewRefPair::new().map_err(|e| anyhow::anyhow!("ViewRefPair::new: {e}"))?;
    // E6: our own `ViewRef`, the proof for our requests (SEC2) and for our
    // keyboard listener.
    let view_ref = fuchsia_scenic::duplicate_view_ref(&viewref_pair.view_ref)?;
    let view_identity = fidl_fuchsia_ui_views::ViewIdentityOnCreation::from(viewref_pair);
    flatland.create_view2(
        view_creation_token,
        view_identity,
        ui_comp::ViewBoundProtocols::default(),
        parent_viewport_server,
    )?;

    // `GetLayout` is a hanging get: the first call returns the initial size and
    // every later one parks until the WM re-anchors or resizes us. Presents
    // happen only when it fires, so an idle stub presents nothing at all —
    // which is what keeps it out of the way of B4's zero-work-when-idle
    // property and of any measurement taken with it on screen.
    if keys {
        scope.spawn_local(listen_for_keys(
            fuchsia_scenic::duplicate_view_ref(&view_ref)?,
            keys_received,
        ));
    }
    // Asked once, after the first present; `None` when there is nothing to ask.
    let mut pending =
        (properties != fwin::ShellProperties::default()).then_some((properties, answer.clone()));
    let mut events = flatland.take_event_stream();
    // Scenic grants the first credit implicitly (README §9).
    let mut credits: u32 = 1;
    let mut size = SizeU { width: 0, height: 0 };
    loop {
        let layout = match parent_viewport_watcher.get_layout().await {
            Ok(l) => l,
            Err(e) => {
                info!("shell stub: parent viewport closed ({e:?}); exiting");
                return Ok(());
            }
        };
        let Some(logical) = layout.logical_size else { continue };
        if logical == size {
            continue;
        }
        size = logical;
        info!("shell stub: laying out at {}x{}", size.width, size.height);
        flatland.set_solid_fill(&RECT_CONTENT_ID, &colour, &size)?;

        // Presenting without a credit makes Scenic close the session, so wait
        // for one. Between presents the credits queue up on the event stream
        // and are drained here, which is why this needs no separate pump.
        while credits == 0 {
            match events.next().await {
                Some(Ok(ui_comp::FlatlandEvent::OnNextFrameBegin { values })) => {
                    credits += values.additional_present_credits.unwrap_or(0);
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => {
                    warn!("shell stub: Flatland event error {e:?}; exiting");
                    return Ok(());
                }
                None => {
                    info!("shell stub: Flatland session closed; exiting");
                    return Ok(());
                }
            }
        }
        flatland.present(ui_comp::PresentArgs {
            requested_presentation_time: Some(0),
            ..Default::default()
        })?;
        credits -= 1;
        // E6: once there is a view to place, ask for our properties.
        if let Some((properties, answer)) = pending.take() {
            let dup = fuchsia_scenic::duplicate_view_ref(&view_ref)?;
            scope.spawn_local(set_properties(dup, properties, answer));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default is the WM's header background, so the stub matches the
    /// chrome rather than announcing itself.
    #[test]
    fn the_default_colour_is_the_header_background() {
        assert_eq!(DEFAULT_COLOUR, "#1b1b1b");
        assert!(parse_colour(DEFAULT_COLOUR).is_some());
    }

    #[test]
    fn colour_parses_with_and_without_a_hash() {
        let a = parse_colour("#ff0000").expect("parses");
        let b = parse_colour("ff0000").expect("parses");
        assert_eq!(a.red, b.red);
        assert_eq!(a.red, 1.0);
        assert_eq!(a.green, 0.0);
        assert_eq!(a.alpha, 1.0);
    }

    #[test]
    fn property_arguments_parse() {
        let args: Vec<String> = ["layer=overlay", "pointer=none", "visible=true", "keys"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (p, keys) = parse_properties(&args).unwrap();
        assert_eq!(p.layer, Some(fwin::ShellLayer::Overlay));
        assert_eq!(p.pointer, Some(fwin::ShellPointer::None));
        assert_eq!(p.visible, Some(true));
        assert!(keys);
        assert_eq!(parse_properties(&[]).unwrap(), (fwin::ShellProperties::default(), false));
        assert_eq!(
            parse_properties(&["layer=sideways".to_string()]),
            Err("layer=sideways".to_string())
        );
        assert_eq!(
            parse_properties(&["visible=maybe".to_string()]),
            Err("visible=maybe".to_string())
        );
    }

    #[test]
    fn junk_colours_are_rejected() {
        assert!(parse_colour("").is_none());
        assert!(parse_colour("#fff").is_none());
        assert!(parse_colour("#gggggg").is_none());
    }

    /// C0 decision 8: `SetSolidFill` is linear, so mid grey must land well
    /// below 0.5 rather than passing sRGB straight through.
    #[test]
    fn mid_grey_is_converted_to_linear() {
        let c = parse_colour("#808080").expect("parses");
        assert!((c.red - 0.2158).abs() < 0.001, "got {}", c.red);
    }
}
