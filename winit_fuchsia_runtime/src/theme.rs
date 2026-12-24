// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G3 -- the runtime's side of `camellia.settings.Theme`, feeding libcosmic.
//!
//! libcosmic already owns the live-restyle path
//! (`Action::SystemThemeChange`); on Fuchsia its feed was dead, because it is
//! cosmic-config over inotify. This module is the feed: one bounded `Watch` at
//! bootstrap, before `Settings::default()` asks `system_preference()` -- so an
//! application never draws in `Theme::dark()` and then flips -- and a pump
//! after it, delivered through `cosmic::theme::fuchsia::set_theme_source`.
//!
//! The runtime does one thing with the document: deserialize it into
//! `cosmic_theme::Theme`. The provider ran `ThemeBuilder::build()`, so this is
//! a parse, never a derivation. The chrome table rides along for the one value
//! a client needs from it, the bar-menu gap.

use cosmic_theme::Theme;
use fidl_camellia_settings as fsettings;
use fuchsia_async as fasync;
use fuchsia_component::client::connect_to_protocol;
use futures::channel::mpsc;
use futures::{Stream, StreamExt};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// How long bootstrap waits for the first theme. The provider is an eager
/// session child, so this is only ever hit when it is absent -- and then
/// libcosmic's `Theme::dark()` is the right answer, promptly.
const FIRST_THEME_TIMEOUT_MS: i64 = 3_000;

static CURRENT: Mutex<Option<Arc<Theme>>> = Mutex::new(None);
/// `Chrome.bar_menu_gap`, logical pixels. The default is what the constant
/// this replaced said.
static BAR_MENU_GAP: AtomicI32 = AtomicI32::new(6);

/// The pump's inlet, kept so [`poke`] can re-send the current theme.
static TX: OnceLock<mpsc::UnboundedSender<Arc<Theme>>> = OnceLock::new();

/// K4d: re-send the current theme, so libcosmic runs `Action::CamelliaTheme`
/// -- a restyle and a `view()` -- as it does for any theme. Used when the font
/// set changes: new faces are only drawn once something lays text out again.
/// A no-op before the first theme, or with no provider.
pub fn poke() {
    let Some(theme) = CURRENT.lock().ok().and_then(|t| t.clone()) else { return };
    if let Some(tx) = TX.get() {
        let _ = tx.unbounded_send(theme);
    }
}

/// The pump's outlet. Borrowed on each poll rather than moved (E2a's
/// re-subscribe hazard, `shell::events`), so iced recreating the subscription
/// cannot strand the queue.
fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<Arc<Theme>>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Arc<Theme>>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

/// The gap between a bar and a menu hanging off it, in logical pixels.
pub fn bar_menu_gap() -> i32 {
    BAR_MENU_GAP.load(Ordering::Relaxed)
}

/// K4c: iced's weight for a CSS weight (nearest named step).
fn weight(css: u16) -> cosmic::iced::font::Weight {
    use cosmic::iced::font::Weight as W;
    match css {
        0..=149 => W::Thin,
        150..=249 => W::ExtraLight,
        250..=349 => W::Light,
        350..=449 => W::Normal,
        450..=549 => W::Medium,
        550..=649 => W::Semibold,
        650..=749 => W::Bold,
        750..=849 => W::ExtraBold,
        _ => W::Black,
    }
}

/// K4c: one toolkit font from a choice, or libcosmic's own default for an
/// absent one -- so clearing a choice restores the default live.
fn font_config(
    choice: Option<&fsettings::FontChoice>,
    default: &cosmic::config::FontConfig,
) -> cosmic::config::FontConfig {
    match choice {
        Some(c) => cosmic::config::FontConfig {
            family: c.family.clone(),
            weight: weight(c.weight),
            ..default.clone()
        },
        None => default.clone(),
    }
}

