// Copyright 2022 System76 <info@system76.com>
// SPDX-License-Identifier: MPL-2.0

//! Select preferred fonts.

pub use iced::Font;
use iced_core::font::Weight;

#[inline]
pub fn default() -> Font {
    Font::from(crate::config::interface_font())
}

/// The weight a widget's regular text takes.
///
/// Upstream hard-codes `Weight::Normal` in the button builders, so a button's
/// label stays at 400 whatever the interface font's own weight is. On
/// Fuchsia (Camellia C24) it is the interface font's configured weight, so one
/// setting governs all regular text; elsewhere it is upstream's `Normal`.
#[inline]
pub fn regular_weight() -> Weight {
    #[cfg(target_os = "fuchsia")]
    {
        default().weight
    }
    #[cfg(not(target_os = "fuchsia"))]
    {
        Weight::Normal
    }
}

#[inline]
pub fn light() -> Font {
    Font {
        weight: Weight::Light,
        ..default()
    }
}

#[inline]
pub fn semibold() -> Font {
    Font {
        weight: Weight::Semibold,
        ..default()
    }
}

#[inline]
pub fn bold() -> Font {
    Font {
        weight: Weight::Bold,
        ..default()
    }
}

#[inline]
pub fn mono() -> Font {
    Font::from(crate::config::monospace_font())
}
