// Copyright 2025 System76 <info@system76.com>
// SPDX-License-Identifier: MPL-2.0

//! Embedded icons for platforms which do not support icon themes yet.

/// Icon bundling is not enabled on unix platforms.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "fuchsia"))))]
pub fn get(icon_name: &str) -> Option<super::Data> {
    None
}

#[cfg(all(any(not(unix), target_os = "macos"), not(target_os = "fuchsia")))]
/// Get a bundled icon on non-unix platforms.
pub fn get(icon_name: &str) -> Option<super::Data> {
    ICONS
        .get(icon_name)
        .map(|bytes| super::Data::Svg(crate::iced::widget::svg::Handle::from_memory(*bytes)))
}

#[cfg(all(any(not(unix), target_os = "macos"), not(target_os = "fuchsia")))]
include!(concat!(env!("OUT_DIR"), "/bundled_icons.rs"));

// Camellia (Fuchsia): icons are shipped once by the `camellia_icons` package and
// routed in as a read-only `/icons` directory; read `<name>.svg` at runtime.
// We cache the resulting SVG handles inside a thread-safe map so that we avoid
// hot-path synchronous file reads on every view cycle.
// See //src/camellia/camellia_icons.
#[cfg(target_os = "fuchsia")]
use std::sync::{Mutex, OnceLock};
#[cfg(target_os = "fuchsia")]
use std::collections::HashMap;

#[cfg(target_os = "fuchsia")]
fn cache() -> &'static Mutex<HashMap<String, Option<super::Data>>> {
    static C: OnceLock<Mutex<HashMap<String, Option<super::Data>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(target_os = "fuchsia")]
pub fn get(icon_name: &str) -> Option<super::Data> {
    let mut guard = cache().lock().unwrap();
    if let Some(data) = guard.get(icon_name) {
        return data.clone();
    }
    let res = (|| {
        let bytes = std::fs::read(format!("/icons/{icon_name}.svg")).ok()?;
        Some(super::Data::Svg(
            crate::iced::widget::svg::Handle::from_memory(bytes),
        ))
    })();
    guard.insert(icon_name.to_string(), res.clone());
    res
}
