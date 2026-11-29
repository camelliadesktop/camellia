// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The dock's slice of `camellia.settings.Config`: the `dock` section's
//! look. The window manager reads the same document for the dock's
//! *placement* (`position`, `autohide`, `margin`); the dock reads it for
//! its look (`icon_size`, `radius`, colours) and its orientation. One key,
//! two readers (design SS4). The favourites and the applications are the
//! **library** since E4 (`camellia_apps`), not this document.
//!
//! The pump is `camellia_bg`'s `start_config_pump` on the runtime's fasync
//! worker (`shell::run_on_worker`), because a libcosmic application's own
//! executor is tokio and cannot await a Zircon channel.

use std::sync::{Mutex, OnceLock};

use futures::channel::mpsc;
use futures::{Stream, StreamExt};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Position {
    #[default]
    Bottom,
    Left,
    Right,
}

impl Position {
    pub fn parse(value: &str) -> Option<Position> {
        match value.trim().to_ascii_lowercase().as_str() {
            "bottom" => Some(Position::Bottom),
            "left" => Some(Position::Left),
            "right" => Some(Position::Right),
            _ => None,
        }
    }

    pub fn is_horizontal(self) -> bool {
        self == Position::Bottom
    }
}

/// What the dock reads. Everything else in the document is ignored, as the
/// provider's contract allows.
#[derive(Clone, Debug, PartialEq)]
pub struct DockSettings {
    pub position: Position,
    /// Logical pixels.
    pub icon_size: u32,
    /// The pill's corner radius, logical pixels.
    pub radius: u32,
    /// The pill's fill colour as `[r, g, b, a]` in 0..=1; `None` is the
    /// theme's surface colour. Its alpha is `opacity`.
    pub background: Option<[f32; 4]>,
    /// 0 (transparent, the default) to 1.
    pub opacity: f32,
    /// The pill's one-pixel border; `None` is the theme's divider colour.
    pub border: Option<[f32; 4]>,
}

impl Default for DockSettings {
    fn default() -> Self {
        Self {
            position: Position::Bottom,
            icon_size: 48,
            radius: 20,
            background: None,
            opacity: 0.2,
            border: None,
        }
    }
}

/// `#rrggbb` or `#rrggbbaa` to unit floats; anything else is `None` (and a
/// warning at the call site), so a typo means the default rather than black.
pub fn parse_hex_colour(text: &str) -> Option<[f32; 4]> {
    let hex = text.trim().strip_prefix('#')?;
    if !hex.is_ascii() || (hex.len() != 6 && hex.len() != 8) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    let (r, g, b) = (byte(0)?, byte(2)?, byte(4)?);
    let a = if hex.len() == 8 { byte(6)? } else { 255 };
    Some([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0])
}

#[derive(Deserialize, Default)]
struct Document {
    #[serde(default)]
    dock: DockSection,
}

#[derive(Deserialize)]
struct DockSection {
    #[serde(default = "default_position")]
    position: String,
    #[serde(default = "default_icon_size")]
    icon_size: u32,
    #[serde(default = "default_radius")]
    radius: u32,
    #[serde(default)]
    background: String,
    #[serde(default = "default_opacity")]
    opacity: f32,
    #[serde(default)]
    border: String,
}

fn default_radius() -> u32 {
    20
}

/// The packaged `dock.opacity` (`defaults.ron`), for a document without it.
fn default_opacity() -> f32 {
    0.2
}

fn default_position() -> String {
    "bottom".into()
}
fn default_icon_size() -> u32 {
    48
}

impl Default for DockSection {
    fn default() -> Self {
        Self {
            position: default_position(),
            icon_size: default_icon_size(),
            radius: default_radius(),
            background: String::new(),
            opacity: default_opacity(),
            border: String::new(),
        }
    }
}

/// Parse the whole configuration document for the dock's slice. A document
/// that does not parse yields the defaults and the error; an unknown
/// position yields `Bottom` with a warning, matching the window manager.
pub fn parse(document: &str) -> (DockSettings, Option<String>) {
    let parsed: Result<Document, _> = ron::Options::default()
        .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
        .from_str(document);
    match parsed {
        Ok(doc) => {
            let position = match Position::parse(&doc.dock.position) {
                Some(p) => p,
                None => {
                    log::warn!(
                        "E3: dock.position {:?} is not bottom/left/right; using bottom",
                        doc.dock.position
                    );
                    Position::Bottom
                }
            };
            let colour = |what: &str, text: &str| -> Option<[f32; 4]> {
                if text.trim().is_empty() {
                    return None;
                }
                let c = parse_hex_colour(text);
                if c.is_none() {
                    log::warn!(
                        "E3: dock.{what} {text:?} is not #rrggbb or #rrggbbaa; using the default"
                    );
                }
                c
            };
            (
                DockSettings {
                    position,
                    icon_size: doc.dock.icon_size.clamp(16, 256),
                    radius: doc.dock.radius.min(256),
                    background: colour("background", &doc.dock.background),
                    opacity: doc.dock.opacity.clamp(0.0, 1.0),
                    border: colour("border", &doc.dock.border),
                },
                None,
            )
        }
        Err(e) => (DockSettings::default(), Some(e.to_string())),
    }
}

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<DockSettings>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<DockSettings>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

fn outbox() -> &'static Mutex<Option<mpsc::UnboundedSender<DockSettings>>> {
    static TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<DockSettings>>>> = OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