/// K4c: write the font choices into libcosmic's toolkit settings
/// (`COSMIC_TK`). cosmic-config feeds these on Linux and is dead here, as the
/// theme was before G3. libcosmic's text widgets read them on every `view()`,
/// and the theme this snapshot also carries is what makes the app re-run
/// `view()`, so a change shows on the next frame with no fork edit.
fn apply_fonts(fonts: Option<&fsettings::Fonts>) {
    // K6: unset means Camellia's families, not libcosmic's (Open Sans and
    // Noto Sans Mono); C24: the interface at Camellia's weight, the rest of
    // each config libcosmic's.
    let defaults = cosmic::config::CosmicTk::default();
    let default_interface = cosmic::config::FontConfig {
        family: camellia_fonts::DEFAULT_INTERFACE_FAMILY.to_string(),
        weight: weight(camellia_fonts::DEFAULT_INTERFACE_WEIGHT),
        ..defaults.interface_font
    };
    let default_monospace = cosmic::config::FontConfig {
        family: camellia_fonts::DEFAULT_MONOSPACE_FAMILY.to_string(),
        ..defaults.monospace_font
    };
    let interface = font_config(fonts.and_then(|f| f.interface.as_ref()), &default_interface);
    let monospace = font_config(fonts.and_then(|f| f.monospace.as_ref()), &default_monospace);
    // K5, K11: smooth (unhinted) or grid-fitted glyphs, and stem darkening. A
    // change re-shapes every laid-out paragraph through the font-system
    // version; the theme this snapshot carries is what makes the app lay out
    // again.
    if let Some(fonts) = fonts {
        let hinting = fonts.hinting.unwrap_or(camellia_fonts::DEFAULT_HINTING);
        let darkening = fonts.stem_darkening.unwrap_or(camellia_fonts::DEFAULT_STEM_DARKENING);
        if iced_graphics::text::set_rendering(hinting, darkening) {
            log::info!("K5, K11: hinting {hinting}, stem darkening {darkening}");
            if let Ok(mut font_system) = iced_graphics::text::font_system().write() {
                font_system.bump_version();
            }
        }
    }
    apply_companions(&interface.family);
    let Ok(mut tk) = cosmic::config::COSMIC_TK.write() else { return };
    if tk.interface_font != interface || tk.monospace_font != monospace {
        log::info!("K4c: fonts interface {:?}, monospace {:?}", interface.family, monospace.family);
        tk.interface_font = interface;
        tk.monospace_font = monospace;
    }
}

/// K6a: the interface family's companion fonts (its own designs for other
/// scripts) lead cosmic-text's per-script fallback. Rebuilding the font
/// system is needed only when the set of companions changes, which is rare:
/// a family with none to another with none is no change at all.
fn apply_companions(family: &str) {
    static APPLIED: Mutex<&'static [(&'static str, &'static str)]> = Mutex::new(&[]);
    let wanted = camellia_fonts::companions_of(Some(family));
    let Ok(mut applied) = APPLIED.lock() else { return };
    if *applied == wanted {
        return;
    }
    if let Ok(mut font_system) = iced_graphics::text::font_system().write() {
        font_system.set_fallback(camellia_fonts::CompanionFallback::for_interface(Some(family)));
        log::info!("K6a: {} companion fonts for {family:?}", wanted.len());
        *applied = wanted;
    }
}

fn decode(snapshot: fsettings::ThemeSnapshot) -> Option<Arc<Theme>> {
    if let Some(gap) = snapshot.chrome.as_ref().and_then(|c| c.bar_menu_gap) {
        BAR_MENU_GAP.store(gap, Ordering::Relaxed);
    }
    apply_fonts(snapshot.fonts.as_ref());
    const MAX_THEME_BYTES: u64 = 2 * 1024 * 1024;
    let buffer = snapshot.theme?;
    if buffer.size > MAX_THEME_BYTES {
        log::warn!("G3: theme payload size {} exceeds {MAX_THEME_BYTES}; ignored", buffer.size);
        return None;
    }
    let len = usize::try_from(buffer.size).ok()?;
    let mut bytes = vec![0u8; len];
    buffer.vmo.read(&mut bytes, 0).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    match ron::from_str::<Theme>(&text) {
        Ok(theme) => {
            log::info!(
                "G3: theme {:?} (generation {}, {})",
                snapshot.name.as_deref().unwrap_or("?"),
                snapshot.generation.unwrap_or(0),
                if theme.is_dark { "dark" } else { "light" }
            );
            Some(Arc::new(theme))
        }
        Err(e) => {
            log::warn!("G3: the theme document does not parse ({e}); ignored");
            None
        }
    }
}

