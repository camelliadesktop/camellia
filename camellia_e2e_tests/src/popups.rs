// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A8 end-to-end cases for popups.

use anyhow::{Error, bail};
use fidl_camellia_test_puppet as fpuppet;
use fuchsia_async as fasync;

use crate::helpers::{csd_content_origin, int_at, puppet_tree, wait_focused};
use crate::realm::{Desktop, TIMEOUT};

/// E5 section 3: a press on a popup belongs to the popup. When the client
/// destroys the popup mid-press, the release must not reach the window that
/// was under it -- the WM re-points the press latch at itself.
#[fuchsia::test]
async fn a_popup_press_stays_in_the_popup() -> Result<(), Error> {
    let mut d = Desktop::new(&["a"]).await?;
    let a = d.present("a").await?;
    wait_focused(&d, a, "a").await?;

    d.command(
        "a",
        fpuppet::Command::OpenPopup(fpuppet::Popup {
            x: 40,
            y: 60,
            width: 200,
            height: 120,
            close_on_press: true,
        }),
    )?;
    d.wait_puppet("a", "the popup open", |t| int_at(t, &["puppet", "popup_open"]) == Some(1))
        .await?;
    d.wait_wm("one popup open", |t| int_at(t, &["render", "popups_open"]) == Some(1)).await?;

    // The middle of the popup, which lies over a's own body. Hover until the
    // popup itself reports the pointer -- `popups_open` counts a popup from
    // creation, and it is a pointer target only once its view has resolved
    // and the WM has placed it (A8 section 17). The nudge re-sends motion;
    // it is input, not a wait on time.
    let w = d.window(a).await?;
    let (cx, cy) = csd_content_origin(&w);
    let (x, y) = (cx + 40 + 100, cy + 60 + 60);
    let deadline = fasync::MonotonicInstant::after(TIMEOUT.into());
    for nudge in [0, 1].into_iter().cycle() {
        d.move_to(x + nudge, y).await?;
        let seen =
            d.tree_of("a").await.and_then(|t| int_at(&t, &["puppet", "popup_pointer_moves_total"]));
        if seen.unwrap_or(0) > 0 {
            break;
        }
        if fasync::MonotonicInstant::now() > deadline {
            bail!("the popup never reported the pointer at ({x}, {y})");
        }
    }
    d.click(x, y).await?;

    d.wait_puppet("a", "the popup pressed and gone", |t| {
        int_at(t, &["puppet", "popup_presses_total"]) == Some(1)
            && int_at(t, &["puppet", "popup_open"]) == Some(0)
    })
    .await?;
    d.wait_wm("no popup open", |t| int_at(t, &["render", "popups_open"]) == Some(0)).await?;
    let tree = puppet_tree(&d, "a").await?;
    assert_eq!(int_at(&tree, &["puppet", "presses_total"]), Some(0), "{tree:#?}");
    assert_eq!(
        int_at(&tree, &["puppet", "releases_total"]),
        Some(0),
        "the release leaked to the window under the popup: {tree:#?}"
    );
    Ok(())
}
