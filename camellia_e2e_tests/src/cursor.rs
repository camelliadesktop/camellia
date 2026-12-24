// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G4b end-to-end cases: the cursor an application asks for, hiding it while
//! typing, the spinner, and resizing from the wider edges
//! (documentation/g4b_app_cursor_shapes.md section 14).
//!
//! The cursor is read from the WM's `input/cursor` node; a puppet asks for
//! one the way an app does (`Command::SetCursor`: an iced `mouse_area`), so
//! the runtime's `SetCursor` path is the one under test.

use anyhow::Error;
use diagnostics_reader::DiagnosticsHierarchy;
use fidl_camellia_test_puppet as fpuppet;
use fidl_fuchsia_input as input;
use fuchsia_async as fasync;

use crate::helpers::{Window, int_at, str_at, wait_focused, windows};
use crate::realm::{Desktop, TIMEOUT};

fn cursor_is(t: &DiagnosticsHierarchy, shape: &str, source: &str) -> bool {
    str_at(t, &["input", "cursor", "shape"]).as_deref() == Some(shape)
        && str_at(t, &["input", "cursor", "source"]).as_deref() == Some(source)
}

fn visible(t: &DiagnosticsHierarchy) -> Option<i64> {
    int_at(t, &["input", "cursor", "visible"])
}

/// A point in the window's body, clear of its bands.
fn body(w: &Window) -> (i64, i64) {
    w.exposed_body_point(&[]).expect("an exposed body point")
}

/// A point on the desktop beside the window, clear of its outside bands.
fn beside(w: &Window) -> (i64, i64) {
    if w.x > 40 { (w.x - 30, w.y + w.h / 2) } else { (w.x + w.w + 30, w.y + w.h / 2) }
}

async fn one_puppet() -> Result<(Desktop, Window), Error> {
    let d = Desktop::new(&["a"]).await?;
    let a = d.present("a").await?;
    wait_focused(&d, a, "a").await?;
    let w = d.window(a).await?;
    Ok((d, w))
}

/// The I-beam an application asks for shows over its content, and only there.
#[fuchsia::test]
async fn an_app_sets_the_cursor_over_its_content() -> Result<(), Error> {
    let (mut d, w) = one_puppet().await?;
    d.command("a", fpuppet::Command::SetCursor("text".into()))?;
    let (x, y) = body(&w);
    // Hover until the puppet's answer has come back through the WM: iced asks
    // for the interaction on the motion it handles.
    let deadline = fasync::MonotonicInstant::after(TIMEOUT.into());
    for nudge in [0, 1].into_iter().cycle() {
        d.move_to(x + nudge, y).await?;
        if d.wm_tree_now().await.is_ok_and(|t| cursor_is(&t, "text", "app")) {
            break;
        }
        anyhow::ensure!(fasync::MonotonicInstant::now() < deadline, "no I-beam over the body");
    }
    // Off the window: the arrow, nobody's.
    let (bx, by) = beside(&w);
    d.move_to(bx, by).await?;
    d.wait_wm("the arrow on the desktop", |t| cursor_is(t, "default", "default")).await?;
    // Back: the I-beam again, kept although the pointer left (G4b section 4).
    d.move_to(x, y).await?;
    d.wait_wm("the I-beam again", |t| cursor_is(t, "text", "app")).await?;
    Ok(())
}

/// `hidden` hides the cursor over the application only.
#[fuchsia::test]
async fn an_app_hides_the_cursor_over_its_content_only() -> Result<(), Error> {
    let (mut d, w) = one_puppet().await?;
    d.command("a", fpuppet::Command::SetCursor("hidden".into()))?;
    let (x, y) = body(&w);
    let deadline = fasync::MonotonicInstant::after(TIMEOUT.into());
    for nudge in [0, 1].into_iter().cycle() {
        d.move_to(x + nudge, y).await?;
        if d.wm_tree_now().await.is_ok_and(|t| visible(&t) == Some(0)) {
            break;
        }
        anyhow::ensure!(fasync::MonotonicInstant::now() < deadline, "never hidden over the body");
    }
    let (bx, by) = beside(&w);
    d.move_to(bx, by).await?;
    d.wait_wm("a cursor on the desktop", |t| visible(t) == Some(1)).await?;
    Ok(())
}

