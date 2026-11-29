// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Inspect readers, timeouts, and shared multi-window test setup helpers.

use anyhow::{Error, anyhow, bail};
use diagnostics_reader::DiagnosticsHierarchy;
use fidl_fuchsia_input as input;
use fuchsia_async as fasync;

use crate::realm::{Desktop, TIMEOUT};

/// Inset from a window's outer rect that is safely inside its **body**: past
/// the accent ring and C7's grab margin on the sides and bottom, and past the
/// 47 px title bar on top (scale 1.0).
pub(crate) const BODY_INSET: i64 = 16;

pub(crate) const TITLE_BAR: i64 = 47;

// ---------------------------------------------------------------------------
// Local components
// ---------------------------------------------------------------------------

pub(crate) fn int_at(tree: &DiagnosticsHierarchy, path: &[&str]) -> Option<i64> {
    tree.get_property_by_path(path).and_then(|p| p.number_as_int())
}

pub(crate) fn str_at(tree: &DiagnosticsHierarchy, path: &[&str]) -> Option<String> {
    tree.get_property_by_path(path).and_then(|p| p.string()).map(str::to_string)
}

/// One window from the WM's `windows/by_id` (T2).
#[derive(Clone, Debug)]
pub(crate) struct Window {
    pub(crate) id: u64,
    pub(crate) state: String,
    pub(crate) focused: bool,
    pub(crate) visible: bool,
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) w: i64,
    pub(crate) h: i64,
    /// S3.3: the id of the window this one is a dialog of, 0 if none.
    pub(crate) transient_for: u64,
}

impl Window {
    /// A point in this window's body (not its title bar, ring or resize
    /// band) that no window in `above` covers -- where a click reaches this
    /// window's client. Scans a coarse grid; None if the body is covered.
    pub(crate) fn exposed_body_point(&self, above: &[&Window]) -> Option<(i64, i64)> {
        let (x0, x1) = (self.x + BODY_INSET, self.x + self.w - BODY_INSET);
        let (y0, y1) = (self.y + TITLE_BAR + BODY_INSET, self.y + self.h - BODY_INSET);
        // Clear of the other window's ring and its outward resize band.
        let m = 8;
        (y0..y1).step_by(8).flat_map(|y| (x0..x1).step_by(8).map(move |x| (x, y))).find(
            |&(x, y)| {
                above.iter().all(|o| {
                    !(x >= o.x - m && x < o.x + o.w + m && y >= o.y - m && y < o.y + o.h + m)
                })
            },
        )
    }
}

pub(crate) fn windows(tree: &DiagnosticsHierarchy) -> Vec<Window> {
    let Some(by_id) = tree.get_child_by_path(&["windows", "by_id"]) else { return vec![] };
    let mut out: Vec<Window> = by_id
        .children
        .iter()
        .filter_map(|node| {
            let int = |k: &str| node.get_property(k).and_then(|p| p.number_as_int());
            Some(Window {
                id: node.name.parse().ok()?,
                state: node.get_property("state").and_then(|p| p.string())?.to_string(),
                focused: int("focused")? == 1,
                visible: int("visible")? == 1,
                x: int("x")?,
                y: int("y")?,
                w: int("w")?,
                h: int("h")?,
                transient_for: int("transient_for").unwrap_or(0) as u64,
            })
        })
        .collect();
    out.sort_by_key(|w| w.id);
    out
}

pub(crate) async fn with_timeout<T>(
    what: &str,
    fut: impl std::future::Future<Output = T>,
) -> Result<T, Error> {
    use futures::FutureExt as _;
    let timer = fasync::Timer::new(TIMEOUT);
    futures::select! {
        out = fut.fuse() => Ok(out),
        _ = timer.fuse() => Err(anyhow!("timed out waiting for {what}")),
    }
}

/// Wait until the WM says window `id` is focused and puppet `name` says it
/// was told so (E0's `WatchFocused` reached the client).
pub(crate) async fn wait_focused(d: &Desktop, id: u64, name: &str) -> Result<(), Error> {
    d.wait_wm(&format!("window {id} ({name}) to be focused"), |t| {
        windows(t).iter().any(|w| w.id == id && w.focused)
    })
    .await?;
    d.wait_puppet(name, "focused", |t| int_at(t, &["puppet", "focused"]) == Some(1)).await?;
    Ok(())
}

pub(crate) async fn puppet_tree(d: &Desktop, name: &str) -> Result<DiagnosticsHierarchy, Error> {
    d.tree_of(name).await.ok_or_else(|| anyhow!("puppet {name} published no tree"))
}

/// Two puppets, `a` and `b`, as windows, with `b` (presented last, so
/// focused) snapped to the right half. A2's cascade puts the second window
/// only 30 px from the first, which leaves no click target in the first's
/// body; snapping separates them with a WM verb, so the layout is the WM's
/// own and not the test's arithmetic. Returns the two window ids.
pub(crate) async fn side_by_side(d: &mut Desktop) -> Result<(u64, u64), Error> {
    let a = d.present("a").await?;
    let b = d.present("b").await?;
    wait_focused(d, b, "b").await?;
    d.hold(input::Key::LeftAlt).await?;
    d.tap(input::Key::Right).await?;
    d.release(input::Key::LeftAlt).await?;
    d.wait_wm("window b to snap right", |t| {
        windows(t).iter().any(|w| w.id == b && w.state == "snapped")
    })
    .await?;
    Ok((a, b))
}

// ---------------------------------------------------------------------------
// Smoke: the realm itself (the spike's three questions)
// ---------------------------------------------------------------------------

/// The puppet is a libcosmic app, so it draws its own header (C6): the WM
/// draws no chrome for it and its content starts at the window's top-left
/// (C6 section 10: a CSD window fills its whole cell), at any scale.
pub(crate) fn csd_content_origin(w: &Window) -> (i64, i64) {
    (w.x, w.y)
}

/// Wait until E0's `WatchWindows` reports window `id` with `title`.
pub(crate) async fn wait_title(d: &Desktop, id: u64, title: &str) -> Result<(), Error> {
    let wm = d.window_manager()?;
    let deadline = fasync::MonotonicInstant::after(TIMEOUT.into());
    let mut last = None;
    loop {
        // A hanging get: the first call answers at once, later ones on a
        // change -- bounded so a title that never comes fails, not hangs.
        let remaining = deadline - fasync::MonotonicInstant::now();
        if remaining.into_nanos() <= 0 {
            bail!("timed out waiting for window {id}'s title to be {title:?}; last {last:?}");
        }
        let windows = match with_timeout("WatchWindows", wm.watch_windows()).await {
            Ok(r) => r?,
            Err(_) => continue,
        };
        let got = windows.iter().find(|w| w.id == Some(id)).and_then(|w| w.title.clone());
        if got.as_deref() == Some(title) {
            return Ok(());
        }
        last = got;
    }
}
