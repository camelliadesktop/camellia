// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P7c: component manifests for routing tests, parsed with `serde_json5`
//! rather than matched as strings (p7c_review_fixes.md §5). Privilege in
//! Camellia is a fact of the component graph; these tests hold the graph to
//! it, so they must read the graph as component_manager will.

use serde_json::Value;

/// The capability kinds a declaration can name.
const KINDS: &[&str] =
    &["protocol", "directory", "storage", "service", "resolver", "runner", "dictionary"];

/// One `offer`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// `protocol`, `directory`, ...
    pub kind: String,
    /// The capability names, as declared at the source.
    pub names: Vec<String>,
    pub from: String,
    pub to: Vec<String>,
    /// `as`: the name the target sees.
    pub renamed: Option<String>,
    pub dependency: Option<String>,
    pub availability: Option<String>,
}

/// One `use`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    pub kind: String,
    pub names: Vec<String>,
    pub availability: Option<String>,
}

/// A parsed manifest.
pub struct Manifest {
    value: Value,
}

fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
        _ => Vec::new(),
    }
}

fn kind_and_names(entry: &Value) -> Option<(String, Vec<String>)> {
    KINDS.iter().find_map(|k| entry.get(*k).map(|v| (k.to_string(), strings(v))))
}

fn field(entry: &Value, key: &str) -> Option<String> {
    entry.get(key).and_then(Value::as_str).map(String::from)
}

impl Manifest {
    /// Parses `text`; panics with the reason (a test input).
    pub fn parse(text: &str) -> Manifest {
        Manifest {
            value: serde_json5::from_str(text).unwrap_or_else(|e| panic!("not a manifest: {e}")),
        }
    }

    fn list(&self, key: &str) -> Vec<&Value> {
        self.value
            .get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default()
    }

    /// Every offer.
    pub fn offers(&self) -> Vec<Offer> {
        self.list("offer")
            .into_iter()
            .filter_map(|o| {
                let (kind, names) = kind_and_names(o)?;
                Some(Offer {
                    kind,
                    names,
                    from: field(o, "from").unwrap_or_default(),
                    to: o.get("to").map(strings).unwrap_or_default(),
                    renamed: field(o, "as"),
                    dependency: field(o, "dependency"),
                    availability: field(o, "availability"),
                })
            })
            .collect()
    }

    /// The offers that carry capability `name`.
    pub fn offers_of(&self, name: &str) -> Vec<Offer> {
        self.offers().into_iter().filter(|o| o.names.iter().any(|n| n == name)).collect()
    }

    /// Every target `name` is offered to.
    pub fn targets_of(&self, name: &str) -> Vec<String> {
        let mut t: Vec<String> = self.offers_of(name).into_iter().flat_map(|o| o.to).collect();
        t.sort();
        t.dedup();
        t
    }

    /// The capability names offered to `target`, from any source.
    pub fn offered_to(&self, target: &str) -> Vec<String> {
        let mut n: Vec<String> = self
            .offers()
            .into_iter()
            .filter(|o| o.to.iter().any(|t| t == target))
            .flat_map(|o| o.names)
            .collect();
        n.sort();
        n.dedup();
        n
    }

    /// Every use.
    pub fn uses(&self) -> Vec<Use> {
        self.list("use")
            .into_iter()
            .filter_map(|u| {
                let (kind, names) = kind_and_names(u)?;
                Some(Use { kind, names, availability: field(u, "availability") })
            })
            .collect()
    }

    /// The use of capability `name`, if any.
    pub fn use_of(&self, name: &str) -> Option<Use> {
        self.uses().into_iter().find(|u| u.names.iter().any(|n| n == name))
    }

    fn named_in(&self, key: &str, name: &str) -> bool {
        self.list(key)
            .into_iter()
            .filter_map(kind_and_names)
            .any(|(_, names)| names.iter().any(|n| n == name))
    }

    /// Declared under `capabilities`.
    pub fn declares(&self, name: &str) -> bool {
        self.named_in("capabilities", name)
    }

    /// Exposed (from anywhere).
    pub fn exposes(&self, name: &str) -> bool {
        self.named_in("expose", name)
    }

    /// The collections it declares, by name, with their declarations.
    pub fn collection(&self, name: &str) -> Option<&Value> {
        self.list("collections")
            .into_iter()
            .find(|c| c.get("name").and_then(Value::as_str) == Some(name))
    }

    /// Every collection's name.
    pub fn collections(&self) -> Vec<String> {
        self.list("collections").into_iter().filter_map(|c| field(c, "name")).collect()
    }

    /// F0: every static child, as `(name, url)`.
    pub fn children(&self) -> Vec<(String, String)> {
        self.list("children")
            .into_iter()
            .filter_map(|c| Some((field(c, "name")?, field(c, "url")?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn children_are_named_with_their_urls() {
        let m = Manifest::parse(
            r#"{ children: [ { name: "clock", url: "fuchsia-pkg://x/clock#meta/c.cm", startup: "lazy" } ] }"#,
        );
        assert_eq!(
            m.children(),
            [("clock".to_string(), "fuchsia-pkg://x/clock#meta/c.cm".to_string())]
        );
        assert!(Manifest::parse("{}").children().is_empty());
    }

    const SAMPLE: &str = r##"
        // A comment, as CML has them.
        {
            collections: [ { name: "apps", allowed_offers: "static_and_dynamic" } ],
            capabilities: [ { protocol: [ "a.A", "a.B" ] } ],
            use: [ { protocol: "x.X", availability: "optional" }, { directory: "d", path: "/d" } ],
            offer: [
                { protocol: [ "a.A", "a.B" ], from: "self", to: [ "#one", "#two" ] },
                { protocol: "u.U", from: "#svc", as: "u.V", to: "#one", dependency: "weak" },
            ],
            expose: [ { protocol: "a.A", from: "self" } ],
        }
    "##;

    #[test]
    fn reads_offers_uses_and_declarations() {
        let m = Manifest::parse(SAMPLE);
        assert_eq!(m.targets_of("a.B"), ["#one", "#two"]);
        assert_eq!(m.offered_to("#one"), ["a.A", "a.B", "u.U"]);
        let u = &m.offers_of("u.U")[0];
        assert_eq!(
            (u.renamed.as_deref(), u.dependency.as_deref(), u.from.as_str()),
            (Some("u.V"), Some("weak"), "#svc")
        );
        assert_eq!(m.use_of("x.X").unwrap().availability.as_deref(), Some("optional"));
        assert_eq!(m.use_of("d").unwrap().kind, "directory");
        assert!(m.declares("a.B") && m.exposes("a.A") && !m.exposes("a.B"));
        assert_eq!(m.collections(), ["apps"]);
        assert_eq!(m.collection("apps").unwrap()["allowed_offers"], "static_and_dynamic");
        assert!(m.offers_of("nope").is_empty());
    }
}
