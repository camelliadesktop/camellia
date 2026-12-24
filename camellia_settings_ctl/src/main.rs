// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `settings-ctl` (G3) -- drive `camellia.settings.*Manager` from `ffx`.
//!
//! Until the settings application exists, this is the only client of the
//! privileged half of the provider. It is not a component that does anything
//! on its own: `camellia_settings_ctl` in the session is a **namespace** that
//! the managers are routed into, and this binary runs inside it via
//!
//! ```sh
//! ffx component explore core/session-manager/session:session/camellia_settings_ctl \
//!     --tools fuchsia-pkg://fuchsia.com/camellia_settings_ctl \
//!     -c 'settings-ctl theme select-dark cosmic-dark'
//! ```
//!
//! -- the same mechanism B8 uses to reach the in-tree `input` tool. Routing
//! stays the privilege boundary: the managers go to this one child and to
//! nothing else.

use anyhow::{Context, Error, bail};
use fidl_camellia_fonts as ffonts;
use fidl_camellia_settings as fsettings;
use fuchsia_component::client::connect_to_protocol;

const USAGE: &str = "\
usage:
  settings-ctl theme list
  settings-ctl theme select-dark <name>
  settings-ctl theme select-light <name>
  settings-ctl theme mode dark|light
  settings-ctl theme mode auto [sun|<HH:MM light> <HH:MM dark>]      G9 (default: the last schedule)
  settings-ctl theme gap <px>
  settings-ctl theme desktop <#rrggbb>|theme [dark|light]      (default: the active mode)
  settings-ctl theme shadow <margin> <offset_y> <focused> <unfocused> [dark|light]
  settings-ctl theme hint on|off|auto|strength <0..0.3>|colour <#rrggbb>   (the active mode)
  settings-ctl theme customize dark|light '<builder patch ron>'
  settings-ctl theme reset-custom dark|light
  settings-ctl theme show
  settings-ctl theme fonts show
  settings-ctl theme fonts interface|mono <family>|default [weight]
  settings-ctl theme fonts star [<family>...]
  settings-ctl theme fonts hinting on|off
  settings-ctl theme fonts darkening on|off
  settings-ctl fonts list
  settings-ctl fonts install <path>     e.g. /data/Lobster-Regular.ttf (install-font.sh pushes it there)
  settings-ctl fonts remove <file name>
  settings-ctl config set '<ron fragment>'
  settings-ctl config reset
  settings-ctl config show
  settings-ctl library set '<ron fragment>'   e.g. '(favorites: [\"org.camelliadesktop.CosmicHello\"])'
  settings-ctl library reset
  settings-ctl library show
  settings-ctl assoc set <mime> <app id>     S4: the logged-in account's default app for a file type
  settings-ctl assoc clear <mime>
  settings-ctl intl show                          G8: the language, hour cycle and time zone
  settings-ctl intl set-languages [<tag>,...]     e.g. el,en-US; none: the login language
  settings-ctl intl set-hour-cycle auto|h23|h12
  settings-ctl intl set-time-zone <IANA zone>     admin; e.g. Europe/Athens
  settings-ctl intl set-login-language <tag>      admin";

/// G8a: a RON string for a tag or zone. The service validates the value;
/// this only keeps it from ending the string early.
fn ron_string(value: &str) -> Result<String, Error> {
    if value.contains(['\"', '\\']) || value.chars().any(char::is_control) {
        bail!("{value:?} is not a tag or zone name");
    }
    Ok(format!("\"{value}\""))
}

/// G8a: one `intl` key through `ConfigManager.Set`.
async fn set_intl(key: &str, value: String) -> Result<(), Error> {
    let fragment = format!("(intl: ({key}: {value}))");
    let m = connect_to_protocol::<fsettings::ConfigManagerMarker>()?;
    m.set(buffer(&fragment)?).await?.map_err(|e| anyhow::anyhow!("refused: {e:?}"))?;
    println!("set {fragment}");
    Ok(())
}

