// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S3.4 / S3.5 end-to-end cases for the system file chooser.

use std::time::Duration;

use anyhow::{Context as _, Error, anyhow};
use diagnostics_reader::DiagnosticsHierarchy;
use fidl_camellia_test_puppet as fpuppet;
use fidl_fuchsia_input as input;
use fidl_fuchsia_sys2 as fsys;
use fuchsia_async as fasync;

use crate::helpers::{int_at, puppet_tree, str_at, wait_focused, windows, with_timeout};
use crate::realm::{Desktop, PICKER};

/// Puppet `name`'s `root/chooser/answer`: "" until the chooser answers,
/// then the URL it was given or the error (S3.5: through libcosmic's API).
fn chooser_answer(tree: &DiagnosticsHierarchy) -> String {
    str_at(tree, &["chooser", "answer"]).unwrap_or_default()
}

/// What the puppet read from the URL it was given (after writing it, for a
/// save).
fn chooser_contents(tree: &DiagnosticsHierarchy) -> String {
    str_at(tree, &["chooser", "contents"]).unwrap_or_default()
}

/// What the puppet writes when it saves (`camellia_test_puppet`'s `SAVED`).
const SAVED: &str = "saved by the puppet";

/// Puppet `name`, presented and focused, asks the chooser to open (or save
/// `name`), and the dialog appears as a focused transient of its window.
/// Returns (window id, dialog window id).
async fn with_chooser(d: &Desktop, name: &str, save: Option<&str>) -> Result<(u64, u64), Error> {
    let w = d.present(name).await?;
    ask_chooser(d, name, w, save).await
}

/// [`with_chooser`] for puppet `name` already presented as window `w`.
async fn ask_chooser(
    d: &Desktop,
    name: &str,
    w: u64,
    save: Option<&str>,
) -> Result<(u64, u64), Error> {
    wait_focused(d, w, name).await?;
    d.command(
        name,
        fpuppet::Command::OpenChooser(fpuppet::OpenChooser {
            save: save.is_some(),
            name: save.unwrap_or_default().to_string(),
        }),
    )?;
    let tree = d
        .wait_wm(&format!("a chooser dialog of {name}'s window, placed and focused"), |t| {
            windows(t).iter().any(|x| x.transient_for == w && x.visible && x.focused)
        })
        .await?;
    let dialog = windows(&tree)
        .into_iter()
        .find(|x| x.transient_for == w)
        .map(|x| x.id)
        .ok_or_else(|| anyhow!("no dialog"))?;
    // The window manager places and focuses the transient as it makes it,
    // before the picker has drawn into it: wait until the picker has as many
    // dialog windows up as the window manager has dialogs.
    let dialogs = windows(&tree).iter().filter(|x| x.transient_for != 0).count() as i64;
    d.wait_on(PICKER, "the dialog's window up", |t| {
        int_at(t, &["file_chooser", "shown_dialogs"]) == Some(dialogs)
    })
    .await?;
    Ok((w, dialog))
}

/// Keys until puppet `name` has an answer: the dialog lists its folder
/// asynchronously, so a key may arrive before there is anything to pick, and
/// these keys do nothing then.
async fn keys_until_answer(
    d: &mut Desktop,
    name: &str,
    keys: &[input::Key],
) -> Result<String, Error> {
    for _ in 0..20 {
        for key in keys {
            d.tap(*key).await?;
        }
        let deadline = fasync::MonotonicInstant::after(Duration::from_millis(500).into());
        loop {
            let answer = chooser_answer(&puppet_tree(d, name).await?);
            if !answer.is_empty() {
                return Ok(answer);
            }
            if fasync::MonotonicInstant::now() > deadline {
                break;
            }
            fasync::Timer::new(Duration::from_millis(50)).await;
        }
    }
    Err(anyhow!("puppet {name}: no answer from the chooser"))
}

/// S3.4: the chooser's dialog is a transient of the asking window, belongs
/// to the asking app, and Escape cancels it: the app hears `CANCELLED` and
/// its window has focus back.
#[fuchsia::test]
async fn the_chooser_opens_a_dialog_of_the_asking_window() -> Result<(), Error> {
    let mut d = Desktop::with_picker(&["a"]).await?;
    let (a, dialog) = with_chooser(&d, "a", None).await?;

    let infos = with_timeout("WatchWindows", d.window_manager()?.watch_windows()).await??;
    let info_of = |id| infos.iter().find(|w| w.id == Some(id)).cloned();
    let (ia, id) = (info_of(a).context("window a")?, info_of(dialog).context("the dialog")?);
    assert_eq!(id.transient_for, Some(a), "{id:?}");
    assert_eq!(id.app_id, ia.app_id, "the dialog is the asking app's: {id:?} {ia:?}");
    d.wait_on(PICKER, "one dialog open", |t| {
        int_at(t, &["file_chooser", "open_dialogs"]) == Some(1)
    })
    .await?;

    let answer = keys_until_answer(&mut d, "a", &[input::Key::Escape]).await?;
    assert_eq!(answer, "Cancelled");
    d.wait_wm("the dialog gone", |t| windows(t).iter().all(|w| w.id != dialog)).await?;
    wait_focused(&d, a, "a").await?;
    d.wait_on(PICKER, "no dialog open", |t| {
        int_at(t, &["file_chooser", "open_dialogs"]) == Some(0)
    })
    .await?;
    Ok(())
}

