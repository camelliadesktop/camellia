// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! BR1: what the browser shows, under `root/browser`, for the scripted
//! scenario (`ffx inspect show <app>`): the page's URL and title, whether it
//! has loaded, whether it has the keyboard, and how many keys it was given.

use fuchsia_inspect::{
    BoolProperty, DoubleProperty, NumericProperty, Property, StringProperty, UintProperty,
};
use std::sync::OnceLock;

struct Node {
    _node: fuchsia_inspect::Node,
    url: StringProperty,
    title: StringProperty,
    loaded: BoolProperty,
    page_keyboard: BoolProperty,
    keys_to_page: UintProperty,
    notice: StringProperty,
    page_scale: DoubleProperty,
    page_covered: BoolProperty,
    security: StringProperty,
    profile: StringProperty,
    address_chars: UintProperty,
    address_shows_title: UintProperty,
    vulkan: StringProperty,
}

static NODE: OnceLock<Node> = OnceLock::new();

fn node() -> &'static Node {
    NODE.get_or_init(|| {
        let node = fuchsia_inspect::component::inspector().root().create_child("browser");
        Node {
            url: node.create_string("url", ""),
            title: node.create_string("title", ""),
            loaded: node.create_bool("loaded", false),
            page_keyboard: node.create_bool("page_keyboard", false),
            keys_to_page: node.create_uint("keys_to_page_total", 0),
            notice: node.create_string("notice", ""),
            page_scale: node.create_double("page_scale", 0.0),
            page_covered: node.create_bool("page_covered", false),
            security: node.create_string("security", ""),
            profile: node.create_string("profile", ""),
            address_chars: node.create_uint("address_chars", 0),
            address_shows_title: node.create_uint("address_shows_title", 0),
            vulkan: node.create_string("vulkan", ""),
            _node: node,
        }
    })
}

/// Publish the node at start, so a reader never sees it missing.
pub fn init() {
    let _ = node();
}

pub fn url(v: &str) {
    node().url.set(v);
}

pub fn title(v: &str) {
    node().title.set(v);
}

pub fn loaded(v: bool) {
    node().loaded.set(v);
}

pub fn page_keyboard(v: bool) {
    node().page_keyboard.set(v);
}

pub fn notice(v: &str) {
    node().notice.set(v);
}

pub fn page_scale(v: f32) {
    node().page_scale.set(v as f64);
}

/// BR2: a menu the toolbar drew is over the page and takes its clicks.
pub fn page_covered(v: bool) {
    node().page_covered.set(v);
}

/// BR3: the address bar's connection badge: `secure`, `not_secure`, `neutral`.
pub fn security(v: crate::address::Security) {
    node().security.set(match v {
        crate::address::Security::Secure => "secure",
        crate::address::Security::NotSecure => "not_secure",
        crate::address::Security::Neutral => "neutral",
    });
}

/// BR3: the profile the engine was given: `kept`, `cleared` (removed at
/// this start, as asked), or `none` (no storage: forgotten at exit).
pub fn profile(v: &str) {
    node().profile.set(v);
}

/// The length of the address field's text, not the text: what was typed
/// there is the user's (a search), and tests need only see it change.
pub fn address_chars(v: usize) {
    node().address_chars.set(v as u64);
}

/// BR9: the address bar shows the page's title (1), not the address (0).
pub fn address_shows_title(v: bool) {
    node().address_shows_title.set(v as u64);
}

/// BR5: how the engine draws the page: `on` (Vulkan), `off (<why>)`.
pub fn vulkan(v: &str) {
    node().vulkan.set(v);
}

pub fn key_to_page() {
    node().keys_to_page.add(1);
}
