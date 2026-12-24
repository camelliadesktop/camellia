// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G3 -- the settings store: compiled-in defaults under user overrides.
//!
//! The provider never interprets a document. It holds two RON values -- the
//! defaults it was built with and the overrides it has been given -- and
//! publishes their **deep merge**: every key in the overrides replaces the
//! same key in the defaults, recursively through structs, and everything else
//! is the default. That one rule is what makes a new packaged default reach a
//! device that already has settings (the `/data` copy trap every earlier task
//! paid for: a file copied once and never re-synced), and what lets a key
//! nobody set never shadow one.
//!
//! Pure: no FIDL, no filesystem. The persistence is the overrides document as
//! text, and the caller decides where it lives.

use ron::Value;
use std::collections::BTreeMap;

/// Why a fragment was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum FragmentError {
    /// Not a RON document at all.
    Parse(String),
    /// A document whose top level is not a struct or map cannot be merged
    /// over the defaults (there is nothing to merge *into*).
    NotAStruct,
}

/// A RON value that is a struct-like mapping of field name to value.
///
/// `ron` parses `(a: 1)` and `{ "a": 1 }` differently -- the former is
/// `Value::Map` with string keys in `ron 0.8+` -- so this normalises both to
/// one shape that the merge can walk.
fn as_fields(value: &Value) -> Option<BTreeMap<String, Value>> {
    match value {
        Value::Map(map) => {
            let mut out = BTreeMap::new();
            for (k, v) in map.iter() {
                let key = match k {
                    Value::String(s) => s.clone(),
                    other => ron::to_string(other).ok()?,
                };
                out.insert(key, v.clone());
            }
            Some(out)
        }
        _ => None,
    }
}

fn from_fields(fields: BTreeMap<String, Value>) -> Value {
    let mut map = ron::Map::new();
    for (k, v) in fields {
        map.insert(Value::String(k), v);
    }
    Value::Map(map)
}

/// Deep-merge `over` onto `base`: structs merge field by field, everything
/// else (scalars, sequences, options) is replaced wholesale.
///
/// Sequences replace rather than merge on purpose. `shell_surface` is a list
/// whose *order* is placement order (E1); an element-wise merge would let an
/// override that removes the second surface leave it in place.
pub fn merge(base: &Value, over: &Value) -> Value {
    match (as_fields(base), as_fields(over)) {
        (Some(mut b), Some(o)) => {
            for (k, v) in o {
                let merged = match b.get(&k) {
                    Some(existing) => merge(existing, &v),
                    None => v,
                };
                b.insert(k, merged);
            }
            from_fields(b)
        }
        _ => over.clone(),
    }
}

/// Take the value at a dotted `path` out of `value`, pruning any struct the
/// removal leaves empty. `None` when the path is absent.
fn take_path(value: &mut Value, path: &[&str]) -> Option<Value> {
    let (first, rest) = path.split_first()?;
    let mut fields = as_fields(value)?;
    let taken = if rest.is_empty() {
        fields.remove(*first)?
    } else {
        let child = fields.get_mut(*first)?;
        let taken = take_path(child, rest)?;
        if as_fields(child).is_some_and(|f| f.is_empty()) {
            fields.remove(*first);
        }
        taken
    };
    *value = from_fields(fields);
    Some(taken)
}

/// Put `taken` at a dotted `path` in `value`, making structs on the way.
fn put_path(value: &mut Value, path: &[&str], taken: Value) {
    let Some((first, rest)) = path.split_first() else { return };
    let mut fields = as_fields(value).unwrap_or_default();
    if rest.is_empty() {
        fields.insert(first.to_string(), taken);
    } else {
        let mut child = fields.remove(*first).unwrap_or_else(empty_struct);
        put_path(&mut child, rest, taken);
        fields.insert(first.to_string(), child);
    }
    *value = from_fields(fields);
}

