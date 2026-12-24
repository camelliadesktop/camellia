// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! T4/T5 end-to-end cases for windows, input, focus, scaling, and lifecycle.

use anyhow::{Error, anyhow, bail};
use fidl::endpoints::create_proxy;
use fidl_camellia_test_puppet as fpuppet;
use fidl_fuchsia_element as felement;
use fidl_fuchsia_input as input;
use fuchsia_async as fasync;
use futures::StreamExt;

use crate::helpers::{
    csd_content_origin, int_at, puppet_tree, side_by_side, str_at, wait_focused, wait_title,
    windows, with_timeout,
};
use crate::realm::{Desktop, TIMEOUT};

/// The WM starts, presents its root view and publishes its tree.
#[fuchsia::test]
async fn wm_presents_into_the_test_ui_stack() -> Result<(), Error> {
    let d = Desktop::new(&[]).await?;
    d.wait_wm("the WM to present a frame", |t| {
        int_at(t, &["present_pipeline", "presents_total"]).unwrap_or(0) > 0
    })
    .await?;
    Ok(())
}

/// A key press and release is two key events handled (T2).
#[fuchsia::test]
async fn an_injected_key_reaches_the_wm() -> Result<(), Error> {
    let mut d = Desktop::new(&[]).await?;
    d.tap(input::Key::A).await?;
    d.wait_wm("two key events to be handled", |t| {
        int_at(t, &["input", "keys_processed_total"]).unwrap_or(0) >= 2
    })
    .await?;
    Ok(())
}

