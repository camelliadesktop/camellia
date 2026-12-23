// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! U6: the machine-wide settings -- the display's. They come from the
//! machine's layer only, and only an admin changes them; everything else is
//! the logged-in account's own. One list, used by the settings service (which
//! enforces it) and by the Settings application (which shows these rows
//! read-only to a standard account), included there by path.

/// The display's keys: shown in Settings, read-only to a standard account.
/// Dotted paths into the configuration document.
// Read by the Settings application's tests and this file's; the services
// themselves need only the union.
#[cfg_attr(not(test), allow(dead_code))]
pub const DISPLAY_KEYS: &[&str] = &["scale.factor", "scale.content_mode", "display.corner_radius"];

/// G8a: the device's time zone and the login screen's language (the
/// language of every account that has not chosen its own). Settings rows in
/// G8b; read-only to a standard account.
#[cfg_attr(not(test), allow(dead_code))]
pub const INTL_KEYS: &[&str] = &["intl.time_zone", "intl.login_language"];

/// SEC1: what the window manager launches with privilege -- the shell
/// surfaces (into `#shell`: `WindowManager`, `Session`) and the greeter
/// (into `#greeter`: `camellia.accounts.Greeter`, every key typed behind
/// the curtain, and it outlives the account that launched it). In an
/// account's own layer they would let that account choose what runs with
/// that privilege, so they are the machine's alone. Never shown in Settings.
#[cfg_attr(not(test), allow(dead_code))]
pub const PRIVILEGED_KEYS: &[&str] = &["shell_surface", "greeter"];

/// Every key the machine's layer alone supplies: [`DISPLAY_KEYS`],
/// [`INTL_KEYS`] and [`PRIVILEGED_KEYS`].
pub const MACHINE_KEYS: &[&str] = &[
    "scale.factor",
    "scale.content_mode",
    "display.corner_radius",
    "intl.time_zone",
    "intl.login_language",
    "shell_surface",
    "greeter",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_keys_are_the_display_intl_and_privileged_keys() {
        let all: Vec<&str> =
            DISPLAY_KEYS.iter().chain(INTL_KEYS).chain(PRIVILEGED_KEYS).copied().collect();
        assert_eq!(MACHINE_KEYS, all.as_slice());
    }
}