/// C25: `panel.opacity` was once a number or `"auto"`; a layer saved with the
/// word goes back to the default, a number, so every reader sees the same.
fn drop_retired(layer: &mut Value) {
    const PATH: [&str; 2] = ["panel", "opacity"];
    let word = as_fields(layer)
        .and_then(|f| as_fields(f.get(PATH[0])?)?.remove(PATH[1]))
        .is_some_and(|v| matches!(v, Value::String(_)));
    if word {
        take_path(layer, &PATH);
    }
}

fn is_empty(value: &Value) -> bool {
    as_fields(value).is_some_and(|f| f.is_empty())
}

/// U6: what a write changes.
#[derive(Debug, PartialEq, Eq)]
pub enum Wrote {
    Nothing,
    Machine,
    User,
    Both,
}

/// U6: why a write was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum WriteError {
    Fragment(FragmentError),
    /// The fragment has a machine key and the writer is not an admin.
    NotAdmin,
}

/// The store itself: U6's three layers, `defaults < machine < user`.
///
/// The machine layer is the system volume's document (what every account
/// starts from, and all the greeter sees); the user layer is the logged-in
/// account's, absent while nobody is. `machine_keys` (dotted paths) come
/// from the machine layer only: a user document never supplies them.
#[derive(Clone, Debug)]
pub struct Store {
    defaults: Value,
    overrides: Value,
    user: Option<Value>,
    machine_keys: &'static [&'static str],
    generation: u64,
}

impl Store {
    /// Build from the compiled-in defaults document. Panics on a defaults
    /// document that does not parse: that is a build error, not a runtime
    /// condition, and the unit test below pins it.
    pub fn new(defaults_ron: &str) -> Self {
        let defaults: Value = ron::from_str(defaults_ron).expect("defaults.ron must parse");
        Self { defaults, overrides: empty_struct(), user: None, machine_keys: &[], generation: 1 }
    }

    /// P1: replace the defaults (the library composed from the packages).
    /// `Ok(false)` when nothing changed; the generation moves otherwise.
    pub fn set_defaults(&mut self, defaults_ron: &str) -> Result<bool, String> {
        let defaults: Value = ron::from_str(defaults_ron).map_err(|e| e.to_string())?;
        if defaults == self.defaults {
            return Ok(false);
        }
        self.defaults = defaults;
        self.generation += 1;
        Ok(true)
    }

