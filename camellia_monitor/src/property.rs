// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Reading numbers and strings out of an Inspect hierarchy, whatever integer
//! type the publisher chose (a counter may arrive as `Int` or `Uint`).

use diagnostics_hierarchy::{DiagnosticsHierarchy, Property};

/// The property at `path` (nodes, then the property's name) below `node`.
fn at<'a>(node: &'a DiagnosticsHierarchy, path: &[&str]) -> Option<&'a Property> {
    // `get_property_by_path` indexes `path.len() - 1`.
    if path.is_empty() { None } else { node.get_property_by_path(path) }
}

/// A non-negative integer property at `path` below `node`.
pub fn uint_at(node: &DiagnosticsHierarchy, path: &[&str]) -> Option<u64> {
    match at(node, path)? {
        Property::Uint(_, v) => Some(*v),
        Property::Int(_, v) => u64::try_from(*v).ok(),
        _ => None,
    }
}

/// A string property at `path` below `node`.
pub fn string_at<'a>(node: &'a DiagnosticsHierarchy, path: &[&str]) -> Option<&'a str> {
    at(node, path)?.string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use diagnostics_hierarchy::hierarchy;

    #[test]
    fn integers_of_either_sign_and_strings() {
        let h = hierarchy! {
            root: {
                a: { u: 3u64, i: 4i64, neg: -1i64, s: "x" },
            }
        };
        assert_eq!(uint_at(&h, &["a", "u"]), Some(3));
        assert_eq!(uint_at(&h, &["a", "i"]), Some(4));
        assert_eq!(uint_at(&h, &["a", "neg"]), None);
        assert_eq!(uint_at(&h, &["a", "s"]), None);
        assert_eq!(uint_at(&h, &["a", "missing"]), None);
        assert_eq!(string_at(&h, &["a", "s"]), Some("x"));
        assert_eq!(string_at(&h, &["a", "u"]), None);
        assert_eq!(uint_at(&h, &[]), None);
    }
}
