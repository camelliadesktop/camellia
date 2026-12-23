// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Settings > Input: pointer speed and window-dragging behaviour.

use cosmic::Element;
use cosmic::widget::settings;

use crate::page_common::{reset_row, row_item};
use crate::schema::{self, Page};
use crate::{App, Message};

pub fn view(app: &App) -> Element<'_, Message> {
    let mut col = settings::view_column(Vec::new());
    for section in schema::sections_for(Page::Input) {
        let mut s = settings::section().title(schema::section_title(section));
        for r in schema::rows_for(Page::Input).filter(|r| r.section == section) {
            s = s.add(row_item(app, r));
        }
        col = col.push(s);
    }
    col = col.push(reset_row(Page::Input));
    col.into()
}