/// G4c: a window that stops handling input gets the spinner over its content
/// after a click, and loses it when it recovers. Nothing is asked of a window
/// that gets no input.
#[fuchsia::test]
async fn a_hung_app_gets_the_spinner_until_it_recovers() -> Result<(), Error> {
    let (mut d, w) = one_puppet().await?;
    let pings = |t: &DiagnosticsHierarchy| int_at(t, &["input", "pings_total"]).unwrap_or(0);
    let (x, y) = body(&w);
    d.click(x, y).await?;
    d.wait_wm("a click to ask the app", |t| pings(t) >= 1).await?;
    d.move_to(x + 1, y).await?;
    // Past the time to answer: it answered, and moving asks nothing.
    let before = pings(&d.wm_tree_now().await?);
    fasync::Timer::new(std::time::Duration::from_millis(3500)).await;
    let t = d.wm_tree_now().await?;
    anyhow::ensure!(!cursor_is(&t, "wait", "app"), "a spinner over a healthy app");
    anyhow::ensure!(pings(&t) == before, "an idle window was asked");

    d.command("a", fpuppet::Command::Hang(8000))?;
    // The command is on its way through the runtime.
    fasync::Timer::new(std::time::Duration::from_millis(500)).await;
    d.click(x, y).await?;
    d.wait_wm("the spinner over the hung app", |t| cursor_is(t, "wait", "app")).await?;
    let (bx, by) = beside(&w);
    d.move_to(bx, by).await?;
    d.wait_wm("the arrow on the desktop", |t| cursor_is(t, "default", "default")).await?;
    d.move_to(x, y).await?;
    d.wait_wm("the spinner again", |t| cursor_is(t, "wait", "app")).await?;
    d.wait_wm("no spinner once it recovers", |t| !cursor_is(t, "wait", "app")).await?;
    Ok(())
}

/// The spinner animates while shown (presents keep coming) and stops when
/// the shape changes (presents stop: an idle desktop presents nothing).
#[fuchsia::test]
async fn the_spinner_animates_only_while_shown() -> Result<(), Error> {
    let (mut d, w) = one_puppet().await?;
    d.command("a", fpuppet::Command::SetCursor("wait".into()))?;
    let (x, y) = body(&w);
    let deadline = fasync::MonotonicInstant::after(TIMEOUT.into());
    for nudge in [0, 1].into_iter().cycle() {
        d.move_to(x + nudge, y).await?;
        if d.wm_tree_now().await.is_ok_and(|t| cursor_is(&t, "wait", "app")) {
            break;
        }
        anyhow::ensure!(fasync::MonotonicInstant::now() < deadline, "no spinner over the body");
    }
    let presents = |t: &DiagnosticsHierarchy| int_at(t, &["present_pipeline", "presents_total"]);
    let before = presents(&d.wm_tree_now().await?).unwrap_or(0);
    d.wait_wm("the spinner to keep presenting", |t| presents(t).unwrap_or(0) >= before + 5).await?;

    d.command("a", fpuppet::Command::SetCursor("default".into()))?;
    d.move_to(x + 1, y).await?;
    d.wait_wm("the arrow", |t| cursor_is(t, "default", "app")).await?;
    // Settled: the count holds still across 300 ms (the spinner would present
    // every frame). One-off frames right after the change (the puppet
    // redrawing, the cursor settling) are allowed to finish first; it must
    // settle before the timeout.
    let deadline = fasync::MonotonicInstant::after(TIMEOUT.into());
    loop {
        let a = presents(&d.wm_tree_now().await?).unwrap_or(0);
        fasync::Timer::new(std::time::Duration::from_millis(300)).await;
        let b = presents(&d.wm_tree_now().await?).unwrap_or(0);
        if a == b {
            break;
        }
        anyhow::ensure!(
            fasync::MonotonicInstant::now() < deadline,
            "still presenting after the spinner stopped: {a} -> {b}"
        );
    }
    Ok(())
}

