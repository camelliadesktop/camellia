// Camellia G3: the theme source on Fuchsia.
//
// cosmic-config is dead here -- no `dirs`, no inotify -- so `system_dark()`,
// `system_light()`, `system_preference()` and the two `watch_config`
// subscriptions in `app/cosmic.rs` all fell to `Theme::dark()` and every app
// fell back to libcosmic's built-in dark theme. This module is the one seam they consult
// instead: a source the Camellia runtime installs at bootstrap, before
// `Settings::default()` runs, carrying the **derived** `cosmic_theme::Theme`
// as RON text (the settings provider ran `ThemeBuilder::build()`, so this is
// a deserialize, never a derivation).
//
// The runtime hands over the parsed `Theme` (it links cosmic-theme for that
// one deserialize; this crate's own `ron` dependency is optional and off in
// the Fuchsia build), so nothing here can fail: a document that did not parse
// never reaches this module.

use crate::cosmic_theme::Theme as CosmicTheme;
use iced_futures::Subscription;
use iced_futures::futures::Stream;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};

/// A stream of themes. `Send` because iced polls subscriptions on its
/// executor.
pub type ThemeStream = Pin<Box<dyn Stream<Item = Arc<CosmicTheme>> + Send>>;

pub struct ThemeSource {
    /// The theme in force right now, if any.
    pub current: Box<dyn Fn() -> Option<Arc<CosmicTheme>> + Send + Sync>,
    /// Every later theme, as it is published.
    pub subscribe: Box<dyn Fn() -> ThemeStream + Send + Sync>,
}

static SOURCE: OnceLock<ThemeSource> = OnceLock::new();
static CURRENT: Mutex<Option<Arc<CosmicTheme>>> = Mutex::new(None);

/// Install the source. Once; a second call is ignored.
pub fn set_theme_source(source: ThemeSource) {
    let _ = SOURCE.set(source);
}

/// The theme the source is currently serving, cached after the first ask.
pub fn current() -> Option<Arc<CosmicTheme>> {
    if let Some(t) = CURRENT.lock().unwrap().clone() {
        return Some(t);
    }
    let theme = (SOURCE.get()?.current)()?;
    *CURRENT.lock().unwrap() = Some(theme.clone());
    Some(theme)
}

/// Whether a source is installed at all.
pub fn is_active() -> bool {
    SOURCE.get().is_some()
}

/// G3a: the system theme to answer with. With a source installed but no
/// theme from it yet (the first answer was late), COSMIC's stock dark --
/// what `Theme::dark()` draws -- but as a *system* theme, so the served one
/// replaces it when it arrives: libcosmic applies a system theme change only
/// over a system theme, and `Theme::dark()` is not one. `None` with no
/// source: cosmic-config's answer stands.
pub fn system_or_pending() -> Option<Arc<CosmicTheme>> {
    if let Some(t) = current() {
        return Some(t);
    }
    is_active().then(|| {
        static PENDING: OnceLock<Arc<CosmicTheme>> = OnceLock::new();
        PENDING.get_or_init(|| Arc::new(CosmicTheme::dark_default())).clone()
    })
}

/// The subscription `app/cosmic.rs` runs instead of the two dead
/// `watch_config` ones.
pub fn subscription() -> Subscription<Arc<CosmicTheme>> {
    Subscription::run(theme_stream)
}

fn theme_stream() -> impl Stream<Item = Arc<CosmicTheme>> + Send {
    use iced_futures::futures::{SinkExt, StreamExt};
    iced_futures::stream::channel(4, |mut output: iced_futures::futures::channel::mpsc::Sender<Arc<CosmicTheme>>| async move {
        let Some(source) = SOURCE.get() else {
            // No source: park forever rather than end, so iced does not keep
            // recreating the subscription.
            std::future::pending::<()>().await;
            return;
        };
        let mut stream = (source.subscribe)();
        while let Some(theme) = stream.next().await {
            *CURRENT.lock().unwrap() = Some(theme.clone());
            let _ = output.send(theme).await;
        }
    })
}
