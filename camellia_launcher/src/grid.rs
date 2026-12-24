// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! E4b: where everything in the launcher's grid is, and where an arrow key
//! goes (documentation/e4b_launcher_grid.md). Pure: apps are numbered in
//! reading order, across the sections.

/// Logical pixels.
pub const TILE_W: f32 = 112.0;
pub const TILE_H: f32 = 124.0;
pub const HEADING_H: f32 = 32.0;
/// An empty category's one line.
pub const EMPTY_H: f32 = 32.0;

/// One heading and the apps under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Section {
    pub heading: bool,
    pub apps: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Left,
    Right,
    Up,
    Down,
}

/// One row of tiles.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    first: usize,
    len: usize,
    /// What a view that shows this row whole must contain: the row, and its
    /// category's heading above the first one.
    top: f32,
    bottom: f32,
}

/// How many tiles fit across `width`.
pub fn columns(width: f32) -> usize {
    ((width / TILE_W) as usize).max(1)
}

fn rows(sections: &[Section], columns: usize) -> Vec<Row> {
    let columns = columns.max(1);
    let mut rows = Vec::new();
    let (mut first, mut y) = (0, 0.0);
    for section in sections {
        let mut top = y;
        if section.heading {
            y += HEADING_H;
        }
        if section.apps == 0 {
            y += EMPTY_H;
        }
        let end = first + section.apps;
        while first < end {
            let len = columns.min(end - first);
            y += TILE_H;
            rows.push(Row { first, len, top, bottom: y });
            first += len;
            top = y;
        }
    }
    rows
}

/// Where an arrow key takes the selection. It stops at the ends.
pub fn step(sections: &[Section], columns: usize, selected: usize, to: Move) -> usize {
    let rows = rows(sections, columns);
    let Some(last) = rows.last().map(|r| r.first + r.len - 1) else { return 0 };
    let selected = selected.min(last);
    let at = rows.iter().rposition(|r| r.first <= selected).unwrap_or(0);
    let column = selected - rows[at].first;
    let in_row = |row: Option<&Row>| row.map_or(selected, |r| r.first + column.min(r.len - 1));
    match to {
        Move::Left => selected.saturating_sub(1),
        Move::Right => (selected + 1).min(last),
        Move::Up => in_row(at.checked_sub(1).and_then(|i| rows.get(i))),
        Move::Down => in_row(rows.get(at + 1)),
    }
}

/// How far down a view `height` tall, now at `offset`, must be to show the
/// selected tile: as little as does it. `None`: it shows already.
pub fn reveal(
    sections: &[Section],
    columns: usize,
    selected: usize,
    offset: f32,
    height: f32,
) -> Option<f32> {
    let rows = rows(sections, columns);
    let row = rows.iter().rfind(|r| r.first <= selected)?;
    let to = if row.top < offset {
        row.top
    } else if row.bottom > offset + height {
        // A view too short for both shows the tile's top, not its end.
        (row.bottom - height).min(row.bottom - TILE_H)
    } else {
        return None;
    };
    Some(to.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(apps: &[usize]) -> Vec<Section> {
        apps.iter().map(|&apps| Section { heading: true, apps }).collect()
    }

    #[test]
    fn the_width_decides_the_columns() {
        assert_eq!(columns(6.0 * TILE_W), 6);
        assert_eq!(columns(6.0 * TILE_W - 1.0), 5);
        assert_eq!(columns(10.0), 1);
    }

    #[test]
    fn left_and_right_go_in_reading_order_and_stop_at_the_ends() {
        let s = of(&[2, 0, 1]);
        assert_eq!(step(&s, 6, 0, Move::Left), 0);
        assert_eq!(step(&s, 6, 1, Move::Right), 2);
        assert_eq!(step(&s, 6, 2, Move::Left), 1);
        assert_eq!(step(&s, 6, 2, Move::Right), 2);
    }

    #[test]
    fn up_and_down_keep_the_column_across_short_rows_and_empty_categories() {
        // 0 1 2 / 3 4 / (none) / 5
        let s = of(&[5, 0, 1]);
        assert_eq!(step(&s, 3, 1, Move::Down), 4);
        assert_eq!(step(&s, 3, 2, Move::Down), 4);
        assert_eq!(step(&s, 3, 4, Move::Down), 5);
        assert_eq!(step(&s, 3, 5, Move::Down), 5);
        assert_eq!(step(&s, 3, 5, Move::Up), 3);
        assert_eq!(step(&s, 3, 1, Move::Up), 1);
    }

    #[test]
    fn nothing_to_select_and_a_stale_selection_are_safe() {
        for to in [Move::Left, Move::Right, Move::Up, Move::Down] {
            assert_eq!(step(&of(&[0, 0]), 6, 3, to), 0);
            assert!(step(&of(&[2]), 6, 9, to) <= 1);
        }
        assert_eq!(reveal(&of(&[0]), 6, 0, 0.0, 100.0), None);
    }

    #[test]
    fn the_view_moves_only_as_far_as_the_selection_needs() {
        let s = of(&[1, 1, 1]);
        let section = HEADING_H + TILE_H;
        let height = 2.0 * section;
        assert_eq!(reveal(&s, 6, 1, 0.0, height), None);
        assert_eq!(reveal(&s, 6, 2, 0.0, height), Some(section));
        // Going back up shows the heading as well.
        assert_eq!(reveal(&s, 6, 0, section, height), Some(0.0));
        // The last row of a long category does not ask for its heading.
        let long = of(&[12]);
        assert_eq!(reveal(&long, 6, 6, HEADING_H + TILE_H, TILE_H), None);
    }

    #[test]
    fn every_app_is_reachable_and_shown_by_the_down_and_right_keys() {
        let s = of(&[7, 0, 3, 13]);
        let (mut at, mut offset) = (0, 0.0);
        for next in 1..23 {
            at = step(&s, 6, at, Move::Right);
            assert_eq!(at, next);
            offset = reveal(&s, 6, at, offset, 300.0).unwrap_or(offset);
            assert_eq!(reveal(&s, 6, at, offset, 300.0), None, "app {at} is not shown");
        }
    }
}
