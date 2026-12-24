// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The launcher's slice of `camellia.settings.Config`: the `launcher`
//! section's look. The dock's `settings.rs` shape, one section.

use std::sync::{Mutex, OnceLock};

use futures::channel::mpsc;
use futures::{Stream, StreamExt};
use serde::Deserialize;

/// The category buttons in the widest language, Greek (about 615).
const MIN_WIDTH: u32 = 640;

#[derive(Clone, Debug, PartialEq)]
pub struct LauncherSettings {
    /// Logical pixels.
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    /// `None` is the theme's surface colour, opaque.
    pub background: Option<[f32; 4]>,
    pub border: Option<[f32; 4]>,
}

impl Default for LauncherSettings {
    fn default() -> Self {
        Self { width: 720.0, height: 520.0, radius: 16.0, background: None, border: None }
    }
}

#[derive(Deserialize, Default)]
struct Document {
    #[serde(default)]
    launcher: Section,
}

#[derive(Deserialize)]
struct Section {
    #[serde(default = "d_width")]
    width: u32,
    #[serde(default = "d_height")]
    height: u32,
    #[serde(default = "d_radius")]
    radius: u32,
    #[serde(default)]
    background: String,
    #[serde(default)]
    border: String,
}
fn d_width() -> u32 {
    720
}
fn d_height() -> u32 {
    520
}
fn d_radius() -> u32 {
    16
}
impl Default for Section {
    fn default() -> Self {
        Self {
            width: d_width(),
            height: d_height(),
            radius: d_radius(),
            background: String::new(),
            border: String::new(),
        }
    }
}

/// `#rrggbb` or `#rrggbbaa` to unit floats.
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

pub fn parse(document: &str) -> (LauncherSettings, Option<String>) {
    let parsed: Result<Document, _> = ron::Options::default()
        .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
        .from_str(document);
    match parsed {
        Ok(doc) => {
            let colour = |what: &str, text: &str| {
                if text.trim().is_empty() {
                    return None;
                }
                let c = parse_hex_colour(text);
                if c.is_none() {
                    log::warn!(
                        "E4: launcher.{what} {text:?} is not #rrggbb or #rrggbbaa; using the default"
                    );
                }
                c
            };
            (
                LauncherSettings {
                    width: doc.launcher.width.clamp(MIN_WIDTH, 2000) as f32,
                    height: doc.launcher.height.clamp(160, 2000) as f32,
                    radius: doc.launcher.radius.min(128) as f32,
                    background: colour("background", &doc.launcher.background),
                    border: colour("border", &doc.launcher.border),
                },
                None,
            )
        }
        Err(e) => (LauncherSettings::default(), Some(e.to_string())),
    }
}

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<LauncherSettings>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<LauncherSettings>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

fn outbox() -> &'static Mutex<Option<mpsc::UnboundedSender<LauncherSettings>>> {
    static TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<LauncherSettings>>>> = OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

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
        const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
        let mut backoff = std::time::Duration::from_millis(500);
        let mut connected_once = false;
        loop {
            let proxy = match connect_to_protocol::<fsettings::ConfigMarker>() {
                Ok(p) => p,
                Err(e) if !connected_once => {
                    log::warn!("E4: camellia.settings.Config is not routed ({e:?}); defaults");
                    return;
                }
                Err(e) => {
                    log::warn!("E4: Config reconnect failed ({e:?}); retrying");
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
                        let Some(buffer) = snapshot.config else { continue };
                        if buffer.size > MAX_CONFIG_BYTES {
                            log::warn!(
                                "E4: config of {} bytes exceeds {MAX_CONFIG_BYTES} limit",
                                buffer.size
                            );
                            continue;
                        }
                        let Ok(len) = usize::try_from(buffer.size) else { continue };
                        let mut bytes = vec![0u8; len];
                        if buffer.vmo.read(&mut bytes, 0).is_err() {
                            continue;
                        }
                        let Ok(text) = String::from_utf8(bytes) else { continue };
                        let (settings, err) = parse(&text);
                        if let Some(err) = err {
                            log::warn!("E4: configuration does not parse ({err}); defaults");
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
                            log::warn!("E4: Config is not routed ({e:?}); defaults");
                            return;
                        }
                        log::warn!("E4: the settings provider went away ({e:?}); reconnecting");
                        break;
                    }
                }
            }
            fuchsia_async::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
        }
    });
}

pub fn events() -> impl Stream<Item = LauncherSettings> {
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

    #[test]
    fn parses_the_section_and_defaults_the_rest() {
        let (s, err) = parse("(launcher: (width: 800, radius: 8, background: \"#10203040\"))");
        assert_eq!(err, None);
        assert_eq!((s.width, s.height, s.radius), (800.0, 520.0, 8.0));
        assert_eq!(s.background.map(|c| (c[3] * 255.0).round()), Some(64.0));
        assert_eq!(s.border, None);
        let (s, _) = parse("(launcher: (width: 480))");
        assert_eq!(s.width, 640.0, "the category buttons fit");
        let (s, _) = parse("(theme: ())");
        assert_eq!(s, LauncherSettings::default());
        let (_, err) = parse("garbage");
        assert!(err.is_some());
    }
}
