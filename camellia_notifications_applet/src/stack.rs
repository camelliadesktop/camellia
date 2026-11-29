// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The toast stack's pure half (E5 §4.2): which of the daemon's active
//! notifications are on screen, in which slot, and what one snapshot asks the
//! applet to do about it.
//!
//! The daemon's `WatchActive` is the single truth for *what exists*; this
//! module owns only *how it is shown*: the visible cap, slot order, card
//! height and the positioner arithmetic. No I/O, no toolkit, unit-tested on
//! the host.

/// A notification as the applet keeps it: the daemon's table, flattened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub id: u32,
    pub summary: String,
    pub body: String,
    pub app_name: String,
    pub app_icon: String,
    pub urgency: Urgency,
    /// `(key, label)`, in order. The `default` key is not drawn.
    pub actions: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

impl Notice {
    pub fn has_default_action(&self) -> bool {
        self.actions.iter().any(|(k, _)| k == DEFAULT_ACTION_KEY)
    }

    /// The actions drawn as buttons: everything but `default`, which the
    /// card's body press invokes.
    pub fn button_actions(&self) -> impl Iterator<Item = &(String, String)> {
        self.actions.iter().filter(|(k, _)| k != DEFAULT_ACTION_KEY)
    }
}

pub const DEFAULT_ACTION_KEY: &str = "default";

/// At most this many cards on screen; the rest wait in the daemon and open
/// as these thin out (design §4.2).
pub const MAX_VISIBLE: usize = 3;

/// Card geometry, in the applet's logical pixels.
pub const CARD_WIDTH: u32 = 380;
/// Between stacked cards.
pub const CARD_GAP: u32 = 12;

// The height model, row by row, matching `card.rs` (which uses these same
// constants for its explicit heights). A card is opened at a size before its
// content is laid out (the positioner needs one), so the view is written to
// fit this rather than the other way round:
//
//   padding
//   header row   -- app icon, app name, an extra-small close button (24)
//   summary      -- `text::heading`, one line
//   body         -- `text::body`, up to MAX_BODY_LINES
//   action row   -- standard buttons (32), if any non-default action
//   padding
//
// with `space_xxs` between rows and `space_s` around, plus a little slack
// so a font's real line height never clips the last row.
const CARD_PADDING: u32 = 12;
const ROW_GAP: u32 = 4;
const HEADER_HEIGHT: u32 = 24;
const SUMMARY_HEIGHT: u32 = 24;
const BODY_LINE_HEIGHT: u32 = 20;
const ACTION_ROW_HEIGHT: u32 = 32;
const SLACK: u32 = 6;
const MAX_BODY_LINES: u32 = 4;
/// Roughly how many body characters fit one line.
const BODY_CHARS_PER_LINE: usize = 48;

/// The card's height for this content.
pub fn card_height(n: &Notice) -> u32 {
    let body_lines = if n.body.trim().is_empty() {
        0
    } else {
        // Explicit newlines count, then wrapping.
        n.body
            .lines()
            .map(|l| (l.chars().count().max(1)).div_ceil(BODY_CHARS_PER_LINE) as u32)
            .sum::<u32>()
            .min(MAX_BODY_LINES)
    };
    let mut h = 2 * CARD_PADDING + HEADER_HEIGHT + ROW_GAP + SUMMARY_HEIGHT + SLACK;
    if body_lines > 0 {
        h += ROW_GAP + body_lines * BODY_LINE_HEIGHT;
    }
    if n.button_actions().next().is_some() {
        h += ROW_GAP + ACTION_ROW_HEIGHT;
    }
    h
}

/// The body text's line height, for the view.
pub const BODY_LINE_PX: u32 = BODY_LINE_HEIGHT;
/// The tallest a card may autosize to: the model's own maximum, which a
/// body longer than `MAX_BODY_LINES` is clipped to.
pub const MAX_CARD_HEIGHT_PX: u32 = 2 * CARD_PADDING
    + HEADER_HEIGHT
    + ROW_GAP
    + SUMMARY_HEIGHT
    + SLACK
    + ROW_GAP
    + MAX_BODY_LINES * BODY_LINE_HEIGHT
    + ROW_GAP
    + ACTION_ROW_HEIGHT;