    /// U6: the dotted paths only the machine layer supplies.
    pub fn with_machine_keys(mut self, keys: &'static [&'static str]) -> Self {
        self.machine_keys = keys;
        self
    }

    /// U6: split a fragment into its machine keys and the rest.
    fn split(&self, mut fragment: Value) -> (Value, Value) {
        let mut machine = empty_struct();
        for key in self.machine_keys {
            let path: Vec<&str> = key.split('.').collect();
            if let Some(taken) = take_path(&mut fragment, &path) {
                put_path(&mut machine, &path, taken);
            }
        }
        (machine, fragment)
    }

    /// U6: the logged-in account's overrides, or `None` at logout. A
    /// document that does not parse is dropped (the account starts from the
    /// machine layer) and the error returned. Machine keys in it are ignored.
    pub fn load_user(&mut self, text: Option<&str>) -> Result<(), FragmentError> {
        self.generation += 1;
        let parsed = match text {
            None => {
                self.user = None;
                return Ok(());
            }
            Some(t) => parse_fragment(t),
        };
        match parsed {
            Ok(mut value) => {
                drop_retired(&mut value);
                self.user = Some(self.split(value).1);
                Ok(())
            }
            Err(e) => {
                self.user = Some(empty_struct());
                Err(e)
            }
        }
    }

    /// U6: the user's overrides as RON text -- what gets persisted on the
    /// user's volume. Empty while nobody is logged in.
    pub fn user_overrides(&self) -> String {
        let mut out = String::new();
        match &self.user {
            Some(user) => emit(user, "", 0, &mut out),
            None => emit(&empty_struct(), "", 0, &mut out),
        }
        out
    }

    /// U6: write a fragment where it belongs. Bumps the generation even
    /// when the result is unchanged: a `Set` is a statement of intent, and a
    /// watcher that wants to dedupe has the generation to do it with. Nobody logged in: everything
    /// to the machine layer (the operator's tools). Logged in: machine keys
    /// to the machine layer, admins only; the rest to the user's.
    pub fn write(&mut self, fragment_ron: &str, admin: bool) -> Result<Wrote, WriteError> {
        let fragment = parse_fragment(fragment_ron).map_err(WriteError::Fragment)?;
        let (machine, rest) = match self.user {
            None => (fragment, empty_struct()),
            Some(_) => self.split(fragment),
        };
        if !is_empty(&machine) && self.user.is_some() && !admin {
            return Err(WriteError::NotAdmin);
        }
        let wrote = match (is_empty(&machine), is_empty(&rest)) {
            (true, true) => Wrote::Nothing,
            (false, true) => Wrote::Machine,
            (true, false) => Wrote::User,
            (false, false) => Wrote::Both,
        };
        if !is_empty(&machine) {
            self.overrides = merge(&self.overrides, &machine);
        }
        if let Some(user) = self.user.as_mut().filter(|_| !is_empty(&rest)) {
            *user = merge(user, &rest);
        }
        self.generation += 1;
        Ok(wrote)
    }

    /// S4: set one key in the logged-in account's overrides. `path` is a
    /// list of keys, not a dotted path: a MIME type has dots in it. `false`
    /// (and nothing written) while nobody is logged in.
    pub fn put_user(&mut self, path: &[&str], value: Value) -> bool {
        let Some(user) = self.user.as_mut() else { return false };
        put_path(user, path, value);
        self.generation += 1;
        true
    }

    /// S4: take one key out of the logged-in account's overrides (absent is
    /// fine). `false` while nobody is logged in.
    pub fn remove_user(&mut self, path: &[&str]) -> bool {
        let Some(user) = self.user.as_mut() else { return false };
        take_path(user, path);
        self.generation += 1;
        true
    }

    /// U6: `Reset` while logged in drops the user's overrides (the machine's
    /// stay); with nobody logged in, the machine's. Returns which.
    pub fn reset_scoped(&mut self) -> Wrote {
        self.generation += 1;
        match self.user.as_mut() {
            Some(user) => {
                *user = empty_struct();
                Wrote::User
            }
            None => {
                self.overrides = empty_struct();
                Wrote::Machine
            }
        }
    }

    /// Restore the overrides from their persisted text. A document that no
    /// longer parses is dropped with the error returned, so a corrupt store
    /// degrades to the defaults rather than to no configuration.
    pub fn with_overrides(mut self, overrides_ron: &str) -> Result<Self, FragmentError> {
        let mut value = parse_fragment(overrides_ron)?;
        drop_retired(&mut value);
        self.overrides = value;
        Ok(self)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The effective document, as RON text.
    pub fn effective(&self) -> String {
        let mut merged = merge(&self.defaults, &self.overrides);
        if let Some(user) = &self.user {
            merged = merge(&merged, user);
        }
        let mut out = String::from("#![enable(implicit_some)]\n");
        emit(&merged, "", 0, &mut out);
        out.push('\n');
        out
    }

    /// U6: the effective document of the machine layer alone (defaults
    /// under the machine's overrides): what the greeter's view is built from.
    pub fn machine_effective(&self) -> String {
        let merged = merge(&self.defaults, &self.overrides);
        let mut out = String::from("#![enable(implicit_some)]\n");
        emit(&merged, "", 0, &mut out);
        out.push('\n');
        out
    }

    /// The overrides alone, as RON text -- what gets persisted.
    pub fn overrides(&self) -> String {
        let mut out = String::new();
        emit(&self.overrides, "", 0, &mut out);
        out
    }
}