/// Start the `Config.Watch` pump on the worker. Idempotent.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let (tx, rx) = mpsc::unbounded();
    *inbox().lock().unwrap() = Some(rx);
    *outbox().lock().unwrap() = Some(tx);
    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| async {
        use fidl_camellia_settings as fsettings;
        use fuchsia_component::client::connect_to_protocol;
        let mut backoff = std::time::Duration::from_millis(500);
        let mut connected_once = false;
        loop {
            let proxy = match connect_to_protocol::<fsettings::ConfigMarker>() {
                Ok(p) => p,
                Err(e) if !connected_once => {
                    log::warn!("E3: camellia.settings.Config is not routed ({e:?}); an empty dock");
                    return;
                }
                Err(e) => {
                    log::warn!("E3: Config reconnect failed ({e:?}); retrying");
                    fuchsia_async::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                    continue;
                }
            };
            loop {
                match proxy.watch().await {
                    Ok(snapshot) => {
                        connected_once = true;
                        backoff = std::time::Duration::from_millis(500);
                        let text = match decode(snapshot) {
                            Ok(t) => t,
                            Err(e) => {
                                log::warn!("E3: a configuration snapshot could not be read ({e})");
                                continue;
                            }
                        };
                        let (settings, err) = parse(&text);
                        if let Some(err) = err {
                            log::warn!("E3: configuration does not parse ({err}); defaults");
                        }
                        let guard = outbox().lock().unwrap();
                        if let Some(tx) = guard.as_ref() {
                            if tx.unbounded_send(settings).is_err() {
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                            log::warn!(
                                "E3: Config is not routed ({e:?}); keeping the default dock"
                            );
                            return;
                        }
                        log::warn!("E3: the settings provider went away ({e:?}); reconnecting");
                        break;
                    }
                }
            }
            fuchsia_async::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
        }
    });
}

const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

fn decode(snapshot: fidl_camellia_settings::ConfigSnapshot) -> Result<String, String> {
    let buffer = snapshot.config.ok_or("snapshot carries no document")?;
    if buffer.size > MAX_CONFIG_BYTES {
        return Err(format!("config of {} bytes exceeds {MAX_CONFIG_BYTES} limit", buffer.size));
    }
    let len =
        usize::try_from(buffer.size).map_err(|_| format!("invalid config size {}", buffer.size))?;
    let mut bytes = vec![0u8; len];
    buffer.vmo.read(&mut bytes, 0).map_err(|e| format!("read config vmo: {e:?}"))?;
    String::from_utf8(bytes).map_err(|e| format!("config is not UTF-8: {e}"))
}

/// The settings as they arrive, for an iced `Subscription::run`. Borrows the
/// receiver on each poll rather than owning it (the runtime's
/// `shell::events` shape), so a recreated subscription does not lose the
/// queue. No `await` is held across the lock.
pub fn events() -> impl Stream<Item = DockSettings> {
    futures::stream::poll_fn(|cx| {
        let mut guard = match inbox().lock() {
            Ok(g) => g,
            Err(_) => return std::task::Poll::Ready(None),
        };
        match guard.as_mut() {
            Some(rx) => rx.poll_next_unpin(cx),
            None => std::task::Poll::Pending,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r##"(
        theme: (background_color: "#808080"),
        apps: [
            (name: "Gallery", icon: "applications-graphics", url: "fuchsia-pkg://fuchsia.com/g#meta/g.cm"),
            (name: "Hello", icon: "", url: "fuchsia-pkg://fuchsia.com/h#meta/h.cm"),
        ],
        dock: (
            enabled: true,
            position: "Left",
            autohide: "dodge",
            icon_size: 40,
            margin: 8,
            favorites: ["fuchsia-pkg://fuchsia.com/g#meta/g.cm"],
        ),
        keybindings: {},
    )"##;

    #[test]
    fn parses_its_own_slice_and_ignores_the_rest() {
        let (s, err) = parse(DOC);
        assert_eq!(err, None);
        assert_eq!(s.position, Position::Left);
        assert_eq!(s.icon_size, 40);
    }

    #[test]
    fn a_missing_section_is_the_defaults_and_garbage_reports() {
        let (s, err) = parse("(theme: (background_color: \"#000000\"))");
        assert_eq!(err, None);
        assert_eq!(s, DockSettings::default());
        let (s, err) = parse("not ron at all");
        assert!(err.is_some());
        assert_eq!(s, DockSettings::default());
    }

    #[test]
    fn an_unknown_position_falls_back_and_the_icon_size_is_clamped() {
        let (s, _) = parse("(dock: (position: \"top\", icon_size: 4))");
        assert_eq!(s.position, Position::Bottom);
        assert_eq!(s.icon_size, 16);
    }

    #[test]
    fn colours_parse_both_forms_and_a_typo_is_the_default() {
        assert_eq!(parse_hex_colour("#ff0000"), Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(parse_hex_colour("#00000080").map(|c| (c[3] * 255.0).round()), Some(128.0));
        assert_eq!(parse_hex_colour("ff0000"), None);
        assert_eq!(parse_hex_colour("#fff"), None);
        assert_eq!(parse_hex_colour("#gg0000"), None);
        let (s, _) =
            parse("(dock: (background: \"#10203040\", border: \"nope\", radius: 6, opacity: 1.5))");
        assert_eq!(s.background.map(|c| (c[3] * 255.0).round()), Some(64.0));
        assert_eq!(s.border, None);
        assert_eq!(s.radius, 6);
        assert_eq!(s.opacity, 1.0, "clamped");
        let (s, _) = parse("(dock: ())");
        assert_eq!(s.background, None, "empty is the theme's surface colour");
        assert_eq!(s.opacity, 0.2, "and the default is a light fill");
    }
}
