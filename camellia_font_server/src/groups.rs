// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! K7b: families as a font picker shows them. Pure: the grouping rule and
//! the script table; `store.rs` applies them to the index and coverage.

/// Scripts a picker names, in display order, each with code points that a
/// face must cover (all of them) to support it. Probes are common letters,
/// so a face with a token glyph or two does not qualify.
pub const SCRIPTS: &[(&str, &[u32])] = &[
    ("Latin", &[0x41, 0x7A, 0xE9]),
    ("Greek", &[0x391, 0x3A9, 0x3C9]),
    ("Cyrillic", &[0x416, 0x44F, 0x44B]),
    ("Armenian", &[0x531, 0x561]),
    ("Georgian", &[0x10D0, 0x10E5]),
    ("Hebrew", &[0x5D0, 0x5E9]),
    ("Arabic", &[0x627, 0x639, 0x645]),
    ("Devanagari", &[0x915, 0x928]),
    ("Bengali", &[0x995, 0x9A8]),
    ("Gujarati", &[0xA95, 0xAA8]),
    ("Tamil", &[0xB95, 0xBA8]),
    ("Telugu", &[0xC15, 0xC28]),
    ("Kannada", &[0xC95, 0xCA8]),
    ("Malayalam", &[0xD15, 0xD28]),
    ("Sinhala", &[0xD9A, 0xDB1]),
    ("Thai", &[0xE01, 0xE2A]),
    ("Lao", &[0xE81, 0xE99]),
    ("Khmer", &[0x1780, 0x1793]),
    ("Myanmar", &[0x1000, 0x1014]),
    ("Ethiopic", &[0x1200, 0x1230]),
    ("Chinese", &[0x4E2D, 0x6587]),
    ("Japanese", &[0x3042, 0x30A2]),
    ("Korean", &[0xD55C, 0xAE00]),
    ("Emoji", &[0x1F600]),
];

/// The scripts `covers` reports full coverage for, in [`SCRIPTS`] order.
pub fn scripts(covers: impl Fn(&[u32]) -> bool) -> Vec<&'static str> {
    SCRIPTS.iter().filter(|(_, probes)| covers(probes)).map(|(name, _)| *name).collect()
}

/// Folds `families` (in display order) into groups: each group is the
/// index of its head and the indices of its members, head first. A family
/// named as a member of an existing head joins it; every other family is a
/// group of one, at its own position.
pub fn plan(count: usize, groups: &[(usize, Vec<usize>)]) -> Vec<Vec<usize>> {
    let mut member_of = vec![None; count];
    for (head, members) in groups {
        for &m in members {
            if m != *head && member_of[m].is_none() {
                member_of[m] = Some(*head);
            }
        }
    }
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut slot: Vec<Option<usize>> = vec![None; count];
    for i in 0..count {
        match member_of[i] {
            // Heads that are themselves members of something are not
            // nested: a member joins the head named, which stays a head.
            Some(head) if member_of[head].is_none() => {
                if let Some(s) = slot[head] {
                    out[s].push(i);
                } else {
                    // The head comes later in the order; place it here.
                    slot[head] = Some(out.len());
                    out.push(vec![head, i]);
                }
            }
            _ if slot[i].is_some() => {}
            _ => {
                slot[i] = Some(out.len());
                out.push(vec![i]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn members_fold_into_their_head_and_the_rest_stay_alone_in_order() {
        // 0 Plex, 1 Roboto, 2 Plex Arabic, 3 Roboto Mono, 4 Plex JP
        let groups = plan(5, &[(0, vec![2, 4])]);
        assert_eq!(groups, vec![vec![0, 2, 4], vec![1], vec![3]]);
    }

    #[test]
    fn a_member_listed_before_its_head_places_the_group_there() {
        // 0 Noto Naskh Arabic UI (member), 1 Inter, 2 Noto Sans (head)
        let groups = plan(3, &[(2, vec![0])]);
        assert_eq!(groups, vec![vec![2, 0], vec![1]]);
    }

    #[test]
    fn groups_do_not_nest_and_a_family_joins_one_group() {
        // 1 is a member of 0 and of 2; 2 is a member of 0.
        let groups = plan(3, &[(0, vec![1, 2]), (2, vec![1])]);
        assert_eq!(groups, vec![vec![0, 1, 2]]);
    }

    #[test]
    fn scripts_are_reported_in_table_order_and_need_every_probe() {
        let latin_and_greek = |probes: &[u32]| probes.iter().all(|&c| c < 0x400);
        assert_eq!(scripts(latin_and_greek), ["Latin", "Greek"]);
        // A face with only one Cyrillic probe does not qualify.
        let one_cyrillic = |probes: &[u32]| probes.iter().all(|&c| c < 0x400 || c == 0x416);
        assert!(!scripts(one_cyrillic).contains(&"Cyrillic"));
    }
}