/// S3.4: a pick comes back as a place and a path inside it. Going up and
/// back first does not leave the app's place: the dialog is confined to the
/// request's places, so the first item is still the app's file.
#[fuchsia::test]
async fn the_chooser_picks_a_file_in_the_apps_folder() -> Result<(), Error> {
    let mut d = Desktop::with_picker(&["a"]).await?;
    with_chooser(&d, "a", None).await?;
    d.hold(input::Key::LeftAlt).await?;
    d.tap(input::Key::Up).await?;
    d.release(input::Key::LeftAlt).await?;
    d.tap(input::Key::Backspace).await?;
    let answer = keys_until_answer(&mut d, "a", &[input::Key::Home, input::Key::Enter]).await?;
    assert_eq!(answer, "file:///documents/hello.txt");
    // S3.5: the URL names the app's own file, which it reads.
    assert_eq!(chooser_contents(&puppet_tree(&d, "a").await?), "hello");
    d.wait_on(PICKER, "one pick counted", |t| {
        int_at(t, &["file_chooser", "picked_total"]) == Some(1)
    })
    .await?;
    Ok(())
}

/// S3.4: a save answers the suggested name in the app's (writable) place.
/// S3.5: the app writes the file through that URL.
#[fuchsia::test]
async fn the_chooser_saves_into_the_apps_folder() -> Result<(), Error> {
    let mut d = Desktop::with_picker(&["a"]).await?;
    with_chooser(&d, "a", Some("new.txt")).await?;
    let answer = keys_until_answer(&mut d, "a", &[input::Key::Enter]).await?;
    assert_eq!(answer, "file:///documents/new.txt");
    assert_eq!(chooser_contents(&puppet_tree(&d, "a").await?), SAVED);
    Ok(())
}

/// S3.5: saving onto a name that exists asks first (cosmic-files' own
/// Replace page), and once confirmed the app replaces the file; the next
/// dialog opens what was saved.
#[fuchsia::test]
async fn a_save_onto_an_existing_name_asks_to_replace() -> Result<(), Error> {
    let mut d = Desktop::with_picker(&["a"]).await?;
    let (a, dialog) = with_chooser(&d, "a", Some("hello.txt")).await?;
    d.tap(input::Key::Enter).await?;
    // The question, not an answer: the dialog is still up.
    fasync::Timer::new(Duration::from_millis(1500)).await;
    assert_eq!(chooser_answer(&puppet_tree(&d, "a").await?), "", "saved without asking");
    let tree = d.wm_tree_now().await?;
    assert!(windows(&tree).iter().any(|w| w.id == dialog), "{tree:#?}");
    let answer = keys_until_answer(&mut d, "a", &[input::Key::Enter]).await?;
    assert_eq!(answer, "file:///documents/hello.txt");
    assert_eq!(chooser_contents(&puppet_tree(&d, "a").await?), SAVED);
    d.wait_wm("the dialog gone", |t| windows(t).iter().all(|w| w.id != dialog)).await?;

    ask_chooser(&d, "a", a, None).await?;
    let answer = keys_until_answer(&mut d, "a", &[input::Key::Home, input::Key::Enter]).await?;
    assert_eq!(answer, "file:///documents/hello.txt");
    assert_eq!(chooser_contents(&puppet_tree(&d, "a").await?), SAVED);
    Ok(())
}

/// S3.5 (section 4.9): the picker going away ends every open dialog: each
/// waiting app's call fails (not a cancel, not a hang), the window manager
/// removes the orphaned dialogs, and the next request starts the picker
/// again.
#[fuchsia::test]
async fn stopping_the_picker_fails_every_open_dialog() -> Result<(), Error> {
    let mut d = Desktop::with_picker(&["a", "b"]).await?;
    let (a, da) = with_chooser(&d, "a", None).await?;
    let (_, db) = with_chooser(&d, "b", None).await?;
    let lifecycle =
        d.realm.root.connect_to_protocol_at_exposed_dir::<fsys::LifecycleControllerProxy>()?;
    with_timeout("StopInstance", lifecycle.stop_instance(&format!("./{PICKER}")))
        .await??
        .map_err(|e| anyhow!("StopInstance: {e:?}"))?;
    for name in ["a", "b"] {
        // The runtime's own words for a picker that went away
        // (`chooser.rs::lost`), not libcosmic's error text.
        d.wait_puppet(name, "the call failed", |t| {
            chooser_answer(t).contains("the file chooser went away")
        })
        .await?;
    }
    d.wait_wm("both dialogs gone", |t| windows(t).iter().all(|w| w.id != da && w.id != db)).await?;

    d.window_manager()?.activate(a).await?;
    ask_chooser(&d, "a", a, None).await?;
    let answer = keys_until_answer(&mut d, "a", &[input::Key::Escape]).await?;
    assert_eq!(answer, "Cancelled");
    Ok(())
}