/// Relative motion lands exactly where homing predicts (T1).
#[fuchsia::test]
async fn injected_motion_reaches_the_wm() -> Result<(), Error> {
    let mut d = Desktop::new(&[]).await?;
    d.move_to(40, 30).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// T4's cases
// ---------------------------------------------------------------------------

/// A key goes to the focused window and to no other.
#[fuchsia::test]
async fn a_key_reaches_only_the_focused_app() -> Result<(), Error> {
    let mut d = Desktop::new(&["a", "b"]).await?;
    d.present("a").await?;
    let b = d.present("b").await?;
    // The last window presented takes focus.
    wait_focused(&d, b, "b").await?;

    d.tap(input::Key::X).await?;
    d.wait_puppet("b", "text \"x\"", |t| str_at(t, &["puppet", "text"]).as_deref() == Some("x"))
        .await?;
    // Read after b's report: the interposer forwards in order, so a key sent
    // to `a` would have been dispatched before the one b just reported.
    let a_tree = puppet_tree(&d, "a").await?;
    assert_eq!(
        int_at(&a_tree, &["puppet", "keys_pressed_total"]),
        Some(0),
        "a got a key: {a_tree:#?}"
    );
    Ok(())
}

/// A click on a window's exposed body focuses it, and the press reaches
/// that client and no other (G4's routing).
#[fuchsia::test]
async fn click_raises_and_focuses() -> Result<(), Error> {
    let mut d = Desktop::new(&["a", "b"]).await?;
    let (a, b) = side_by_side(&mut d).await?;

    let (wa, wb) = (d.window(a).await?, d.window(b).await?);
    let (x, y) = wa
        .exposed_body_point(&[&wb])
        .ok_or_else(|| anyhow!("no exposed point in {wa:?} beside {wb:?}"))?;
    d.click(x, y).await?;

    wait_focused(&d, a, "a").await?;
    d.wait_puppet("a", "one press and one release", |t| {
        int_at(t, &["puppet", "presses_total"]) == Some(1)
            && int_at(t, &["puppet", "releases_total"]) == Some(1)
    })
    .await?;
    let b_tree = puppet_tree(&d, "b").await?;
    assert_eq!(
        int_at(&b_tree, &["puppet", "presses_total"]),
        Some(0),
        "b got the press: {b_tree:#?}"
    );
    Ok(())
}

/// A WM hotkey is consumed by the WM and never forwarded to the client.
#[fuchsia::test]
async fn a_hotkey_is_not_forwarded() -> Result<(), Error> {
    let mut d = Desktop::new(&["a"]).await?;
    let a = d.present("a").await?;
    wait_focused(&d, a, "a").await?;

    // Mod+Shift+F: maximize (the shipped `mod_key` is LEFTALT).
    d.hold(input::Key::LeftAlt).await?;
    d.hold(input::Key::LeftShift).await?;
    d.tap(input::Key::F).await?;
    d.release(input::Key::LeftShift).await?;
    d.release(input::Key::LeftAlt).await?;
    d.wait_wm("window a to be maximized", |t| {
        windows(t).iter().any(|w| w.id == a && w.state == "maximized")
    })
    .await?;

    // Then an ordinary key, which must arrive -- so the client was listening
    // the whole time and anything forwarded before it has been delivered.
    d.tap(input::Key::Z).await?;
    let tree = d
        .wait_puppet("a", "text \"z\"", |t| str_at(t, &["puppet", "text"]).as_deref() == Some("z"))
        .await?;
    let log = str_at(&tree, &["puppet", "key_log"]).unwrap_or_default();
    assert!(!log.split(' ').any(|e| e == "+f" || e == "+F"), "F was forwarded: {log}");
    Ok(())
}

/// B25: a modifier held while focus moves is released in the window left
/// behind and held in the window that gains focus.
#[fuchsia::test]
async fn a_held_shift_follows_focus() -> Result<(), Error> {
    let mut d = Desktop::new(&["a", "b"]).await?;
    let (a, b) = side_by_side(&mut d).await?;

    // Focus a by clicking it.
    let (wa, wb) = (d.window(a).await?, d.window(b).await?);
    let (ax, ay) =
        wa.exposed_body_point(&[&wb]).ok_or_else(|| anyhow!("a is covered: {wa:?} {wb:?}"))?;
    d.click(ax, ay).await?;
    wait_focused(&d, a, "a").await?;

    d.hold(input::Key::LeftShift).await?;
    d.wait_puppet("a", "Shift held", |t| {
        str_at(t, &["puppet", "modifiers"]).as_deref() == Some("shift")
    })
    .await?;

    // Move focus to b with Shift still down; a is now above b.
    let (wa, wb) = (d.window(a).await?, d.window(b).await?);
    let (bx, by) =
        wb.exposed_body_point(&[&wa]).ok_or_else(|| anyhow!("b is covered: {wb:?} {wa:?}"))?;
    d.click(bx, by).await?;
    wait_focused(&d, b, "b").await?;

    d.tap(input::Key::A).await?;
    d.release(input::Key::LeftShift).await?;
    d.wait_puppet("b", "text \"A\"", |t| str_at(t, &["puppet", "text"]).as_deref() == Some("A"))
        .await?;

    // The window left behind no longer believes Shift is down. For an iced
    // client that is its modifiers, not a key release: the runtime releases
    // held keys on focus loss as winit's *synthetic* events, which iced drops
    // (design doc 7.2), and reports the modifiers empty.
    d.wait_puppet("a", "Shift released", |t| {
        str_at(t, &["puppet", "modifiers"]).as_deref() == Some("")
    })
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// T5a: puppet commands, and what they unlock
// ---------------------------------------------------------------------------

/// C1b: a client's retitle reaches the WM -- exactly, as E0 reports it to a
/// shell (a dock, a window list) -- and C1: CJK and emoji survive the trip.
/// The puppet draws its own header (C6), so the WM rasters no title for it;
/// the pixels of a CJK title in WM chrome are T3's `cjk_title` golden.
#[fuchsia::test]
async fn a_retitle_reaches_the_wm() -> Result<(), Error> {
    let d = Desktop::new(&["a"]).await?;
    let a = d.present("a").await?;
    wait_focused(&d, a, "a").await?;
    for title in ["Puppet one", "日本語のタイトル 🌸", "Puppet two"] {
        d.command("a", fpuppet::Command::SetTitle(title.to_string()))?;
        wait_title(&d, a, title).await?;
    }
    Ok(())
}

/// C6c: a client's own state requests go through the WM, which applies them.
#[fuchsia::test]
async fn client_state_requests_are_honoured() -> Result<(), Error> {
    let d = Desktop::new(&["a"]).await?;
    let a = d.present("a").await?;
    wait_focused(&d, a, "a").await?;
    for (state, want) in [
        (fpuppet::State::Maximized, "maximized"),
        (fpuppet::State::Normal, "normal"),
        (fpuppet::State::Minimized, "minimized"),
    ] {
        d.command("a", fpuppet::Command::SetState(state))?;
        d.wait_wm(&format!("window a to be {want}"), |t| {
            windows(t).iter().any(|w| w.id == a && w.state == want)
        })
        .await?;
    }
    Ok(())
}

/// G1: at a fractional scale the pointer reaches a scaled client at the
/// right logical position -- 150 device pixels of motion are 100 logical.
#[fuchsia::test]
async fn pointer_hits_at_scale() -> Result<(), Error> {
    const SCALE: f64 = 1.5;
    let mut d = Desktop::with_scale(&["a"], SCALE as f32).await?;
    let a = d.present("a").await?;
    wait_focused(&d, a, "a").await?;

    let w = d.window(a).await?;
    let (cx, cy) = csd_content_origin(&w);
    // A window has the focus before its first picture is on screen; until
    // then Scenic has nothing to hit, and a pointer that then rests sends no
    // second event. So move until the client sees one.
    let deadline = fasync::MonotonicInstant::after(TIMEOUT.into());
    loop {
        d.move_to(cx + 30, cy + 30).await?;
        let tree = puppet_tree(&d, "a").await?;
        if int_at(&tree, &["puppet", "pointer_x"]).is_some_and(|x| x >= 0) {
            break;
        }
        if fasync::MonotonicInstant::now() >= deadline {
            bail!("the pointer never reached puppet a: {tree:#?}");
        }
        fasync::Timer::new(fasync::MonotonicDuration::from_millis(100)).await;
    }
    let mut seen = Vec::new();
    for (dx, dy) in [(60, 60), (210, 210)] {
        d.move_to(cx + dx, cy + dy).await?;
        let (lx, ly) = (((dx as f64) / SCALE).round() as i64, ((dy as f64) / SCALE).round() as i64);
        let tree = d
            .wait_puppet("a", &format!("the pointer near ({lx}, {ly})"), |t| {
                let (px, py) =
                    (int_at(t, &["puppet", "pointer_x"]), int_at(t, &["puppet", "pointer_y"]));
                // Loose on the absolute position: the content origin is the
                // test's arithmetic, not the WM's.
                px.is_some_and(|x| (x - lx).abs() <= 4) && py.is_some_and(|y| (y - ly).abs() <= 4)
            })
            .await?;
        seen.push((
            int_at(&tree, &["puppet", "pointer_x"]).unwrap(),
            int_at(&tree, &["puppet", "pointer_y"]).unwrap(),
        ));
    }
    // Exact on the relative motion: 150 device px is 100 logical at 1.5.
    let moved = (seen[1].0 - seen[0].0, seen[1].1 - seen[0].1);
    assert!(
        (moved.0 - 100).abs() <= 1 && (moved.1 - 100).abs() <= 1,
        "150 device px moved the client's pointer by {moved:?}, not (100, 100)"
    );
    Ok(())
}

/// A15: after several focus changes by click, keys still go to exactly the
/// focused window.
#[fuchsia::test]
async fn typing_follows_focus_changes() -> Result<(), Error> {
    let mut d = Desktop::new(&["a", "b"]).await?;
    let (a, b) = side_by_side(&mut d).await?;
    for (id, name) in [(a, "a"), (b, "b"), (a, "a"), (b, "b"), (a, "a")] {
        let (wa, wb) = (d.window(a).await?, d.window(b).await?);
        let (target, other) = if id == a { (&wa, &wb) } else { (&wb, &wa) };
        let (x, y) = target
            .exposed_body_point(&[other])
            .ok_or_else(|| anyhow!("{name} is covered: {target:?} {other:?}"))?;
        d.click(x, y).await?;
        wait_focused(&d, id, name).await?;
    }
    d.tap(input::Key::Q).await?;
    d.wait_puppet("a", "text \"q\"", |t| str_at(t, &["puppet", "text"]).as_deref() == Some("q"))
        .await?;
    let b_tree = puppet_tree(&d, "b").await?;
    assert_eq!(int_at(&b_tree, &["puppet", "keys_pressed_total"]), Some(0), "{b_tree:#?}");
    Ok(())
}

// ---------------------------------------------------------------------------
// S3.3: transient windows (modal dialogs)
// ---------------------------------------------------------------------------

/// An app that quits on its own -- its process ends without closing its
/// window first, as cosmic-files does from its own close button -- still
/// has its element `ViewController` closed by the WM: that is the only
/// signal on which `element_manager` destroys the element. Left open, the
/// element outlived its window and the app host kept "bringing forward" an
/// app that had none, so the app could not be launched again.
#[fuchsia::test]
async fn an_app_that_exits_releases_its_element() -> Result<(), Error> {
    let d = Desktop::new(&["a"]).await?;
    let (view_controller, server) = create_proxy::<felement::ViewControllerMarker>();
    let a = d.present_with("a", Some(server)).await?;
    wait_focused(&d, a, "a").await?;
    let mut events = view_controller.take_event_stream();
    // The WM acknowledges the presentation; anything after it is the close.
    match with_timeout("OnPresented", events.next()).await? {
        Some(Ok(felement::ViewControllerEvent::OnPresented {})) => {}
        other => return Err(anyhow!("expected OnPresented, got {other:?}")),
    }
    d.command("a", fpuppet::Command::Exit(fpuppet::Exit {}))?;
    d.wait_wm("the window gone", |t| windows(t).iter().all(|w| w.id != a)).await?;
    // Closed with `ZX_OK`, the epitaph `element_manager` takes as dismissal.
    match with_timeout("the ViewController closing", events.next()).await? {
        None
        | Some(Err(fidl::Error::ClientChannelClosed {
            epitaph: fidl::Epitaph::Explicit(Ok(())),
            ..
        })) => Ok(()),
        other => Err(anyhow!("expected the ViewController closed with ZX_OK, got {other:?}")),
    }
}

// ---------------------------------------------------------------------------
// S3.4: the system file chooser
// ---------------------------------------------------------------------------
