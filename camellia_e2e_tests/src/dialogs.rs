// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S3.3 end-to-end cases for modal transient dialogs.

use anyhow::{Context as _, Error, anyhow};
use fidl_camellia_test_puppet as fpuppet;
use fidl_fuchsia_input as input;

use crate::helpers::{Window, int_at, puppet_tree, wait_focused, windows, with_timeout};
use crate::realm::Desktop;

/// Puppet `a`'s main window and a 300x200 dialog of it, both placed, the
/// dialog focused. Returns (main window id, dialog window id).
async fn with_dialog(d: &Desktop) -> Result<(u64, u64), Error> {
    let a = d.present("a").await?;
    wait_focused(d, a, "a").await?;
    d.command(
        "a",
        fpuppet::Command::OpenTransient(fpuppet::OpenTransient { width: 300, height: 200 }),
    )?;
    let tree = d
        .wait_wm("a dialog of window a, placed and focused", |t| {
            windows(t).iter().any(|w| w.transient_for == a && w.visible && w.focused)
        })
        .await?;
    let dialog = windows(&tree)
        .into_iter()
        .find(|w| w.transient_for == a)
        .map(|w| w.id)
        .ok_or_else(|| anyhow!("no dialog"))?;
    d.wait_puppet("a", "the dialog focused, the main window not", |t| {
        int_at(t, &["puppet", "transient_focused"]) == Some(1)
            && int_at(t, &["puppet", "focused"]) == Some(0)
    })
    .await?;
    Ok((a, dialog))
}

/// S3.5 (G1): a dialog's size is asked in the app's logical units, as a
/// window's preferred geometry is: at scale 2 a 300x200 dialog is 600x400
/// device pixels, still centred on its window.
#[fuchsia::test]
async fn a_dialog_is_sized_in_the_apps_units() -> Result<(), Error> {
    let d = Desktop::with_scale(&["a"], 2.0).await?;
    let (a, dialog) = with_dialog(&d).await?;
    let (wa, wd) = (d.window(a).await?, d.window(dialog).await?);
    assert!((wd.w - 600).abs() <= 8 && (wd.h - 400).abs() <= 8, "not 600x400: {wd:?}");
    let centre = |w: &Window| (w.x + w.w / 2, w.y + w.h / 2);
    let ((ax, ay), (dx, dy)) = (centre(&wa), centre(&wd));
    assert!((ax - dx).abs() <= 2 && (ay - dy).abs() <= 2, "not centred: {wa:?} {wd:?}");
    Ok(())
}

/// S3.3: a dialog opens centred on its window and focused, belongs to the
/// window's app (`WatchWindows`), and is modal: a press on the window
/// focuses the dialog and never reaches the window, and keys go to the
/// dialog.
#[fuchsia::test]
async fn a_dialog_is_centred_focused_and_modal() -> Result<(), Error> {
    let mut d = Desktop::new(&["a"]).await?;
    let (a, dialog) = with_dialog(&d).await?;

    let (wa, wd) = (d.window(a).await?, d.window(dialog).await?);
    let centre = |w: &Window| (w.x + w.w / 2, w.y + w.h / 2);
    let ((ax, ay), (dx, dy)) = (centre(&wa), centre(&wd));
    assert!((ax - dx).abs() <= 2 && (ay - dy).abs() <= 2, "not centred: {wa:?} {wd:?}");

    // The dialog is the parent app's, and says whose.
    let infos = with_timeout("WatchWindows", d.window_manager()?.watch_windows()).await??;
    let info_of = |id| infos.iter().find(|w| w.id == Some(id)).cloned();
    let (ia, id) = (info_of(a).context("window a")?, info_of(dialog).context("the dialog")?);
    assert_eq!(id.transient_for, Some(a), "{id:?}");
    assert_eq!(id.app_id, ia.app_id, "{id:?} {ia:?}");
    assert_eq!(ia.transient_for, None, "{ia:?}");

    // A press on the main window's exposed body: the dialog keeps focus and
    // the main window gets nothing.
    let (x, y) = wa
        .exposed_body_point(&[&wd])
        .ok_or_else(|| anyhow!("no exposed point in {wa:?} beside {wd:?}"))?;
    d.click(x, y).await?;
    d.wait_wm("the press counted as blocked", |t| {
        int_at(t, &["input", "modal_presses_total"]) == Some(1)
    })
    .await?;
    let tree = d.wm_tree_now().await?;
    assert!(windows(&tree).iter().any(|w| w.id == dialog && w.focused), "{tree:#?}");
    let pt = puppet_tree(&d, "a").await?;
    assert_eq!(int_at(&pt, &["puppet", "presses_total"]), Some(0), "the press leaked: {pt:#?}");
    assert_eq!(int_at(&pt, &["puppet", "releases_total"]), Some(0), "the release leaked: {pt:#?}");

    // A key goes to the dialog, not the window.
    d.tap(input::Key::X).await?;
    d.wait_puppet("a", "the dialog got the key", |t| {
        int_at(t, &["puppet", "transient_keys_pressed_total"]) == Some(1)
    })
    .await?;
    let pt = puppet_tree(&d, "a").await?;
    assert_eq!(
        int_at(&pt, &["puppet", "keys_pressed_total"]),
        Some(0),
        "the window got it: {pt:#?}"
    );
    Ok(())
}

/// S3.3: closing the dialog hands focus back to its window and unblocks it.
#[fuchsia::test]
async fn closing_a_dialog_unblocks_its_window() -> Result<(), Error> {
    let mut d = Desktop::new(&["a"]).await?;
    let (a, dialog) = with_dialog(&d).await?;
    d.command("a", fpuppet::Command::CloseTransient(fpuppet::CloseTransient {}))?;
    d.wait_wm("the dialog gone", |t| windows(t).iter().all(|w| w.id != dialog)).await?;
    wait_focused(&d, a, "a").await?;

    let wa = d.window(a).await?;
    let (x, y) = wa.exposed_body_point(&[]).ok_or_else(|| anyhow!("no body point in {wa:?}"))?;
    d.click(x, y).await?;
    d.wait_puppet("a", "the window got the press", |t| {
        int_at(t, &["puppet", "presses_total"]) == Some(1)
    })
    .await?;
    let tree = d.wm_tree_now().await?;
    assert_eq!(int_at(&tree, &["input", "modal_presses_total"]), Some(0), "{tree:#?}");
    Ok(())
}

/// S3.3: a window and its dialog minimize together and come back together,
/// with the dialog focused.
#[fuchsia::test]
async fn a_dialog_minimizes_and_restores_with_its_window() -> Result<(), Error> {
    let d = Desktop::new(&["a"]).await?;
    let (a, dialog) = with_dialog(&d).await?;
    d.command("a", fpuppet::Command::SetState(fpuppet::State::Minimized))?;
    d.wait_wm("both minimized", |t| {
        let ws = windows(t);
        [a, dialog].iter().all(|id| ws.iter().any(|w| w.id == *id && w.state == "minimized"))
    })
    .await?;
    // Activating the app (as a dock click does) brings both back.
    d.window_manager()?.activate(a).await?;
    d.wait_wm("both restored, the dialog focused", |t| {
        let ws = windows(t);
        ws.iter().any(|w| w.id == a && w.state == "normal" && w.visible)
            && ws.iter().any(|w| w.id == dialog && w.state == "normal" && w.visible && w.focused)
    })
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The element outlives no window
// ---------------------------------------------------------------------------