/// S3.4: one dialog per window: a second request while one is open is
/// `BUSY`, and the open one carries on.
#[fuchsia::test]
async fn a_second_request_for_one_window_is_busy() -> Result<(), Error> {
    let d = Desktop::with_picker(&["a"]).await?;
    let (_, dialog) = with_chooser(&d, "a", None).await?;
    d.command(
        "a",
        fpuppet::Command::OpenChooser(fpuppet::OpenChooser { save: false, name: String::new() }),
    )?;
    d.wait_puppet("a", "the chooser answered BUSY", |t| chooser_answer(t).ends_with("Busy"))
        .await?;
    let tree = d.wm_tree_now().await?;
    assert!(windows(&tree).iter().any(|w| w.id == dialog && w.visible), "{tree:#?}");
    d.wait_on(PICKER, "BUSY counted, one dialog open", |t| {
        int_at(t, &["file_chooser", "busy_total"]) == Some(1)
            && int_at(t, &["file_chooser", "open_dialogs"]) == Some(1)
    })
    .await?;
    Ok(())
}

/// S3.4 (S3.3's open case): closing the window closes its dialog, and the
/// request is answered `CANCELLED` -- the dialog is another component's, so
/// this is the window manager's doing, not the app's.
#[fuchsia::test]
async fn closing_the_window_cancels_its_dialog() -> Result<(), Error> {
    let d = Desktop::with_picker(&["a"]).await?;
    let (a, dialog) = with_chooser(&d, "a", None).await?;
    d.window_manager()?.close(a).await?;
    d.wait_wm("the dialog gone", |t| windows(t).iter().all(|w| w.id != dialog)).await?;
    d.wait_on(PICKER, "the request cancelled", |t| {
        int_at(t, &["file_chooser", "cancelled_total"]) == Some(1)
            && int_at(t, &["file_chooser", "open_dialogs"]) == Some(0)
    })
    .await?;
    Ok(())
}

/// S3.4 (section 4.9): two apps' dialogs at once, each a transient of its
/// own window and each its own app's.
#[fuchsia::test]
async fn two_apps_each_get_their_own_dialog() -> Result<(), Error> {
    let d = Desktop::with_picker(&["a", "b"]).await?;
    let (a, da) = with_chooser(&d, "a", None).await?;
    let (b, db) = with_chooser(&d, "b", None).await?;
    let infos = with_timeout("WatchWindows", d.window_manager()?.watch_windows()).await??;
    let info_of = |id| infos.iter().find(|w| w.id == Some(id)).cloned();
    for (window, dialog) in [(a, da), (b, db)] {
        let (iw, id) = (info_of(window).context("window")?, info_of(dialog).context("dialog")?);
        assert_eq!(id.transient_for, Some(window), "{id:?}");
        assert_eq!(id.app_id, iw.app_id, "{id:?} {iw:?}");
    }
    d.wait_on(PICKER, "two dialogs open", |t| {
        int_at(t, &["file_chooser", "open_dialogs"]) == Some(2)
    })
    .await?;
    Ok(())
}

/// S3.4: maximizing a dialog (Mod+Shift+F) does not end the picker. Its first
/// frame at the new size used to find a buffer configured for the old one,
/// and the tiny-skia compositor's `expect` took the process -- every open
/// dialog -- with it; it now reconfigures and redraws. The dialog then still
/// answers.
#[fuchsia::test]
async fn a_maximized_dialog_keeps_the_picker() -> Result<(), Error> {
    let mut d = Desktop::with_picker(&["a"]).await?;
    let (_, dialog) = with_chooser(&d, "a", None).await?;
    d.hold(input::Key::LeftAlt).await?;
    d.hold(input::Key::LeftShift).await?;
    d.tap(input::Key::F).await?;
    d.release(input::Key::LeftShift).await?;
    d.release(input::Key::LeftAlt).await?;
    d.wait_wm("the dialog maximized", |t| {
        windows(t).iter().any(|w| w.id == dialog && w.state == "maximized")
    })
    .await?;
    let answer = keys_until_answer(&mut d, "a", &[input::Key::Escape]).await?;
    assert_eq!(answer, "Cancelled", "the picker died, or the dialog stopped answering");
    d.wait_on(PICKER, "the request cancelled, not failed", |t| {
        int_at(t, &["file_chooser", "cancelled_total"]) == Some(1)
    })
    .await?;
    Ok(())
}
