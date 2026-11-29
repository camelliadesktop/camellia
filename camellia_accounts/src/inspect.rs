// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! U8: what the logout audit reads (`root/session`): whether a user volume
//! is mounted, how many logouts there have been, and how many volume
//! shutdowns failed -- a failed shutdown is a volume that may still be
//! bound, and its keys with it (u8_logout_audit.md §2).

use fuchsia_inspect::{NumericProperty, Property, UintProperty};

pub struct SessionInspect {
    volume_mounted: UintProperty,
    logouts_total: UintProperty,
    volume_shutdown_failures_total: UintProperty,
    /// F7: `Session.Shutdown` requests that reached the device, and those
    /// it refused (each one a session ended for nothing).
    power_requests_total: UintProperty,
    power_failures_total: UintProperty,
    _node: fuchsia_inspect::Node,
}

impl SessionInspect {
    pub fn new(root: &fuchsia_inspect::Node) -> Self {
        let node = root.create_child("session");
        SessionInspect {
            volume_mounted: node.create_uint("volume_mounted", 0),
            logouts_total: node.create_uint("logouts_total", 0),
            volume_shutdown_failures_total: node.create_uint("volume_shutdown_failures_total", 0),
            power_requests_total: node.create_uint("power_requests_total", 0),
            power_failures_total: node.create_uint("power_failures_total", 0),
            _node: node,
        }
    }

    /// The session's volume was mounted (login) or locked (logout, stop).
    pub fn mounted(&self, mounted: bool) {
        self.volume_mounted.set(u64::from(mounted));
    }

    pub fn logged_out(&self) {
        self.logouts_total.add(1);
    }

    pub fn power_asked(&self) {
        self.power_requests_total.add(1);
    }

    pub fn power_failed(&self) {
        self.power_failures_total.add(1);
    }

    /// Any volume shut down: the session's, or one mounted for a moment to
    /// prove it opens (recovery, a first passphrase).
    pub fn shut_down(&self, ok: bool) {
        if !ok {
            self.volume_shutdown_failures_total.add(1);
        }
    }
}
