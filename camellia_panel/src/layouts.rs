// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A12b: the keyboard-layout indicator's model: what it shows, and the rows
//! of the list it opens.

use crate::menu::{PADDING, ROW_H, ROW_SPACING};

/// The keyboard layouts, as `WindowManager.WatchLayout` reports them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layouts {
    /// The active layout's xkb name (`"gr"`) and its label (`"GR"`).
    pub active: String,
    pub label: String,
    /// The installed layouts, in the order `Mod+Shift+Space` cycles them.
    pub order: Vec<String>,
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub title: String,
    pub active: bool,
}

impl Layouts {
    pub fn rows(&self) -> Vec<Row> {
        self.order
            .iter()
            .map(|name| Row {
                title: camellia_layouts::title(name).unwrap_or_else(|| name.to_uppercase()),
                active: *name == self.active,
                name: name.clone(),
            })
            .collect()
    }

    /// The height the list opens at; `autosize` measures the rest.
    pub fn height(&self) -> u32 {
        let n = self.order.len() as u32;
        n * ROW_H + n.saturating_sub(1) * ROW_SPACING + 2 * PADDING
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layouts(active: &str, order: &[&str]) -> Layouts {
        Layouts {
            active: active.into(),
            label: active.to_uppercase(),
            order: order.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn the_list_is_the_installed_order_with_the_active_one_marked() {
        let rows = layouts("gr", &["us", "gr", "ch"]).rows();
        let shown: Vec<_> =
            rows.iter().map(|r| (r.name.as_str(), r.title.as_str(), r.active)).collect();
        assert_eq!(
            shown,
            [
                ("us", "English (US)", false),
                ("gr", "Greek", true),
                ("ch", "German (Switzerland)", false)
            ]
        );
    }

    /// A layout this build has no name for still has a row to press.
    #[test]
    fn an_unknown_layout_shows_its_code() {
        assert_eq!(layouts("us", &["xx"]).rows()[0].title, "XX");
    }

    #[test]
    fn the_height_counts_rows_spacing_and_padding() {
        assert_eq!(layouts("us", &["us"]).height(), ROW_H + 2 * PADDING);
        assert_eq!(
            layouts("us", &["us", "gr", "de"]).height(),
            3 * ROW_H + 2 * ROW_SPACING + 2 * PADDING
        );
    }
}
