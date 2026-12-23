// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! N2: Camellia's own strings, translated with Fluent like a ported COSMIC
//! app's (documentation/g8_n0_intl_design.md §7).
//!
//! A component calls [`catalogue!`] once, at its crate root, and [`fl!`]
//! wherever it has text; README.md lists the files that go with them. The
//! language is chosen at the first string, from the environment
//! `camellia_posix_locale` set before `main`, and a string without a
//! translation shows in English.

pub mod format;

extern crate self as camellia_l10n;

use i18n_embed::fluent::FluentLanguageLoader;
use i18n_embed::{DesktopLanguageRequester, I18nAssets};
use log::warn;

pub use i18n_embed::LanguageLoader;

// What the macros expand to.
#[doc(hidden)]
pub use {i18n_embed_fl, rust_embed};

/// One component's strings, in the selected languages.
pub struct Catalogue {
    loader: FluentLanguageLoader,
    assets: &'static (dyn I18nAssets + Send + Sync),
}

impl Catalogue {
    /// The catalogue in the process's language. [`catalogue!`] calls it.
    pub fn new(domain: &str, assets: &'static (dyn I18nAssets + Send + Sync)) -> Catalogue {
        let english = "en".parse().expect("a language tag");
        let catalogue = Catalogue { loader: FluentLanguageLoader::new(domain, english), assets };
        catalogue.select_ids(&DesktopLanguageRequester::requested_languages());
        catalogue
    }

    pub fn loader(&self) -> &FluentLanguageLoader {
        &self.loader
    }

    /// Show the best match for `locales`, most preferred first; English if
    /// there is none. Extensions (`-u-hc-h23`) are ignored.
    pub fn select(&self, locales: &[String]) {
        let ids: Vec<_> =
            locales.iter().filter_map(|l| camellia_intl::bare_tag(l).parse().ok()).collect();
        self.select_ids(&ids);
    }

    fn select_ids(&self, ids: &[i18n_embed::unic_langid::LanguageIdentifier]) {
        if let Err(e) = i18n_embed::select(&self.loader, self.assets, ids) {
            warn!("l10n: cannot load {ids:?}: {e}");
        }
    }

    /// Follow the desktop's language for as long as this is polled. Only for
    /// a service that outlives a change and makes text a user sees: the
    /// window manager relaunches the shell, and an app keeps the language it
    /// started in. `on_change` gets the languages each time, as
    /// [`process_languages`] gives them.
    pub async fn follow(&self, mut on_change: impl FnMut(Vec<String>)) {
        camellia_intl::watch_profile(|profile| {
            let locales = camellia_intl::locales(&profile);
            self.select(&locales);
            format::set(&profile);
            on_change(locales.iter().map(|l| camellia_intl::bare_tag(l)).collect());
            true
        })
        .await
    }
}

/// `text` without the invisible marks Fluent puts around an argument (they
/// keep a left-to-right value readable in right-to-left text): for tests and
/// for text that is compared, not shown.
pub fn plain(text: &str) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
}

/// The process's languages, most preferred first, without extensions
/// (`el-GR`): for words that come from data rather than a catalogue.
pub fn process_languages() -> Vec<String> {
    DesktopLanguageRequester::requested_languages().iter().map(|l| l.to_string()).collect()
}

/// Declare this crate's catalogue, at its root: the files under `i18n/`.
#[macro_export]
macro_rules! catalogue {
    () => {
        pub(crate) mod l10n {
            #[derive($crate::rust_embed::RustEmbed)]
            #[folder = "i18n/"]
            #[crate_path = "::camellia_l10n::rust_embed"]
            struct Files;

            pub(crate) static CATALOGUE: ::std::sync::LazyLock<$crate::Catalogue> =
                ::std::sync::LazyLock::new(|| {
                    $crate::Catalogue::new(env!("CARGO_PKG_NAME"), &Files)
                });
        }
    };
}

/// `fl!("id")` or `fl!("id", name = value)`: a string of this crate's
/// catalogue. The id and the arguments are checked against the English file
/// when the crate is compiled.
#[macro_export]
macro_rules! fl {
    ($id:literal $($args:tt)*) => {
        // `crate`, not `$crate`: the caller's catalogue.
        $crate::i18n_embed_fl::fl!(crate::l10n::CATALOGUE.loader(), $id $($args)*)
    };
}

// format.rs's strings.
catalogue!();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_follow_the_selected_language() {
        let yesterday = || plain(&fl!("yesterday-at", time = "14:23"));
        assert_eq!(yesterday(), "Yesterday 14:23", "no locale environment is English");
        let select = |tags: &[&str]| {
            l10n::CATALOGUE.select(&tags.iter().map(|t| t.to_string()).collect::<Vec<_>>())
        };
        select(&["el-GR-u-fw-mon-hc-h23", "en-US"]);
        assert_eq!(yesterday(), "Χθες 14:23");
        assert_eq!(fl!("english-only"), "Not translated");
        select(&["ja"]);
        assert_eq!(yesterday(), "Yesterday 14:23", "a language without a catalogue is English");
        select(&["ja", "el"]);
        assert_eq!(yesterday(), "Χθες 14:23", "the next language that has one");
        select(&["not a tag"]);
        assert_eq!(yesterday(), "Yesterday 14:23");
    }
}