/// Paths whose value is a **map** in the schema rather than a struct.
///
/// This is the one place the provider knows anything about the document it
/// serves, and it is a hint, not a schema: RON writes a struct as `(k: v)` and
/// a map as `{ "k": v }`, its deserializer accepts nothing else for either,
/// and `ron::Value` cannot tell the two apart once parsed. So the emitter puts
/// the syntax back with two rules -- a mapping whose keys are all identifiers
/// is a struct, one with any other key is a map -- and this list covers the
/// case the rules cannot: a map whose keys happen to all be identifiers
/// (`keybindings: { "F1": .. }`). A map field added to a served document
/// belongs here; the library is held to it by `packaged.rs`'s tests.
const MAP_PATHS: &[&str] = &[
    "keybindings",
    "tiling_keybindings",
    "floating_keybindings",
    "default_apps",
    // N3: an app's name by language (a list's items share its path).
    "apps.names",
];

fn is_identifier(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// Write `value` as RON, restoring struct syntax where the schema has a struct.
fn emit(value: &Value, path: &str, indent: usize, out: &mut String) {
    let pad = |n: usize| "    ".repeat(n);
    match value {
        Value::Map(map) => {
            let fields: Vec<(String, &Value)> = map
                .iter()
                .map(|(k, v)| {
                    let key = match k {
                        Value::String(s) => s.clone(),
                        other => ron::to_string(other).unwrap_or_default(),
                    };
                    (key, v)
                })
                .collect();
            let as_map = MAP_PATHS.contains(&path) || fields.iter().any(|(k, _)| !is_identifier(k));
            if fields.is_empty() {
                out.push_str(if as_map { "{}" } else { "()" });
                return;
            }
            out.push_str(if as_map { "{\n" } else { "(\n" });
            for (k, v) in fields {
                out.push_str(&pad(indent + 1));
                if as_map {
                    out.push_str(&ron::to_string(&k).unwrap_or_default());
                } else {
                    out.push_str(&k);
                }
                out.push_str(": ");
                let child = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                emit(v, &child, indent + 1, out);
                out.push_str(",\n");
            }
            out.push_str(&pad(indent));
            out.push(if as_map { '}' } else { ')' });
        }
        Value::Seq(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for item in items {
                out.push_str(&pad(indent + 1));
                emit(item, path, indent + 1, out);
                out.push_str(",\n");
            }
            out.push_str(&pad(indent));
            out.push(']');
        }
        Value::Option(Some(inner)) => emit(inner, path, indent, out),
        Value::Option(None) => out.push_str("None"),
        scalar => out.push_str(&ron::to_string(scalar).unwrap_or_default()),
    }
}

fn empty_struct() -> Value {
    Value::Map(ron::Map::new())
}

fn parse_fragment(text: &str) -> Result<Value, FragmentError> {
    let value: Value = ron::from_str(text).map_err(|e| FragmentError::Parse(e.to_string()))?;
    // U6: `()` -- an empty document, as an account with nothing set has --
    // parses as unit, not as a struct with no fields.
    if value == Value::Unit {
        return Ok(empty_struct());
    }
    if as_fields(&value).is_none() {
        return Err(FragmentError::NotAStruct);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    const DEFAULTS: &str = r#"(
        mod_key: "LEFTALT",
        scale: (factor: 1.2, content_mode: "none"),
        layout: (inner_gap: 10, outer_gap: 15, live_resize: true),
        shell_surface: [(url: "a", size: 36), (url: "b", size: 20)],
        keybindings: { "Mod+Q": "close", "Mod+F": "fullscreen" },
    )"#;

    #[derive(Deserialize, Debug, PartialEq)]
    struct Layout {
        inner_gap: u32,
        outer_gap: u32,
        live_resize: bool,
    }
    #[derive(Deserialize, Debug, PartialEq)]
    struct Surface {
        url: String,
        size: u32,
    }
    #[derive(Deserialize, Debug)]
    struct Cfg {
        mod_key: String,
        layout: Layout,
        shell_surface: Vec<Surface>,
        keybindings: std::collections::HashMap<String, String>,
    }

    fn effective(store: &Store) -> Cfg {
        ron::from_str(&store.effective()).expect("effective parses into the schema")
    }

    #[test]
    fn with_no_overrides_the_effective_document_is_the_defaults() {
        let s = Store::new(DEFAULTS);
        let c = effective(&s);
        assert_eq!(c.mod_key, "LEFTALT");
        assert_eq!(c.layout, Layout { inner_gap: 10, outer_gap: 15, live_resize: true });
        assert_eq!(s.generation(), 1);
    }

    #[test]
    fn a_nested_override_replaces_one_key_and_keeps_its_siblings() {
        let mut s = Store::new(DEFAULTS);
        s.write("(layout: (inner_gap: 2))", false).unwrap();
        let c = effective(&s);
        assert_eq!(c.layout, Layout { inner_gap: 2, outer_gap: 15, live_resize: true });
        assert_eq!(c.mod_key, "LEFTALT", "an untouched top-level key survives");
        assert_eq!(s.generation(), 2);
    }

    #[test]
    fn overrides_accumulate_across_sets() {
        let mut s = Store::new(DEFAULTS);
        s.write("(layout: (inner_gap: 2))", false).unwrap();
        s.write("(layout: (outer_gap: 3))", false).unwrap();
        let c = effective(&s);
        assert_eq!(c.layout, Layout { inner_gap: 2, outer_gap: 3, live_resize: true });
    }

    #[test]
    fn a_sequence_is_replaced_wholesale_not_merged() {
        // `shell_surface` order is placement order; an override that names
        // one surface must leave exactly one.
        let mut s = Store::new(DEFAULTS);
        s.write(r#"(shell_surface: [(url: "c", size: 1)])"#, false).unwrap();
        let c = effective(&s);
        assert_eq!(c.shell_surface, vec![Surface { url: "c".into(), size: 1 }]);
    }

    #[test]
    fn a_map_merges_by_key() {
        let mut s = Store::new(DEFAULTS);
        s.write(r#"(keybindings: { "Mod+Q": "minimize" })"#, false).unwrap();
        let c = effective(&s);
        assert_eq!(c.keybindings["Mod+Q"], "minimize");
        assert_eq!(c.keybindings["Mod+F"], "fullscreen", "the other binding survives");
    }

    #[test]
    fn a_new_default_reaches_a_store_with_overrides() {
        // The whole reason for layering: the packaged defaults gain a key the
        // user never set, and the user sees it.
        let mut s = Store::new(DEFAULTS);
        s.write("(layout: (inner_gap: 2))", false).unwrap();
        let persisted = s.overrides();
        let upgraded = Store::new(r#"(mod_key: "LEFTALT", layout: (inner_gap: 10, outer_gap: 99, live_resize: false), shell_surface: [], keybindings: {})"#)
            .with_overrides(&persisted)
            .unwrap();
        let c = effective(&upgraded);
        assert_eq!(c.layout, Layout { inner_gap: 2, outer_gap: 99, live_resize: false });
    }

    #[test]
    fn reset_returns_to_the_defaults_and_bumps_the_generation() {
        let mut s = Store::new(DEFAULTS);
        s.write("(layout: (inner_gap: 2))", false).unwrap();
        s.reset_scoped();
        assert_eq!(effective(&s).layout.inner_gap, 10);
        assert_eq!(s.generation(), 3);
    }

    #[test]
    fn a_fragment_that_is_not_a_struct_is_refused() {
        let mut s = Store::new(DEFAULTS);
        assert_eq!(s.write("42", false), Err(WriteError::Fragment(FragmentError::NotAStruct)));
        assert!(matches!(
            s.write("(unterminated", false),
            Err(WriteError::Fragment(FragmentError::Parse(_)))
        ));
        assert_eq!(s.generation(), 1, "a refused set changes nothing");
    }

    #[test]
    fn the_overrides_round_trip_through_text() {
        let mut s = Store::new(DEFAULTS);
        s.write(r#"(layout: (inner_gap: 2), keybindings: { "Mod+Q": "minimize" })"#, false)
            .unwrap();
        let text = s.overrides();
        let back = Store::new(DEFAULTS).with_overrides(&text).unwrap();
        assert_eq!(back.effective(), s.effective());
    }

    #[test]
    fn structs_are_emitted_as_structs_and_maps_as_maps() {
        let s = Store::new(
            r#"(layout: (inner_gap: 1), keybindings: { "F1": "x" }, odd: { "a b": 1 })"#,
        );
        let text = s.effective();
        assert!(text.contains("layout: (\n"), "{text}");
        assert!(text.contains("keybindings: {\n"), "the hinted path stays a map: {text}");
        assert!(text.contains("odd: {\n"), "a non-identifier key forces a map: {text}");
        assert!(text.contains("\"F1\": \"x\""), "{text}");
    }

    #[test]
    fn the_shipped_defaults_parse() {
        let s = Store::new(include_str!("../data/defaults.ron"));
        let v: Value = ron::from_str(&s.effective()).unwrap();
        assert!(as_fields(&v).unwrap().contains_key("keybindings"));
    }

    // --- U6: three layers ---------------------------------------------

    const MACHINE: &[&str] = &["scale.factor", "scale.content_mode"];

    fn value_of(store: &Store) -> Value {
        ron::from_str(&store.effective()).unwrap()
    }

    /// The value at a dotted path, as RON text.
    fn at(v: &Value, path: &str) -> Option<String> {
        let mut cur = v.clone();
        for part in path.split('.') {
            cur = as_fields(&cur)?.remove(part)?;
        }
        ron::to_string(&cur).ok()
    }

    fn some(text: &str) -> Option<String> {
        Some(text.to_string())
    }

    #[test]
    fn the_user_layer_is_over_the_machine_layer() {
        let mut s = Store::new(DEFAULTS)
            .with_machine_keys(MACHINE)
            .with_overrides("(mod_key: \"LEFTMETA\", layout: (inner_gap: 4))")
            .unwrap();
        s.load_user(Some("(layout: (inner_gap: 8))")).unwrap();
        let e = value_of(&s);
        assert_eq!(at(&e, "mod_key"), some("\"LEFTMETA\""), "the machine layer shows through");
        assert_eq!(at(&e, "layout.inner_gap"), some("8"), "the user's wins");
        assert_eq!(at(&e, "layout.outer_gap"), some("15"), "defaults below both");
        s.load_user(None).unwrap();
        assert_eq!(at(&value_of(&s), "layout.inner_gap"), some("4"), "logged out: machine only");
    }

    #[test]
    fn a_user_document_never_supplies_a_machine_key() {
        let mut s = Store::new(DEFAULTS).with_machine_keys(MACHINE);
        s.load_user(Some("(scale: (factor: 3.0), layout: (inner_gap: 8))")).unwrap();
        let e = value_of(&s);
        assert_eq!(at(&e, "scale.factor"), some("1.2"));
        assert_eq!(at(&e, "layout.inner_gap"), some("8"));
        assert!(!s.user_overrides().contains("scale"), "{}", s.user_overrides());
    }

    #[test]
    fn writes_go_where_they_belong() {
        let mut s = Store::new(DEFAULTS).with_machine_keys(MACHINE);
        // Nobody logged in: the operator writes the machine layer, any key.
        assert_eq!(s.write("(layout: (inner_gap: 2))", false), Ok(Wrote::Machine));
        s.load_user(Some("()")).unwrap();
        assert_eq!(s.write("(layout: (inner_gap: 9))", false), Ok(Wrote::User));
        assert_eq!(s.write("(scale: (factor: 2.0))", false), Err(WriteError::NotAdmin));
        assert_eq!(
            s.write("(scale: (factor: 2.0), layout: (outer_gap: 1))", true),
            Ok(Wrote::Both)
        );
        assert!(s.overrides().contains("factor"), "{}", s.overrides());
        assert!(!s.overrides().contains("outer_gap"), "{}", s.overrides());
        assert!(s.user_overrides().contains("outer_gap"), "{}", s.user_overrides());
        assert!(!s.user_overrides().contains("scale"), "{}", s.user_overrides());
        // The machine's inner_gap is still 2 under the user's 9.
        s.load_user(None).unwrap();
        assert_eq!(at(&value_of(&s), "layout.inner_gap"), some("2"));
    }

    #[test]
    fn a_refused_write_changes_nothing() {
        let mut s = Store::new(DEFAULTS).with_machine_keys(MACHINE);
        s.load_user(Some("()")).unwrap();
        let before = s.effective();
        assert_eq!(
            s.write("(scale: (factor: 2.0), layout: (inner_gap: 1))", false),
            Err(WriteError::NotAdmin)
        );
        assert_eq!(s.effective(), before);
    }

    #[test]
    fn reset_drops_the_users_layer_only_while_logged_in() {
        let mut s = Store::new(DEFAULTS).with_overrides("(layout: (inner_gap: 2))").unwrap();
        s.load_user(Some("(layout: (inner_gap: 9))")).unwrap();
        assert_eq!(s.reset_scoped(), Wrote::User);
        assert_eq!(at(&value_of(&s), "layout.inner_gap"), some("2"));
        s.load_user(None).unwrap();
        assert_eq!(s.reset_scoped(), Wrote::Machine);
        assert_eq!(at(&value_of(&s), "layout.inner_gap"), some("10"));
    }

    #[test]
    fn a_corrupt_user_document_starts_from_the_machine_layer() {
        let mut s = Store::new(DEFAULTS).with_overrides("(layout: (inner_gap: 2))").unwrap();
        assert!(s.load_user(Some("(not ron")).is_err());
        assert_eq!(
            s.write("(mod_key: \"X\")", false),
            Ok(Wrote::User),
            "the account has a (blank) layer"
        );
        assert_eq!(at(&value_of(&s), "layout.inner_gap"), some("2"));
    }

    #[test]
    fn an_empty_document_round_trips() {
        let mut s = Store::new(DEFAULTS);
        s.load_user(Some("()")).unwrap();
        let written = s.user_overrides();
        s.load_user(Some(&written)).unwrap_or_else(|e| panic!("{written:?} does not load: {e:?}"));
        let mut m = Store::new(DEFAULTS);
        let written = m.overrides();
        m = m
            .with_overrides(&written)
            .unwrap_or_else(|e| panic!("{written:?} does not load: {e:?}"));
        let _ = m;
    }

    #[test]
    fn a_users_map_key_with_dots_and_slashes_round_trips() {
        let mut store = Store::new("(apps: [])");
        assert!(!store.put_user(&["default_apps", "text/plain"], Value::String("A".into())));
        store.load_user(Some("()")).unwrap();
        assert!(store.put_user(&["default_apps", "text/plain"], Value::String("A".into())));
        assert!(
            store
                .put_user(&["default_apps", "application/vnd.ms-excel"], Value::String("B".into()))
        );
        // What is persisted reads back as the same map.
        let mut again = Store::new("(apps: [])");
        again.load_user(Some(&store.user_overrides())).unwrap();
        let effective = again.effective();
        assert!(effective.contains("\"text/plain\": \"A\""), "{effective}");
        assert!(effective.contains("\"application/vnd.ms-excel\": \"B\""), "{effective}");
        // Removing the last key leaves an empty map that still parses.
        assert!(again.remove_user(&["default_apps", "text/plain"]));
        assert!(again.remove_user(&["default_apps", "application/vnd.ms-excel"]));
        assert!(again.remove_user(&["default_apps", "absent/type"]));
        let mut third = Store::new("(apps: [])");
        third.load_user(Some(&again.user_overrides())).unwrap();
        assert!(!third.effective().contains("text/plain"));
    }
}