/// G8a: the `intl: (...)` block of a configuration document.
fn intl_block(config: &str) -> Option<&str> {
    let start = config.find("intl: (")?;
    let mut depth = 0;
    for (i, c) in config[start..].char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&config[start..=start + i]);
                }
            }
            _ => {}
        }
    }
    None
}

fn buffer(text: &str) -> Result<fidl_fuchsia_mem::Buffer, Error> {
    let vmo = zx::Vmo::create(text.len() as u64)?;
    vmo.write(text.as_bytes(), 0)?;
    Ok(fidl_fuchsia_mem::Buffer { vmo, size: text.len() as u64 })
}

fn read(buffer: &fidl_fuchsia_mem::Buffer) -> Result<String, Error> {
    let mut bytes = vec![0u8; buffer.size as usize];
    buffer.vmo.read(&mut bytes, 0)?;
    Ok(String::from_utf8(bytes)?)
}

/// The font settings as the provider publishes them now.
async fn current_fonts() -> Result<fsettings::Fonts, Error> {
    let t = connect_to_protocol::<fsettings::ThemeMarker>()?;
    Ok(t.watch().await?.fonts.unwrap_or_default())
}

#[fuchsia::main]
async fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["theme", "list"] => {
            let m = connect_to_protocol::<fsettings::ThemeManagerMarker>()?;
            for t in m.list_themes().await? {
                println!("{:<20} {}", t.name, if t.is_dark { "dark" } else { "light" });
            }
        }
        ["theme", "select-dark", name] => {
            let m = connect_to_protocol::<fsettings::ThemeManagerMarker>()?;
            m.select_dark(name).await?.map_err(|e| anyhow::anyhow!("{e:?}"))?;
            println!("dark theme: {name}");
        }
        ["theme", "select-light", name] => {
            let m = connect_to_protocol::<fsettings::ThemeManagerMarker>()?;
            m.select_light(name).await?.map_err(|e| anyhow::anyhow!("{e:?}"))?;
            println!("light theme: {name}");
        }
        ["theme", "mode", "auto", when @ ..] => {
            let schedule = match when {
                [] => None,
                // The own times are kept for when they are wanted again.
                ["sun"] => {
                    let theme = connect_to_protocol::<fsettings::ThemeMarker>()?.watch().await?;
                    let kept = theme.schedule.context("the theme has no schedule")?;
                    Some(fsettings::ModeSchedule { own_times: false, ..kept })
                }
                [light, dark] => Some(fsettings::ModeSchedule {
                    own_times: true,
                    light: minutes(light)?,
                    dark: minutes(dark)?,
                }),
                _ => bail!("{USAGE}"),
            };
            let m = connect_to_protocol::<fsettings::ModeManagerMarker>()?;
            m.set_auto_mode(schedule.as_ref()).await?.map_err(|e| anyhow::anyhow!("{e:?}"))?;
            println!("mode: auto");
        }
        ["theme", "mode", mode] => {
            let m = connect_to_protocol::<fsettings::ModeManagerMarker>()?;
            let dark = match *mode {
                "dark" => true,
                "light" => false,
                other => bail!("mode must be dark or light, not {other:?}"),
            };
            m.set_mode(dark).await?;
            println!("mode: {mode}");
        }
        ["theme", "gap", px] => {
            let m = connect_to_protocol::<fsettings::ThemeManagerMarker>()?;
            m.set_bar_menu_gap(px.parse().context("gap must be an integer")?).await?;
            println!("bar menu gap: {px}");
        }
        ["theme", "desktop", value, rest @ ..] if rest.len() <= 1 => {
            let dark = mode_or_active(rest.first().copied()).await?;
            let m = connect_to_protocol::<fsettings::ThemeManagerMarker>()?;
            let color = if *value == "theme" {
                None
            } else {
                let hex = value.trim_start_matches('#');
                if hex.len() != 6 {
                    bail!("desktop colour must be #rrggbb or 'theme'");
                }
                let ch =
                    |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map(|v| v as f32 / 255.0);
                Some(Box::new(fsettings::Color { r: ch(0)?, g: ch(2)?, b: ch(4)?, a: 1.0 }))
            };
            m.set_desktop_background(dark, color.as_deref()).await?;
            println!("desktop ({}): {value}", if dark { "dark" } else { "light" });
        }
        // C13: one mode's shadow. The colour is left at the default (black).
        ["theme", "shadow", margin, offset, focused, unfocused, rest @ ..] if rest.len() <= 1 => {
            let dark = mode_or_active(rest.first().copied()).await?;
            let m = connect_to_protocol::<fsettings::ThemeManagerMarker>()?;
            let shadow = fsettings::Shadow {
                margin: Some(margin.parse().context("margin must be a whole number")?),
                offset_y: Some(offset.parse().context("offset_y must be an integer")?),
                opacity_focused: Some(focused.parse().context("focused opacity must be a number")?),
                opacity_unfocused: Some(
                    unfocused.parse().context("unfocused opacity must be a number")?,
                ),
                ..Default::default()
            };
            m.set_shadow(dark, &shadow).await?;
            println!(
                "shadow ({}): {margin} {offset} {focused} {unfocused}",
                if dark { "dark" } else { "light" }
            );
        }
        // C16: the active mode's wallpaper hint; one part changes, the rest is
        // kept as the provider last published it.
        ["theme", "hint", rest @ ..] if !rest.is_empty() => {
            let t = connect_to_protocol::<fsettings::ThemeMarker>()?;
            let snap = t.watch().await?;
            let dark = snap.chrome.as_ref().and_then(|c| c.is_dark).unwrap_or(true);
            let now = snap.hint.unwrap_or_default();
            let mut enabled = now.enabled.unwrap_or(true);
            let mut strength = now.strength.unwrap_or(0.03);
            let mut colour = now.colour.map(Box::new);
            match rest {
                ["on"] => enabled = true,
                ["off"] => enabled = false,
                ["auto"] => colour = None,
                ["strength", v] => strength = v.parse().context("strength must be a number")?,
                ["colour", hex] => {
                    let h = hex.trim_start_matches('#');
                    if h.len() != 6 {
                        bail!("hint colour must be #rrggbb");
                    }
                    let ch =
                        |i: usize| u8::from_str_radix(&h[i..i + 2], 16).map(|v| v as f32 / 255.0);
                    colour = Some(Box::new(fsettings::Color {
                        r: ch(0)?,
                        g: ch(2)?,
                        b: ch(4)?,
                        a: 1.0,
                    }));
                }
                _ => bail!("usage: theme hint on|off|auto|strength <0..0.3>|colour <#rrggbb>"),
            }
            let m = connect_to_protocol::<fsettings::ThemeManagerMarker>()?;
            m.set_hint(dark, enabled, strength, colour.as_deref()).await?;
            println!(
                "hint ({}): {} strength {strength}{}",
                if dark { "dark" } else { "light" },
                if enabled { "on" } else { "off" },
                if colour.is_some() { " override" } else { " auto" }
            );
        }
        ["theme", "customize", mode, fragment] => {
            let m = connect_to_protocol::<fsettings::ThemeManagerMarker>()?;
            let dark = match *mode {
                "dark" => true,
                "light" => false,
                other => bail!("mode must be dark or light, not {other:?}"),
            };
            m.customize(dark, buffer(fragment)?).await?.map_err(|e| anyhow::anyhow!("{e:?}"))?;
            println!("customized {mode}: {fragment}");
        }
        ["theme", "reset-custom", mode] => {
            let m = connect_to_protocol::<fsettings::ThemeManagerMarker>()?;
            let dark = match *mode {
                "dark" => true,
                "light" => false,
                other => bail!("mode must be dark or light, not {other:?}"),
            };
            m.reset_customizations(dark).await?;
            println!("reset customizations: {mode}");
        }
        // K4c: font choices. Read-modify-write over the current snapshot,
        // because SetFonts replaces all three settings.
        ["theme", "fonts", "show"] => {
            let fonts = current_fonts().await?;
            println!("{fonts:#?}");
        }
        ["theme", "fonts", which @ ("interface" | "mono"), rest @ ..] if !rest.is_empty() => {
            let choice = match rest {
                ["default"] => None,
                [family] => Some(fsettings::FontChoice { family: family.to_string(), weight: 400 }),
                [family, weight] => Some(fsettings::FontChoice {
                    family: family.to_string(),
                    weight: weight.parse().context("weight must be 100-900")?,
                }),
                _ => bail!("usage: theme fonts {which} <family>|default [weight]"),
            };
            let mut fonts = current_fonts().await?;
            if *which == "interface" {
                fonts.interface = choice;
            } else {
                fonts.monospace = choice;
            }
            connect_to_protocol::<fsettings::ThemeManagerMarker>()?.set_fonts(&fonts).await?;
            println!("{which} font: {}", rest.join(" "));
        }
        ["theme", "fonts", "hinting", value @ ("on" | "off")] => {
            let mut fonts = current_fonts().await?;
            fonts.hinting = Some(*value == "on");
            connect_to_protocol::<fsettings::ThemeManagerMarker>()?.set_fonts(&fonts).await?;
            println!("hinting: {value}");
        }
        ["theme", "fonts", "darkening", value @ ("on" | "off")] => {
            let mut fonts = current_fonts().await?;
            fonts.stem_darkening = Some(*value == "on");
            connect_to_protocol::<fsettings::ThemeManagerMarker>()?.set_fonts(&fonts).await?;
            println!("stem darkening: {value}");
        }
        ["theme", "fonts", "star", families @ ..] => {
            let mut fonts = current_fonts().await?;
            fonts.starred = Some(families.iter().map(|f| f.to_string()).collect());
            connect_to_protocol::<fsettings::ThemeManagerMarker>()?.set_fonts(&fonts).await?;
            println!("starred: {families:?}");
        }
        // K4d: installed fonts, through the privileged camellia.fonts.Manager.
        ["fonts", "list"] => {
            let m = connect_to_protocol::<ffonts::ManagerMarker>()?;
            let fonts = m.list_installed().await?;
            if fonts.is_empty() {
                println!("no installed fonts");
            }
            for f in fonts {
                println!("{:<40} {}", f.file_name, f.families.join(", "));
            }
        }
        ["fonts", "install", path] => {
            let bytes = std::fs::read(path).with_context(|| format!("reading {path}"))?;
            let name = std::path::Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .context("the path has no file name")?
                .to_string();
            let m = connect_to_protocol::<ffonts::ManagerMarker>()?;
            let vmo = zx::Vmo::create(bytes.len() as u64)?;
            vmo.write(&bytes, 0)?;
            let families = m
                .install(&name, fidl_fuchsia_mem::Buffer { vmo, size: bytes.len() as u64 })
                .await?
                .map_err(|e| anyhow::anyhow!("install refused: {e:?}"))?;
            println!("installed {name}: {}", families.join(", "));
        }
        ["fonts", "remove", name] => {
            let m = connect_to_protocol::<ffonts::ManagerMarker>()?;
            m.remove(name).await?.map_err(|e| anyhow::anyhow!("{e:?}"))?;
            println!("removed {name}");
        }
        ["theme", "show"] => {
            let t = connect_to_protocol::<fsettings::ThemeMarker>()?;
            let snap = t.watch().await?;
            println!("generation {}  name {:?}", snap.generation.unwrap_or(0), snap.name);
            println!("{:#?}", snap.chrome);
        }
        ["config", "set", fragment] => {
            let m = connect_to_protocol::<fsettings::ConfigManagerMarker>()?;
            m.set(buffer(fragment)?).await?.map_err(|e| anyhow::anyhow!("{e:?}"))?;
            println!("set");
        }
        ["config", "reset"] => {
            let m = connect_to_protocol::<fsettings::ConfigManagerMarker>()?;
            m.reset().await?;
            println!("reset");
        }
        // E4: the app library, `config`'s three verbs on the second document.
        ["library", "set", fragment] => {
            let m = connect_to_protocol::<fsettings::LibraryManagerMarker>()?;
            m.set(buffer(fragment)?).await?.map_err(|e| anyhow::anyhow!("refused: {e:?}"))?;
            println!("set");
        }
        ["library", "reset"] => {
            let m = connect_to_protocol::<fsettings::LibraryManagerMarker>()?;
            m.reset().await?;
            println!("reset");
        }
        // S4: the account's default app per file type (it shows in `library show`).
        ["assoc", "set", mime, app_id] => {
            let m = connect_to_protocol::<fsettings::AssociationsManagerMarker>()?;
            m.set_default(mime, app_id).await?.map_err(|e| anyhow::anyhow!("refused: {e:?}"))?;
            println!("set {mime} -> {app_id}");
        }
        ["assoc", "clear", mime] => {
            let m = connect_to_protocol::<fsettings::AssociationsManagerMarker>()?;
            m.clear_default(mime).await?.map_err(|e| anyhow::anyhow!("refused: {e:?}"))?;
            println!("cleared {mime}");
        }
        ["library", "show"] => {
            let c = connect_to_protocol::<fsettings::LibraryMarker>()?;
            let snap = c.watch().await?;
            println!("generation {}", snap.generation.unwrap_or(0));
            if let Some(b) = snap.library {
                println!("{}", read(&b)?);
            }
        }
        ["intl", "show"] => {
            let c = connect_to_protocol::<fsettings::ConfigMarker>()?;
            let snap = c.watch().await?;
            let text = match snap.config {
                Some(b) => read(&b)?,
                None => String::new(),
            };
            println!("{}", intl_block(&text).unwrap_or("intl: (defaults)"));
        }
        ["intl", "set-languages"] => set_intl("languages", "[]".into()).await?,
        ["intl", "set-languages", list] => {
            let tags = list
                .split(',')
                .filter(|t| !t.is_empty())
                .map(ron_string)
                .collect::<Result<Vec<_>, _>>()?;
            set_intl("languages", format!("[{}]", tags.join(", "))).await?
        }
        ["intl", "set-hour-cycle", value @ ("auto" | "h23" | "h12")] => {
            set_intl("hour_cycle", ron_string(value)?).await?
        }
        ["intl", "set-time-zone", zone] => set_intl("time_zone", ron_string(zone)?).await?,
        ["intl", "set-login-language", tag] => set_intl("login_language", ron_string(tag)?).await?,
        ["config", "show"] => {
            let c = connect_to_protocol::<fsettings::ConfigMarker>()?;
            let snap = c.watch().await?;
            println!("generation {}", snap.generation.unwrap_or(0));
            if let Some(b) = snap.config {
                println!("{}", read(&b)?);
            }
        }
        // No arguments is how the component itself runs when `explore`
        // resolves it: usage, quietly, and a clean exit.
        [] => println!("{USAGE}"),
        _ => bail!("{USAGE}"),
    }
    Ok(())
}

/// C13: `dark` / `light`, or the mode the provider says is active.
async fn mode_or_active(mode: Option<&str>) -> Result<bool, anyhow::Error> {
    match mode {
        Some("dark") => Ok(true),
        Some("light") => Ok(false),
        Some(other) => bail!("mode must be dark or light, not {other:?}"),
        None => {
            let t = connect_to_protocol::<fsettings::ThemeMarker>()?;
            let snap = t.watch().await?;
            Ok(snap.chrome.and_then(|c| c.is_dark).unwrap_or(true))
        }
    }
}

/// "19:30" as minutes after midnight.
fn minutes(time: &str) -> Result<u16, Error> {
    let (h, m) = time.split_once(':').context("a time is HH:MM")?;
    let (h, m): (u16, u16) = (h.parse()?, m.parse()?);
    if h > 23 || m > 59 {
        bail!("{time} is not a time of day");
    }
    Ok(h * 60 + m)
}
