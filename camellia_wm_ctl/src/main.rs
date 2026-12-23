// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `wm-ctl` (E4) -- drive `camellia.window.WindowManager` from `ffx`.
//!
//! Runs inside a shell surface's namespace, where the privileged protocol
//! is routed:
//!
//! ```sh
//! ffx component explore core/session-manager/session:session/camellia_wm/shell:dock \
//!     -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_wm_ctl \
//!     -c 'wm-ctl toggle launcher'
//! ```
//!
//! What it was for first: before T0 no input could be synthesised on FEMU,
//! so the verbs a button or a chord would send are sent from here instead --
//! B8's `launcher` scenario and the E4 hand pass both use it.
//!
//! T1 adds `wm-ctl input <script>`, a scripted virtual keyboard and mouse.
//! It runs from `core/ui` instead, whose exposed directory carries
//! `fuchsia.ui.test.input.Registry` (default explore layout, not
//! `-l namespace`):
//!
//! ```sh
//! ffx component explore core/ui --tools fuchsia-pkg://fuchsia.com/camellia_wm_ctl \
//!     -c "wm-ctl input 'click 400 300; chord Mod+Up'"
//! ```
//!
//! See `documentation/t0_t1_scripted_input.md`.

mod input;
mod script;

use anyhow::{Error, anyhow, bail};
use fidl_camellia_window as fwin;
use fuchsia_component::client::connect_to_protocol;

const USAGE: &str = "\
usage:
  wm-ctl show <surface>      SetShellSurfaceVisible(name, true)
  wm-ctl hide <surface>      SetShellSurfaceVisible(name, false)
  wm-ctl toggle <surface>    ToggleShellSurface(name)
  wm-ctl settings            OpenSettings (the Settings application)
  wm-ctl monitor             OpenMonitor (the System Monitor)
  wm-ctl windows             one WatchWindows snapshot
  wm-ctl activate <id>
  wm-ctl minimize <id>
  wm-ctl close <id>
  wm-ctl workspace <index>
  wm-ctl input [--mod KEY] [-v] <script>
                             scripted keyboard + mouse (run from core/ui);
                             steps separated by ';', e.g.
                             'move 400 300; click; chord Mod+Shift+L; type hi'
  steps: key K | down K | up K | chord A+B+K | type TEXT | home | move X Y |
         rmove DX DY | press [B] | release [B] | click [B] [X Y] |
         dclick [X Y] | drag X0 Y0 X1 Y1 [N] [MS] | scroll V [H] | wait MS
         media volume_up|volume_down
  Mod is --mod (default LEFTALT); buttons are left, right, middle.";

#[fuchsia::main]
async fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if let ["input", rest @ ..] = words.as_slice() {
        return input_command(rest).await;
    }
    let wm = connect_to_protocol::<fwin::WindowManagerMarker>()?;
    match words.as_slice() {
        ["show", name] => wm.set_shell_surface_visible(name, true).await?,
        ["hide", name] => wm.set_shell_surface_visible(name, false).await?,
        ["toggle", name] => wm.toggle_shell_surface(name).await?,
        // U7: the Settings application, as the panel's menu opens it.
        ["settings"] => {
            wm.open_settings().await?.map_err(|e| anyhow::anyhow!("OpenSettings: {e:?}"))?
        }
        ["monitor"] => {
            wm.open_monitor().await?.map_err(|e| anyhow::anyhow!("OpenMonitor: {e:?}"))?
        }
        // P5: the Store, as the launcher's Store entry opens it.
        ["store"] => wm.open_store().await?.map_err(|e| anyhow::anyhow!("OpenStore: {e:?}"))?,
        ["windows"] => {
            for w in wm.watch_windows().await? {
                println!(
                    "{}\t{}\t{:?}\tws={}\tfocused={}\t{:?}",
                    w.id.unwrap_or(0),
                    w.app_id.unwrap_or_default(),
                    w.state,
                    w.workspace.unwrap_or(0),
                    w.focused.unwrap_or(false),
                    w.title.unwrap_or_default()
                );
            }
        }
        ["activate", id] => wm.activate(id.parse()?).await?,
        ["minimize", id] => wm.minimize(id.parse()?).await?,
        ["close", id] => wm.close(id.parse()?).await?,
        ["workspace", i] => wm.switch_workspace(i.parse()?).await?,
        _ => bail!("{USAGE}"),
    }
    Ok(())
}

/// `wm-ctl input [--mod KEY] [-v] <script...>`. The script words are joined
/// with spaces, so it may be quoted as one argument or not at all.
async fn input_command(words: &[&str]) -> Result<(), Error> {
    let mut mod_key = fidl_fuchsia_input::Key::LeftAlt;
    let mut verbose = false;
    let mut rest = words;
    loop {
        match rest {
            ["--mod", k, tail @ ..] => {
                mod_key = script::parse_key(k, mod_key)
                    .ok_or_else(|| anyhow!("unknown --mod key `{k}`"))?;
                rest = tail;
            }
            ["-v", tail @ ..] => {
                verbose = true;
                rest = tail;
            }
            _ => break,
        }
    }
    if rest.is_empty() {
        bail!("{USAGE}");
    }
    let (actions, expect) =
        script::compile_with_expect(&rest.join(" "), mod_key).map_err(|e| anyhow!(e))?;
    input::run(&actions, verbose).await?;
    // T2: what the WM should show now, for the host to wait on
    // (`testing/golden/waits.py`). Printed only after every report was sent.
    println!("{}", expect.line());
    Ok(())
}