/// Between rows, for the view.
pub const ROW_GAP_PX: u32 = ROW_GAP;
/// Around the card, for the view.
pub const CARD_PADDING_PX: u32 = CARD_PADDING;

/// A card on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub id: u32,
    /// Its slot from the top, 0 first.
    pub slot: usize,
    pub height: u32,
}

/// What one `WatchActive` snapshot asks for, given what is on screen.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Plan {
    /// Ids to close: on screen, no longer active.
    pub close: Vec<u32>,
    /// The **one** id to open next, if any. One per pass on purpose: a popup
    /// is claimed by *adjacency* (`popup::open` then `window::open`), so the
    /// applet opens one, waits for its window, and plans again.
    pub open: Option<u32>,
    /// Surviving cards whose slot moved, with the new slot.
    pub move_to: Vec<(u32, usize)>,
}

/// Plan against `active` (the daemon's order, newest first) for the cards
/// currently `shown`.
///
/// Rules: a shown card that is still active keeps its place; a slot frees when
/// a card closes; at most [`MAX_VISIBLE`] are shown; the next card to open is
/// the **newest** active one not yet shown -- so a burst shows its newest
/// three and the rest wait, and a card that arrived while the stack was full
/// opens when one leaves. Slots are then the shown cards in active order,
/// newest on top.
pub fn plan(active: &[u32], shown: &[Shown]) -> Plan {
    let mut plan = Plan::default();
    for s in shown {
        if !active.contains(&s.id) {
            plan.close.push(s.id);
        }
    }
    let surviving: Vec<&Shown> = shown.iter().filter(|s| active.contains(&s.id)).collect();
    if surviving.len() < MAX_VISIBLE {
        plan.open = active.iter().copied().find(|id| !surviving.iter().any(|s| s.id == *id));
    }
    // Slot order: active order restricted to what is (and stays) shown.
    let mut slot = 0;
    for id in active {
        if let Some(s) = surviving.iter().find(|s| s.id == *id) {
            if s.slot != slot {
                plan.move_to.push((s.id, slot));
            }
            slot += 1;
        }
    }
    plan
}

/// The vertical offset of `slot`, below the bar gap: the heights of every
/// card above it plus the gaps. `heights_above` is in slot order.
pub fn slot_offset(heights_above: &[u32]) -> u32 {
    heights_above.iter().map(|h| h + CARD_GAP).sum()
}

