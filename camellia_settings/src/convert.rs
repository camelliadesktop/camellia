// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The theme model to and from `camellia.settings` FIDL types. Pure.

use crate::theme;
use fidl_camellia_settings as fsettings;

pub(crate) fn to_fidl_fonts(f: &theme::Fonts) -> fsettings::Fonts {
    let choice = |c: &theme::FontChoice| fsettings::FontChoice {
        family: c.family.clone(),
        weight: c.weight,
    };
    fsettings::Fonts {
        interface: f.interface.as_ref().map(choice),
        monospace: f.monospace.as_ref().map(choice),
        starred: Some(f.starred.clone()),
        hinting: Some(f.hinting),
        stem_darkening: Some(f.stem_darkening),
        ..Default::default()
    }
}

pub(crate) fn from_fidl_fonts(f: fsettings::Fonts) -> theme::Fonts {
    let choice =
        |c: fsettings::FontChoice| theme::FontChoice { family: c.family, weight: c.weight };
    theme::Fonts {
        interface: f.interface.map(choice),
        monospace: f.monospace.map(choice),
        starred: f.starred.unwrap_or_default(),
        hinting: f.hinting.unwrap_or(theme::DEFAULT_HINTING),
        stem_darkening: f.stem_darkening.unwrap_or(theme::DEFAULT_STEM_DARKENING),
    }
}

pub(crate) fn to_fidl_color(c: &theme::Color) -> fsettings::Color {
    fsettings::Color { r: c.r, g: c.g, b: c.b, a: c.a }
}

pub(crate) fn to_fidl_shadow(s: &theme::Shadow) -> fsettings::Shadow {
    fsettings::Shadow {
        margin: Some(s.margin),
        offset_y: Some(s.offset_y),
        opacity_focused: Some(s.opacity_focused),
        opacity_unfocused: Some(s.opacity_unfocused),
        color: Some(to_fidl_color(&s.color)),
        ..Default::default()
    }
}

pub(crate) fn from_fidl_shadow(s: fsettings::Shadow) -> theme::Shadow {
    let d = theme::Shadow::default();
    theme::Shadow {
        margin: s.margin.unwrap_or(d.margin),
        offset_y: s.offset_y.unwrap_or(d.offset_y),
        opacity_focused: s.opacity_focused.unwrap_or(d.opacity_focused),
        opacity_unfocused: s.opacity_unfocused.unwrap_or(d.opacity_unfocused),
        color: s.color.map(|c| theme::Color { r: c.r, g: c.g, b: c.b, a: c.a }).unwrap_or(d.color),
    }
}

pub(crate) fn to_fidl_chrome(c: &theme::Chrome) -> fsettings::Chrome {
    fsettings::Chrome {
        is_dark: Some(c.is_dark),
        accent: Some(to_fidl_color(&c.accent)),
        ring_focused: Some(to_fidl_color(&c.ring_focused)),
        ring_muted: Some(to_fidl_color(&c.ring_muted)),
        ring_width: Some(c.ring_width),
        header_bg: Some(to_fidl_color(&c.header_bg)),
        header_on: Some(to_fidl_color(&c.header_on)),
        desktop_bg: Some(to_fidl_color(&c.desktop_bg)),
        window_radius: Some(c.window_radius),
        popup_radius: Some(c.popup_radius),
        gaps_outer: Some(c.gaps_outer),
        gaps_inner: Some(c.gaps_inner),
        shadow: Some(to_fidl_shadow(&c.shadow)),
        bar_menu_gap: Some(c.bar_menu_gap),
        control_hover: Some(to_fidl_color(&c.control_hover)),
        control_radius: Some(c.control_radius),
        unfocused_text: Some(to_fidl_color(&c.unfocused_text)),
        control_spacing: Some(c.control_spacing),
        ..Default::default()
    }
}

pub(crate) fn to_fidl_schedule(s: &theme::Schedule) -> fsettings::ModeSchedule {
    fsettings::ModeSchedule { own_times: s.own_times, light: s.light, dark: s.dark }
}

pub(crate) fn from_fidl_schedule(s: &fsettings::ModeSchedule) -> theme::Schedule {
    theme::Schedule { own_times: s.own_times, light: s.light, dark: s.dark }
}
