// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S4: the user's default app per file type
//! (`documentation/s4_file_associations.md` §4.4). `AssociationsManager`
//! writes one map, `default_apps`, in the logged-in account's library
//! overrides; readers see it in the `Library` document.

use ron::Value;

use crate::store::Store;

/// The library key the defaults live under (`camellia_apps::Library`).
const KEY: &str = "default_apps";

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    InvalidMime,
    UnknownApp,
    NotLoggedIn,
}

/// The essence of a MIME type, lower-cased: `type/subtype`, each an RFC 6838
/// restricted name, no parameters. `None` for anything else.
pub fn essence(mime: &str) -> Option<String> {
    let mime = mime.trim().to_ascii_lowercase();
    let (kind, sub) = mime.split_once('/')?;
    let name = |s: &str| {
        !s.is_empty()
            && s.len() <= 127
            && s.starts_with(|c: char| c.is_ascii_alphanumeric())
            && s.chars().all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+".contains(c))
    };
    (name(kind) && name(sub)).then_some(mime)
}

/// Make `app_id` the default for `mime`. `library` is the effective library
/// document, which must list the app.
pub fn set_default(library: &mut Store, mime: &str, app_id: &str) -> Result<(), Refusal> {
    let mime = essence(mime).ok_or(Refusal::InvalidMime)?;
    let (apps, _) = camellia_apps::parse(&library.effective());
    if apps.by_id(app_id).is_none() {
        return Err(Refusal::UnknownApp);
    }
    if library.put_user(&[KEY, &mime], Value::String(app_id.to_string())) {
        Ok(())
    } else {
        Err(Refusal::NotLoggedIn)
    }
}

/// Back to the library's order for `mime`.
pub fn clear_default(library: &mut Store, mime: &str) -> Result<(), Refusal> {
    let mime = essence(mime).ok_or(Refusal::InvalidMime)?;
    if library.remove_user(&[KEY, &mime]) { Ok(()) } else { Err(Refusal::NotLoggedIn) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARY: &str = r#"(apps: [
        (id: "org.camelliadesktop.Edit", url: "x#meta/e.cm", mime_types: ["text/*"]),
        (id: "org.camelliadesktop.Hello", url: "x#meta/h.cm", mime_types: ["text/plain"]),
    ])"#;

    fn logged_in() -> Store {
        let mut store = Store::new(LIBRARY);
        store.load_user(Some("()")).unwrap();
        store
    }

    fn defaults(store: &Store) -> camellia_apps::Library {
        camellia_apps::parse(&store.effective()).0
    }

    #[test]
    fn essences() {
        assert_eq!(essence(" Text/Plain ").as_deref(), Some("text/plain"));
        assert_eq!(
            essence("application/vnd.ms-excel").as_deref(),
            Some("application/vnd.ms-excel")
        );
        assert_eq!(essence("image/svg+xml").as_deref(), Some("image/svg+xml"));
        for bad in
            ["text", "text/", "/plain", "text/plain; charset=utf-8", "text/*", "te xt/plain", ""]
        {
            assert_eq!(essence(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_default_is_the_accounts_and_wins() {
        let mut store = logged_in();
        let before = store.generation();
        set_default(&mut store, "TEXT/PLAIN", "org.camelliadesktop.Hello").unwrap();
        assert!(store.generation() > before);
        let lib = defaults(&store);
        assert_eq!(
            lib.default_apps.get("text/plain").map(String::as_str),
            Some("org.camelliadesktop.Hello")
        );
        assert_eq!(
            lib.default_for("text/plain", &[]).map(|a| a.id.as_str()),
            Some("org.camelliadesktop.Hello")
        );
        // It is the account's: the machine layer is untouched.
        assert!(!store.overrides().contains("default_apps"));
        assert!(store.user_overrides().contains("text/plain"));
    }

    #[test]
    fn clearing_returns_to_the_librarys_order() {
        let mut store = logged_in();
        set_default(&mut store, "text/plain", "org.camelliadesktop.Hello").unwrap();
        clear_default(&mut store, "text/plain").unwrap();
        let lib = defaults(&store);
        assert!(lib.default_apps.is_empty());
        assert_eq!(
            lib.default_for("text/plain", &[]).map(|a| a.id.as_str()),
            Some("org.camelliadesktop.Hello")
        );
        clear_default(&mut store, "text/plain").unwrap();
    }

    #[test]
    fn refusals() {
        let mut store = logged_in();
        assert_eq!(
            set_default(&mut store, "text", "org.camelliadesktop.Hello"),
            Err(Refusal::InvalidMime)
        );
        assert_eq!(
            set_default(&mut store, "text/plain", "org.camelliadesktop.Gone"),
            Err(Refusal::UnknownApp)
        );
        assert_eq!(clear_default(&mut store, "nope"), Err(Refusal::InvalidMime));
        let mut nobody = Store::new(LIBRARY);
        assert_eq!(
            set_default(&mut nobody, "text/plain", "org.camelliadesktop.Hello"),
            Err(Refusal::NotLoggedIn)
        );
        assert_eq!(clear_default(&mut nobody, "text/plain"), Err(Refusal::NotLoggedIn));
        assert!(defaults(&nobody).default_apps.is_empty());
    }
}