/// The slot each *surviving* shown card will have after `plan` is applied,
/// with its height -- what a reposition needs to compute every offset.
pub fn slots_after(active: &[u32], shown: &[Shown]) -> Vec<Shown> {
    let mut out = Vec::new();
    let mut slot = 0;
    for id in active {
        if let Some(s) = shown.iter().find(|s| s.id == *id) {
            out.push(Shown { id: s.id, slot, height: s.height });
            slot += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(body: &str, actions: &[(&str, &str)]) -> Notice {
        Notice {
            id: 1,
            summary: "s".into(),
            body: body.into(),
            app_name: String::new(),
            app_icon: String::new(),
            urgency: Urgency::Normal,
            actions: actions.iter().map(|(k, l)| (k.to_string(), l.to_string())).collect(),
        }
    }

    fn shown(pairs: &[(u32, usize)]) -> Vec<Shown> {
        pairs.iter().map(|(id, slot)| Shown { id: *id, slot: *slot, height: 80 }).collect()
    }

    #[test]
    fn height_grows_with_body_lines_and_an_action_row_and_is_capped() {
        let base = card_height(&n("", &[]));
        let one = card_height(&n("short", &[]));
        assert_eq!(one, base + ROW_GAP + BODY_LINE_HEIGHT);
        let two = card_height(&n(&"x".repeat(BODY_CHARS_PER_LINE + 1), &[]));
        let newline = card_height(&n("a\nb", &[]));
        let many = card_height(&n(&"x".repeat(BODY_CHARS_PER_LINE * 20), &[]));
        assert!(base <= one);
        assert_eq!(two, one + BODY_LINE_HEIGHT);
        assert_eq!(newline, two);
        assert_eq!(many, one + (MAX_BODY_LINES - 1) * BODY_LINE_HEIGHT);
        let with_actions = card_height(&n("short", &[("open", "Open")]));
        assert_eq!(with_actions, one + ROW_GAP + ACTION_ROW_HEIGHT);
        // The default action is a body press, not a button, so no row.
        assert_eq!(card_height(&n("short", &[("default", "Open")])), one);
    }

    #[test]
    fn default_is_not_a_button() {
        let x = n("", &[("default", "Open"), ("later", "Later")]);
        assert!(x.has_default_action());
        let buttons: Vec<_> = x.button_actions().map(|(k, _)| k.as_str()).collect();
        assert_eq!(buttons, vec!["later"]);
    }

    #[test]
    fn an_empty_screen_opens_the_newest_first() {
        let p = plan(&[5, 4, 3], &[]);
        assert_eq!(p, Plan { close: vec![], open: Some(5), move_to: vec![] });
    }

    #[test]
    fn one_open_per_pass_then_the_next() {
        let p = plan(&[5, 4, 3], &shown(&[(5, 0)]));
        assert_eq!(p.open, Some(4));
        assert!(p.close.is_empty() && p.move_to.is_empty());
        let p = plan(&[5, 4, 3], &shown(&[(5, 0), (4, 1)]));
        assert_eq!(p.open, Some(3));
    }

    #[test]
    fn a_full_stack_opens_nothing_and_a_departure_frees_a_slot() {
        let s = shown(&[(5, 0), (4, 1), (3, 2)]);
        assert_eq!(plan(&[6, 5, 4, 3], &s).open, None);
        // 4 expires: 6 (the newest waiting) opens, 3 moves up.
        let p = plan(&[6, 5, 3], &s);
        assert_eq!(p.close, vec![4]);
        assert_eq!(p.open, Some(6));
        assert_eq!(p.move_to, vec![(3, 1)]);
    }

    #[test]
    fn a_newer_arrival_goes_on_top_and_pushes_the_rest_down() {
        let s = shown(&[(5, 0), (4, 1)]);
        let p = plan(&[6, 5, 4], &s);
        assert_eq!(p.open, Some(6));
        // 6 is not shown yet, so nothing moves until it is.
        assert!(p.move_to.is_empty());
        let s = shown(&[(5, 0), (4, 1), (6, 0)]);
        let p = plan(&[6, 5, 4], &s);
        assert_eq!(p.open, None);
        assert_eq!(p.move_to, vec![(5, 1), (4, 2)]);
    }

    #[test]
    fn everything_gone_closes_everything() {
        let p = plan(&[], &shown(&[(5, 0), (4, 1)]));
        assert_eq!(p.close, vec![5, 4]);
        assert_eq!(p.open, None);
    }

    #[test]
    fn slots_after_and_offsets() {
        let s = vec![
            Shown { id: 5, slot: 0, height: 80 },
            Shown { id: 4, slot: 1, height: 100 },
            Shown { id: 3, slot: 2, height: 60 },
        ];
        let after = slots_after(&[6, 5, 3], &s);
        assert_eq!(after.iter().map(|s| (s.id, s.slot)).collect::<Vec<_>>(), vec![(5, 0), (3, 1)]);
        assert_eq!(slot_offset(&[]), 0);
        assert_eq!(slot_offset(&[80]), 80 + CARD_GAP);
        assert_eq!(slot_offset(&[80, 60]), 80 + 60 + 2 * CARD_GAP);
    }
}