/// Review finding 1: a spinner's window going away takes the spinner with it
/// -- the cursor is decided afresh and presents stop.
#[fuchsia::test]
async fn a_spinner_ends_with_its_window() -> Result<(), Error> {
    let (mut d, w) = one_puppet().await?;
    d.command("a", fpuppet::Command::SetCursor("wait".into()))?;
    let (x, y) = body(&w);
    let deadline = fasync::MonotonicInstant::after(TIMEOUT.into());
    for nudge in [0, 1].into_iter().cycle() {
        d.move_to(x + nudge, y).await?;
        if d.wm_tree_now().await.is_ok_and(|t| cursor_is(&t, "wait", "app")) {
            break;
        }
        anyhow::ensure!(fasync::MonotonicInstant::now() < deadline, "no spinner over the body");
    }
    // The app ends without the pointer moving.
    d.command("a", fpuppet::Command::Exit(fpuppet::Exit {}))?;
    d.wait_wm("the arrow once the window is gone", |t| {
        windows(t).is_empty()
            && str_at(t, &["input", "cursor", "shape"]).as_deref() == Some("default")
    })
    .await?;
    let presents = |t: &DiagnosticsHierarchy| int_at(t, &["present_pipeline", "presents_total"]);
    let deadline = fasync::MonotonicInstant::after(TIMEOUT.into());
    loop {
        let a = presents(&d.wm_tree_now().await?).unwrap_or(0);
        fasync::Timer::new(std::time::Duration::from_millis(300)).await;
        let b = presents(&d.wm_tree_now().await?).unwrap_or(0);
        if a == b {
            break;
        }
        anyhow::ensure!(
            fasync::MonotonicInstant::now() < deadline,
            "still presenting after the spinner's window went: {a} -> {b}"
        );
    }
    Ok(())
}

/// Typing into an application hides the cursor; moving the mouse shows it.
#[fuchsia::test]
async fn typing_hides_the_cursor_until_the_mouse_moves() -> Result<(), Error> {
    let (mut d, w) = one_puppet().await?;
    let (x, y) = body(&w);
    d.move_to(x, y).await?;
    d.wait_wm("a visible cursor", |t| visible(t) == Some(1)).await?;
    d.tap(input::Key::A).await?;
    d.wait_wm("the cursor hidden by typing", |t| {
        visible(t) == Some(0) && int_at(t, &["input", "cursor", "hidden_by_typing"]) == Some(1)
    })
    .await?;
    d.mouse_report(1, 0).await?;
    d.wait_wm("the cursor back", |t| {
        visible(t) == Some(1) && int_at(t, &["input", "cursor", "hidden_by_typing"]) == Some(0)
    })
    .await?;
    Ok(())
}

/// The window resizes from outside its edges and from its top edge, and its
/// title bar still moves it (section 11).
#[fuchsia::test]
async fn a_window_resizes_from_its_wider_edges() -> Result<(), Error> {
    let (mut d, w) = one_puppet().await?;
    let id = w.id;

    // 3 px outside the right edge, dragged 60 px right: wider, same left.
    d.drag(w.x + w.w + 3, w.y + w.h / 2, 60, 0).await?;
    d.wait_wm("the window wider", |t| {
        windows(t).iter().any(|v| v.id == id && v.w >= w.w + 50 && v.x == w.x)
    })
    .await?;
    let w = d.window(id).await?;

    // 3 px above the top edge, dragged 40 px up: taller, the bottom stays.
    let bottom = w.y + w.h;
    d.drag(w.x + w.w / 2, w.y - 3, 0, -40).await?;
    d.wait_wm("the window taller from its top", |t| {
        windows(t).iter().any(|v| v.id == id && v.h >= w.h + 30 && v.y + v.h == bottom)
    })
    .await?;
    let w = d.window(id).await?;

    // Below the top band (4), inside C6's CSD move band (9): the window moves
    // and keeps its size.
    d.drag(w.x + w.w / 2, w.y + 7, 30, 30).await?;
    d.wait_wm("the window moved", |t| {
        windows(t).iter().any(|v| v.id == id && v.x == w.x + 30 && v.w == w.w && v.h == w.h)
    })
    .await?;
    Ok(())
}