fn events() -> impl Stream<Item = Arc<Theme>> + Send {
    futures::stream::poll_fn(|cx| {
        let mut guard = match inbox().lock() {
            Ok(g) => g,
            Err(_) => return std::task::Poll::Ready(None),
        };
        match guard.as_mut() {
            Some(rx) => rx.poll_next_unpin(cx),
            None => std::task::Poll::Pending,
        }
    })
}

/// Fetch the first theme (bounded), install the libcosmic source, and start
/// the pump. Runs on the fasync worker at bootstrap; returns once the first
/// answer (or the timeout) is in, so `bootstrap()` can complete after it.
pub(crate) async fn start() {
    let proxy = match connect_to_protocol::<fsettings::ThemeMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!(
                "G3: camellia.settings.Theme is not routed ({e:?}); libcosmic's default theme"
            );
            return;
        }
    };
    start_with(proxy, FIRST_THEME_TIMEOUT_MS).await;
}

/// [`start`] over a given connection and bound (G3a: the test's way in).
async fn start_with(proxy: fsettings::ThemeProxy, timeout_ms: i64) {
    let (tx, rx) = mpsc::unbounded();
    *inbox().lock().unwrap() = Some(rx);
    let _ = TX.set(tx.clone());
    cosmic::theme::fuchsia::set_theme_source(cosmic::theme::fuchsia::ThemeSource {
        current: Box::new(|| CURRENT.lock().unwrap().clone()),
        subscribe: Box::new(|| Box::pin(events())),
    });

    // G3a: the first `Watch` is kept to its answer however late it is. Given
    // up on and replaced by a second call, its answer was dropped and the
    // second call was either held until the theme next changed or refused as
    // a second pending call -- the application kept the fallback.
    let mut first = Some(Box::pin(proxy.watch()));
    let timeout = fasync::Timer::new(fasync::MonotonicDuration::from_millis(timeout_ms));
    futures::pin_mut!(timeout);
    match futures::future::select(first.as_mut().unwrap(), timeout).await {
        futures::future::Either::Left((Ok(snapshot), _)) => {
            *CURRENT.lock().unwrap() = decode(snapshot);
            first = None;
        }
        futures::future::Either::Left((Err(e), _)) => {
            log::warn!("G3: Theme.Watch failed ({e:?}); libcosmic's default theme");
            return;
        }
        futures::future::Either::Right(_) => {
            log::warn!(
                "G3: no theme within {timeout_ms} ms; COSMIC's dark until the first one arrives"
            );
        }
    }

    // DEBT14: the theme feed, for the life of the process. Reconnects with
    // backoff if `camellia_settings` restarts.
    crate::scope::feeds().spawn_local(async move {
        let mut proxy = proxy;
        let mut backoff = std::time::Duration::from_millis(500);
        let mut connected_once = first.is_none();
        loop {
            let answer = match first.take() {
                Some(pending) => pending.await,
                None => proxy.watch().await,
            };
            match answer {
                Ok(snapshot) => {
                    connected_once = true;
                    backoff = std::time::Duration::from_millis(500);
                    if let Some(theme) = decode(snapshot) {
                        *CURRENT.lock().unwrap() = Some(theme.clone());
                        if tx.unbounded_send(theme).is_err() {
                            return;
                        }
                    }
                }
                Err(e) => {
                    if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                        log::warn!("G3: Theme is not routed ({e:?}); keeping the default theme");
                        return;
                    }
                    if tx.is_closed() {
                        return;
                    }
                    log::warn!("G3: the theme provider went away ({e:?}); reconnecting");
                    fasync::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                    match fuchsia_component::client::connect_to_protocol::<fsettings::ThemeMarker>()
                    {
                        Ok(p) => proxy = p,
                        Err(err) => {
                            log::warn!("G3: Theme reconnect failed ({err:?}); retrying");
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_weights_map_to_the_nearest_named_step() {
        use cosmic::iced::font::Weight as W;
        assert_eq!(weight(400), W::Normal);
        assert_eq!(weight(700), W::Bold);
        assert_eq!(weight(100), W::Thin);
        assert_eq!(weight(950), W::Black);
        assert_eq!(weight(580), W::Semibold);
    }

    #[test]
    fn an_absent_choice_is_libcosmics_default_and_a_choice_replaces_family_and_weight() {
        let default = cosmic::config::CosmicTk::default().interface_font;
        assert_eq!(font_config(None, &default), default);
        let chosen = font_config(
            Some(&fsettings::FontChoice { family: "Noto Sans".into(), weight: 600 }),
            &default,
        );
        assert_eq!(chosen.family, "Noto Sans");
        assert_eq!(chosen.weight, cosmic::iced::font::Weight::Semibold);
        assert_eq!(chosen.style, default.style);
    }

    /// K6, C24, K11: no choice means Plex Sans at Camellia's weight; headings
    /// stay at theirs.
    #[test]
    fn unset_fonts_mean_plex_sans_at_the_default_weight() {
        apply_fonts(None);
        let interface = cosmic::config::COSMIC_TK.read().unwrap().interface_font.clone();
        assert_eq!(interface.family, camellia_fonts::DEFAULT_INTERFACE_FAMILY);
        assert_eq!(interface.weight, weight(camellia_fonts::DEFAULT_INTERFACE_WEIGHT));
        assert_eq!(cosmic::font::semibold().weight, cosmic::iced::font::Weight::Semibold);
    }

    /// K5, K11: text follows the two rendering settings, each at Camellia's
    /// default when a snapshot lacks it; the iced fork's own default, for
    /// clients that watch no settings, is the same.
    #[test]
    fn text_is_drawn_as_the_settings_say() {
        use iced_graphics::text::cosmic_text::CacheKeyFlags;
        use iced_graphics::text::rendering_flags;

        let of = |hinting, stem_darkening| fsettings::Fonts {
            hinting,
            stem_darkening,
            ..Default::default()
        };
        let default = CacheKeyFlags::for_rendering(
            camellia_fonts::DEFAULT_HINTING,
            camellia_fonts::DEFAULT_STEM_DARKENING,
        );
        assert_eq!(rendering_flags(), default);
        apply_fonts(Some(&of(None, Some(false))));
        assert_eq!(rendering_flags(), CacheKeyFlags::DISABLE_HINTING);
        apply_fonts(Some(&of(Some(true), None)));
        assert_eq!(rendering_flags(), CacheKeyFlags::empty());
        apply_fonts(Some(&of(None, None)));
        assert_eq!(rendering_flags(), default);
    }

    fn snapshot(theme: &Theme, generation: u64) -> fsettings::ThemeSnapshot {
        let text = ron::to_string(theme).unwrap();
        let vmo = zx::Vmo::create(text.len() as u64).unwrap();
        vmo.write(text.as_bytes(), 0).unwrap();
        fsettings::ThemeSnapshot {
            generation: Some(generation),
            name: Some("test-light".into()),
            theme: Some(fidl_fuchsia_mem::Buffer { vmo, size: text.len() as u64 }),
            ..Default::default()
        }
    }

    /// G3a: a first theme that answers after the bound still arrives, by the
    /// call that asked for it; until then libcosmic draws COSMIC's dark as a
    /// *system* theme, which the late one is allowed to replace. Before G3a
    /// the first call was dropped, a second one sent, and the application
    /// kept `Theme::dark()` (not a system theme, so no later theme applied).
    #[fuchsia::test]
    async fn a_late_first_theme_still_arrives_and_replaces_the_fallback() {
        let (proxy, mut requests) =
            fidl::endpoints::create_proxy_and_stream::<fsettings::ThemeMarker>();
        start_with(proxy, 20).await;

        let fallback = cosmic::theme::system_preference();
        assert!(
            matches!(fallback.theme_type, cosmic::theme::ThemeType::System { .. }),
            "the fallback must be a system theme, got {:?}",
            fallback.theme_type
        );
        assert!(fallback.theme_type.is_dark());

        // The first call, still pending: answer it now, late.
        let Some(Ok(fsettings::ThemeRequest::Watch { responder })) = requests.next().await else {
            panic!("expected the first Theme.Watch");
        };
        responder.send(snapshot(&Theme::light_default(), 1)).unwrap();

        use fasync::TimeoutExt;
        let delivered = events()
            .next()
            .on_timeout(fasync::MonotonicDuration::from_seconds(10), || None)
            .await
            .expect("the late answer to the first call is delivered");
        assert!(!delivered.is_dark);
        assert!(!CURRENT.lock().unwrap().as_ref().unwrap().is_dark);

        // And only then the next call: one pending call at a time.
        let Some(Ok(fsettings::ThemeRequest::Watch { .. })) = requests.next().await else {
            panic!("expected the pump's next Theme.Watch");
        };
    }
}
