// SPDX-License-Identifier: GPL-3.0-only

use i18n_embed::fluent::{FluentLanguageLoader, fluent_language_loader};
use i18n_embed::{DefaultLocalizer, LanguageLoader, Localizer};
#[cfg(not(target_os = "fuchsia"))]
use rust_embed::RustEmbed;
use std::sync::{LazyLock, OnceLock};

/// Camellia (A8 phase 5): on Fuchsia the localizations are embedded by hand
/// rather than by `RustEmbed`.
///
/// `rust-embed` only embeds files in **release** builds: without its
/// `debug-embed` feature the derive emits `#[cfg(not(debug_assertions))]` on
/// the embedded data and falls back to reading the folder off the filesystem
/// at runtime, relative to `CARGO_MANIFEST_DIR`
/// (`rust-embed-impl/src/lib.rs:51-56`). Fuchsia builds with
/// `-Cdebug-assertions=yes` and a component has no such filesystem, so
/// `load_fallback_language` failed with
/// `LanguageNotAvailable("en/libcosmic.ftl")` and the `.expect` below aborted
/// the process.
///
/// That made **every `fl!` in libcosmic a latent panic**, not just the one
/// that found it (the About page, which is the first widget in Camellia's
/// path to call one).
///
/// `I18nAssets` is a three-method trait with a defaulted third, so
/// implementing it over `include_bytes!` is smaller than the alternatives and
/// needs no `Cargo.toml` change -- turning on `debug-embed` would mean a new
/// direct dependency and an `fx update-rustc-third-party` run with its
/// license-gate and re-vendoring risks, to buy the same bytes.
#[cfg(target_os = "fuchsia")]
struct Localizations;

#[cfg(target_os = "fuchsia")]
const FALLBACK_FTL: &[u8] = include_bytes!("../i18n/en/libcosmic.ftl");

#[cfg(target_os = "fuchsia")]
const FALLBACK_PATH: &str = "en/libcosmic.ftl";

#[cfg(target_os = "fuchsia")]
impl i18n_embed::I18nAssets for Localizations {
    fn get_files(&self, file_path: &str) -> Vec<std::borrow::Cow<'_, [u8]>> {
        if file_path == FALLBACK_PATH {
            vec![std::borrow::Cow::Borrowed(FALLBACK_FTL)]
        } else {
            Vec::new()
        }
    }

    fn filenames_iter(&self) -> Box<dyn Iterator<Item = String> + '_> {
        Box::new(std::iter::once(FALLBACK_PATH.to_string()))
    }
}

#[cfg(not(target_os = "fuchsia"))]
#[derive(RustEmbed)]
#[folder = "i18n/"]
struct Localizations;

pub static LANGUAGE_LOADER: LazyLock<FluentLanguageLoader> = LazyLock::new(|| {
    let loader: FluentLanguageLoader = fluent_language_loader!();

    loader
        .load_fallback_language(&Localizations)
        .expect("Error while loading fallback language");

    loader
});

static LOCALIZATION_INITIALIZED: OnceLock<()> = OnceLock::new();

#[macro_export]
macro_rules! fl {
    ($message_id:literal) => {{
        $crate::localize::localize();
        i18n_embed_fl::fl!($crate::localize::LANGUAGE_LOADER, $message_id)
    }};
    ($message_id:literal, $($args:expr),*) => {{
        $crate::localize::localize();
        i18n_embed_fl::fl!($crate::localize::LANGUAGE_LOADER, $message_id, $($args), *)
    }};
}

// Get the `Localizer` to be used for localizing this library.
pub fn localizer() -> Box<dyn Localizer> {
    Box::from(DefaultLocalizer::new(&*LANGUAGE_LOADER, &Localizations))
}

pub fn localize() {
    LOCALIZATION_INITIALIZED.get_or_init(|| {
        let localizer = localizer();
        let requested_languages = i18n_embed::DesktopLanguageRequester::requested_languages();
        if let Err(error) = localizer.select(&requested_languages) {
            eprintln!("Error while loading language for libcosmic {}", error);
        }
    });
}
