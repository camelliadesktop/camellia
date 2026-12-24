// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_settings` (G3) -- the settings and theme provider.
//!
//! One session child, one `/data`, one writer. It serves `camellia.settings`:
//! `Config.Watch` to everything that reads the window manager's configuration
//! and `ConfigManager` to the settings application alone (routing is the
//! privilege boundary). The theme half (`Theme`/`ThemeManager`) lands in G3
//! phase 1b beside it.
//!
//! **The provider interprets nothing.** It holds a defaults document and an
//! overrides document, deep-merges them (`store.rs`), and publishes the result
//! as RON text in a VMO. The schema is the window manager's own; a key the
//! window manager does not know is ignored there, not refused here. That is
//! what keeps this component free of every consumer's model.
//!
//! U6: each document has a machine copy (`/data`, what every account starts
//! from and all the greeter sees) and the logged-in account's copy
//! (`/user_state`, a directory on that account's volume). The display keys
//! come from the machine's only, and only an admin changes them.

mod intl;
mod machine_keys;
mod setui;
mod store;
mod sun;
mod theme;
// C10: the theme spec sheet and lint.
#[cfg(test)]
mod lint;

use anyhow::{Context, Error};
use camellia_hanging_get::{WatchOutcome, Watchers};
use fidl_camellia_settings as fsettings;
use fuchsia_component::server::ServiceFs;
use futures::{StreamExt, TryStreamExt};

mod account;
mod associations;
mod auto_mode;
mod convert;
mod files;
mod packaged;
mod persist;
use convert::*;
use files::*;
use std::cell::RefCell;
use std::rc::Rc;

/// The compiled-in defaults: key for key what the retired `camellia.toml`
/// shipped.
const DEFAULTS: &str = include_str!("../data/defaults.ron");
/// E4: the application library's defaults and overrides.
const LIBRARY_DEFAULTS: &str = include_str!("../data/apps.ron");
use machine_keys::MACHINE_KEYS;

/// Shared between every connection.
struct State {
    store: store::Store,
    /// `Config.Watch` connections (E0's contract, `camellia_hanging_get`).
    config_watchers: Watchers<fsettings::ConfigWatchResponder>,
    /// U6: the machine's theme state, and the logged-in account's (its own,
    /// or a copy of the machine's until it changes something).
    machine_themes: theme::Themes,
    user_themes: Option<theme::Themes>,
    /// U6: the generations the theme watchers follow, owned here so they
    /// stay monotonic when the account (and so the `Themes`) changes.
    theme_generation: u64,
    machine_theme_generation: u64,
    theme_watchers: Watchers<fsettings::ThemeWatchResponder>,
    /// U6: `camellia.settings.MachineTheme` watchers (the greeter).
    machine_theme_watchers: Watchers<fsettings::ThemeWatchResponder>,
    account: Option<camellia_session_client::Account>,
    /// U6: bumped on every change of account; a user write carries it.
    epoch: u64,
    /// E4: the library, a second document on the same store type.
    library: store::Store,
    library_watchers: Watchers<fsettings::LibraryWatchResponder>,
    /// G7: marks documents dirty for the write-behind task
    /// ([`persist::write_behind`]), which writes each at most once per
    /// window instead of once per edit.
    persist_tx: futures::channel::mpsc::UnboundedSender<persist::Doc>,
    /// G8a: wakes the setui reconciler (`setui.rs`) after anything that can
    /// change the `intl` section in force.
    intl_wake: setui::Wake,
    /// G9: wakes [`auto_mode::follow`] after anything that can change what
    /// the automatic mode is, or whether it is on.
    mode_wake: setui::Wake,
}

impl State {
    fn snapshot(&self) -> Result<fsettings::ConfigSnapshot, Error> {
        let text = self.store.effective();
        let vmo = zx::Vmo::create(text.len() as u64).context("config vmo")?;
        vmo.write(text.as_bytes(), 0).context("config vmo write")?;
        Ok(fsettings::ConfigSnapshot {
            generation: Some(self.store.generation()),
            config: Some(fidl_fuchsia_mem::Buffer { vmo, size: text.len() as u64 }),
            ..Default::default()
        })
    }

    /// Answer every watcher parked on an older configuration.
    fn publish(&mut self) {
        for responder in self.config_watchers.changed(self.store.generation()) {
            match self.snapshot() {
                Ok(snap) => {
                    let _ = responder.send(snap);
                }
                Err(e) => log::warn!("G3: could not build a snapshot: {e:?}"),
            }
        }
    }

    /// U6: schedule the writes a change made.
    fn persist(&self, kind: persist::Kind, wrote: store::Wrote) {
        use store::Wrote;
        if matches!(wrote, Wrote::Machine | Wrote::Both) {
            let _ =
                self.persist_tx.unbounded_send(persist::Doc::new(kind, persist::Scope::Machine));
        }
        if matches!(wrote, Wrote::User | Wrote::Both) {
            let _ = self.persist_tx.unbounded_send(persist::Doc::new(kind, self.user_scope()));
        }
    }

    fn user_scope(&self) -> persist::Scope {
        persist::Scope::User(self.epoch)
    }

    fn admin(&self) -> bool {
        self.account.as_ref().is_some_and(|a| a.admin)
    }

    /// U6: the theme state in force: the account's, or the machine's.
    fn themes(&self) -> &theme::Themes {
        self.user_themes.as_ref().unwrap_or(&self.machine_themes)
    }

    /// U6: the theme state an edit changes: the account's while one is
    /// logged in (starting from a copy of the machine's), else the machine's.
    fn edit_themes(&mut self) -> &mut theme::Themes {
        match self.account {
            Some(_) => self.user_themes.get_or_insert_with(|| self.machine_themes.clone()),
            None => &mut self.machine_themes,
        }
    }

    // --- E4: the library --------------------------------------------------

    fn library_snapshot(&self) -> Result<fsettings::LibrarySnapshot, Error> {
        let text = self.library.effective();
        let vmo = zx::Vmo::create(text.len() as u64).context("library vmo")?;
        vmo.write(text.as_bytes(), 0).context("library vmo write")?;
        Ok(fsettings::LibrarySnapshot {
            generation: Some(self.library.generation()),
            library: Some(fidl_fuchsia_mem::Buffer { vmo, size: text.len() as u64 }),
            ..Default::default()
        })
    }

    fn publish_library(&mut self) {
        for responder in self.library_watchers.changed(self.library.generation()) {
            match self.library_snapshot() {
                Ok(snap) => {
                    let _ = responder.send(snap);
                }
                Err(e) => log::warn!("E4: could not build a library snapshot: {e:?}"),
            }
        }
    }

    // --- the theme half ---------------------------------------------------

    fn theme_snapshot(&self) -> Result<fsettings::ThemeSnapshot, Error> {
        theme_snapshot_of(self.themes(), self.theme_generation)
    }

    fn machine_theme_snapshot(&self) -> Result<fsettings::ThemeSnapshot, Error> {
        theme_snapshot_of(&self.machine_themes, self.machine_theme_generation)
    }

    /// C16: re-read each mode's wallpaper hint from the configuration and
    /// publish a new theme if it moved. U6: the machine's theme from the
    /// machine's configuration, the account's from the effective one.
    fn refresh_hints(&mut self) {
        let machine = apply_hints(&mut self.machine_themes, &self.store.machine_effective());
        let effective = self.store.effective();
        let user = self.user_themes.as_mut().is_some_and(|t| apply_hints(t, &effective));
        if machine {
            self.machine_theme_generation += 1;
            self.publish_machine_theme();
        }
        if user || (machine && self.user_themes.is_none()) {
            self.theme_generation += 1;
            self.publish_theme();
        }
    }

    /// The theme in force was edited: save it and tell every watcher.
    fn theme_edited(&mut self) {
        self.theme_generation += 1;
        let scope = match self.account {
            Some(_) => self.user_scope(),
            None => {
                self.machine_theme_generation += 1;
                self.publish_machine_theme();
                persist::Scope::Machine
            }
        };
        log::info!(
            "G3: theme is now {} (generation {}, {scope:?})",
            self.themes().active().0,
            self.theme_generation
        );
        let _ = self.persist_tx.unbounded_send(persist::Doc::new(persist::Kind::Theme, scope));
        self.publish_theme();
    }

    fn publish_theme(&mut self) {
        for responder in self.theme_watchers.changed(self.theme_generation) {
            match self.theme_snapshot() {
                Ok(snap) => {
                    let _ = responder.send(snap);
                }
                Err(e) => log::warn!("G3: could not build a theme snapshot: {e:?}"),
            }
        }
    }

    fn publish_machine_theme(&mut self) {
        for responder in self.machine_theme_watchers.changed(self.machine_theme_generation) {
            match self.machine_theme_snapshot() {
                Ok(snap) => {
                    let _ = responder.send(snap);
                }
                Err(e) => log::warn!("U6: could not build a machine theme snapshot: {e:?}"),
            }
        }
    }
}

/// C16: set a theme state's wallpaper hints from a
/// configuration document. Whether anything moved.
fn apply_hints(themes: &mut theme::Themes, config: &str) -> bool {
    let (dark, light) = theme::wallpaper_hints(config);
    let hints = themes.set_wallpaper_hints(dark, light);
    if hints {
        log::info!("C16: wallpaper hints are now {dark:?} / {light:?}");
    }
    hints
}

fn theme_snapshot_of(
    themes: &theme::Themes,
    generation: u64,
) -> Result<fsettings::ThemeSnapshot, Error> {
    let (name, built) = themes.active();
    let chrome = themes.chrome();
    let text = theme::theme_ron(&built);
    let vmo = zx::Vmo::create(text.len() as u64).context("theme vmo")?;
    vmo.write(text.as_bytes(), 0).context("theme vmo write")?;
    // G6: the effective builder beside the built theme.
    let prefer_dark = themes.state().prefer_dark;
    let builder_text = theme::builder_ron(&themes.effective_builder(prefer_dark).1);
    let builder_vmo = zx::Vmo::create(builder_text.len() as u64).context("builder vmo")?;
    builder_vmo.write(builder_text.as_bytes(), 0).context("builder vmo write")?;
    Ok(fsettings::ThemeSnapshot {
        generation: Some(generation),
        name: Some(name),
        chrome: Some(to_fidl_chrome(&chrome)),
        theme: Some(fidl_fuchsia_mem::Buffer { vmo, size: text.len() as u64 }),
        builder: Some(fidl_fuchsia_mem::Buffer {
            vmo: builder_vmo,
            size: builder_text.len() as u64,
        }),
        customized: Some(themes.customized()),
        dark_name: Some(themes.state().dark.clone()),
        light_name: Some(themes.state().light.clone()),
        auto_mode: Some(themes.state().auto),
        schedule: Some(to_fidl_schedule(&themes.state().schedule)),
        fonts: Some(to_fidl_fonts(themes.fonts())),
        hint: Some({
            let (h, calculated) = themes.hint(prefer_dark);
            fsettings::Hint {
                enabled: Some(h.enabled),
                strength: Some(themes.hint_strength_now(prefer_dark)),
                colour: h.colour.as_ref().map(to_fidl_color),
                calculated: calculated.as_ref().map(to_fidl_color),
                ..Default::default()
            }
        }),
        ..Default::default()
    })
}

enum Incoming {
    Config(fsettings::ConfigRequestStream),
    Manager(fsettings::ConfigManagerRequestStream),
    Theme(fsettings::ThemeRequestStream),
    /// U6: `Theme` from the machine's layer only, for the greeter.
    MachineTheme(fsettings::ThemeRequestStream),
    ThemeManager(fsettings::ThemeManagerRequestStream),
    ModeManager(fsettings::ModeManagerRequestStream),
    Library(fsettings::LibraryRequestStream),
    LibraryManager(fsettings::LibraryManagerRequestStream),
    /// S4: the user's default app per file type.
    AssociationsManager(fsettings::AssociationsManagerRequestStream),
}

/// E4: `serve_config`'s contract on the library document.
async fn serve_library(state: Rc<RefCell<State>>, mut stream: fsettings::LibraryRequestStream) {
    let watcher = state.borrow_mut().library_watchers.connect();
    while let Ok(Some(fsettings::LibraryRequest::Watch { responder })) = stream.try_next().await {
        let s = state.borrow();
        match watcher.borrow_mut().watch(responder, &s.library.generation()) {
            WatchOutcome::Respond(responder, _) => match s.library_snapshot() {
                Ok(snap) => {
                    let _ = responder.send(snap);
                }
                Err(e) => log::warn!("E4: could not build a library snapshot: {e:?}"),
            },
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(_) => {
                log::warn!("E4: Library.Watch called while one was pending; closing");
                return;
            }
        }
    }
}

async fn serve_library_manager(
    state: Rc<RefCell<State>>,
    mut stream: fsettings::LibraryManagerRequestStream,
) {
    while let Ok(Some(request)) = stream.try_next().await {
        match request {
            fsettings::LibraryManagerRequest::Set { fragment, responder } => {
                let result = read_buffer(&fragment).and_then(|text| {
                    let mut s = state.borrow_mut();
                    // No machine keys in the library: an account's write is its own.
                    let wrote = s.library.write(&text, true).map_err(|e| {
                        log::warn!("E4: library Set refused: {e:?}");
                        fsettings::SetError::Invalid
                    })?;
                    log::info!(
                        "E4: library overrides updated ({wrote:?}, generation {})",
                        s.library.generation()
                    );
                    s.persist(persist::Kind::Library, wrote);
                    s.publish_library();
                    Ok(())
                });
                let _ = responder.send(result);
            }
            fsettings::LibraryManagerRequest::Reset { responder } => {
                {
                    let mut s = state.borrow_mut();
                    let wrote = s.library.reset_scoped();
                    log::info!(
                        "E4: library overrides reset ({wrote:?}, generation {})",
                        s.library.generation()
                    );
                    s.persist(persist::Kind::Library, wrote);
                    s.publish_library();
                }
                let _ = responder.send();
            }
        }
    }
}

/// S4: `AssociationsManager` (associations.rs). A change is the account's
/// library overrides: persisted on its volume and published to every
/// `Library` watcher, as a `LibraryManager.Set` is.
async fn serve_associations_manager(
    state: Rc<RefCell<State>>,
    mut stream: fsettings::AssociationsManagerRequestStream,
) {
    use associations::Refusal;
    use fsettings::AssociationError;
    let error = |r: Refusal| match r {
        Refusal::InvalidMime => AssociationError::InvalidMime,
        Refusal::UnknownApp => AssociationError::UnknownApp,
        Refusal::NotLoggedIn => AssociationError::NotLoggedIn,
    };
    while let Ok(Some(request)) = stream.try_next().await {
        let (what, result, responder) = match request {
            fsettings::AssociationsManagerRequest::SetDefault { mime, app_id, responder } => {
                let mut s = state.borrow_mut();
                let result = associations::set_default(&mut s.library, &mime, &app_id);
                (format!("{mime} -> {app_id}"), result, Responder::Set(responder))
            }
            fsettings::AssociationsManagerRequest::ClearDefault { mime, responder } => {
                let mut s = state.borrow_mut();
                let result = associations::clear_default(&mut s.library, &mime);
                (format!("{mime} cleared"), result, Responder::Clear(responder))
            }
        };
        match &result {
            Ok(()) => {
                let mut s = state.borrow_mut();
                log::info!("S4: default app {what} (generation {})", s.library.generation());
                s.persist(persist::Kind::Library, store::Wrote::User);
                s.publish_library();
            }
            Err(r) => log::warn!("S4: default app {what} refused: {r:?}"),
        }
        let result = result.map_err(error);
        let _ = match responder {
            Responder::Set(r) => r.send(result),
            Responder::Clear(r) => r.send(result),
        };
    }

    enum Responder {
        Set(fsettings::AssociationsManagerSetDefaultResponder),
        Clear(fsettings::AssociationsManagerClearDefaultResponder),
    }
}

async fn serve_theme(
    state: Rc<RefCell<State>>,
    mut stream: fsettings::ThemeRequestStream,
    machine: bool,
) {
    // The same hanging-get contract as `serve_config`, on the theme
    // generation. U6: `machine` serves `MachineTheme` (the greeter's view).
    let watcher = {
        let mut s = state.borrow_mut();
        if machine { s.machine_theme_watchers.connect() } else { s.theme_watchers.connect() }
    };
    while let Ok(Some(fsettings::ThemeRequest::Watch { responder })) = stream.try_next().await {
        let s = state.borrow();
        let current = if machine { s.machine_theme_generation } else { s.theme_generation };
        match watcher.borrow_mut().watch(responder, &current) {
            WatchOutcome::Respond(responder, _) => {
                let snap = if machine { s.machine_theme_snapshot() } else { s.theme_snapshot() };
                match snap {
                    Ok(snap) => {
                        let _ = responder.send(snap);
                    }
                    Err(e) => log::warn!("G3: could not build a theme snapshot: {e:?}"),
                }
            }
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(_) => {
                log::warn!("G3: Theme.Watch called while one was pending; closing");
                return;
            }
        }
    }
}

/// F10: `ModeManager`, the mode alone.
async fn serve_mode_manager(
    state: Rc<RefCell<State>>,
    mut stream: fsettings::ModeManagerRequestStream,
) {
    while let Ok(Some(request)) = stream.try_next().await {
        let mut s = state.borrow_mut();
        match request {
            fsettings::ModeManagerRequest::SetMode { prefer_dark, responder } => {
                s.edit_themes().set_mode(prefer_dark);
                let _ = responder.send();
                s.theme_edited();
                setui::wake(&s.mode_wake);
            }
            fsettings::ModeManagerRequest::SetAutoMode { schedule, responder } => {
                let schedule = schedule.map(|s| from_fidl_schedule(&s));
                let valid = schedule.is_none_or(|s| s.light < 24 * 60 && s.dark < 24 * 60);
                if valid {
                    s.edit_themes().set_auto(schedule);
                    s.settle_auto();
                }
                let _ = responder.send(valid.then_some(()).ok_or(fsettings::SetError::Invalid));
                if valid {
                    s.theme_edited();
                    setui::wake(&s.mode_wake);
                }
            }
        }
    }
}

async fn serve_theme_manager(
    state: Rc<RefCell<State>>,
    mut stream: fsettings::ThemeManagerRequestStream,
) {
    use fsettings::ThemeManagerRequest as R;
    fn select_err(e: theme::ThemeError) -> fsettings::SelectError {
        match e {
            theme::ThemeError::WrongMode => fsettings::SelectError::WrongMode,
            _ => fsettings::SelectError::NotFound,
        }
    }
    while let Ok(Some(request)) = stream.try_next().await {
        let mut s = state.borrow_mut();
        let changed = match request {
            R::ListThemes { responder } => {
                let themes: Vec<fsettings::ThemeInfo> = s
                    .themes()
                    .list()
                    .into_iter()
                    .map(|(name, is_dark)| fsettings::ThemeInfo { name, is_dark })
                    .collect();
                let _ = responder.send(&themes);
                false
            }
            R::SelectDark { name, responder } => {
                let r = s.edit_themes().select_dark(&name).map_err(select_err);
                let ok = r.is_ok();
                let _ = responder.send(r);
                ok
            }
            R::SelectLight { name, responder } => {
                let r = s.edit_themes().select_light(&name).map_err(select_err);
                let ok = r.is_ok();
                let _ = responder.send(r);
                ok
            }
            R::Import { name, ron, responder } => {
                let r = read_buffer(&ron).map_err(|_| fsettings::ImportError::Invalid).and_then(
                    |text| {
                        s.edit_themes().import(&name, &text).map_err(|e| match e {
                            theme::ThemeError::Reserved => fsettings::ImportError::Reserved,
                            _ => fsettings::ImportError::Invalid,
                        })
                    },
                );
                let ok = r.is_ok();
                let _ = responder.send(r);
                ok
            }
            R::Customize { prefer_dark, fragment, responder } => {
                let r = read_buffer(&fragment)
                    .map_err(|_| fsettings::CustomizeError::Invalid)
                    .and_then(|text| {
                        s.edit_themes()
                            .customize(prefer_dark, &text)
                            .map_err(|_| fsettings::CustomizeError::Invalid)
                    });
                let ok = r.is_ok();
                let _ = responder.send(r);
                ok
            }
            R::ResetCustomizations { prefer_dark, responder } => {
                s.edit_themes().reset_customizations(prefer_dark);
                let _ = responder.send();
                true
            }
            R::SetShadow { prefer_dark, shadow, responder } => {
                s.edit_themes().set_shadow(prefer_dark, from_fidl_shadow(shadow));
                let _ = responder.send();
                true
            }
            R::SetBarMenuGap { gap, responder } => {
                s.edit_themes().set_bar_menu_gap(gap);
                let _ = responder.send();
                true
            }
            R::SetDesktopBackground { prefer_dark, color, responder } => {
                s.edit_themes().set_desktop_bg(
                    prefer_dark,
                    color.map(|c| theme::Color { r: c.r, g: c.g, b: c.b, a: c.a }),
                );
                let _ = responder.send();
                true
            }
            R::SetHint { prefer_dark, enabled, strength, colour, responder } => {
                s.edit_themes().set_hint(
                    prefer_dark,
                    theme::Hint {
                        enabled,
                        strength: Some(strength.clamp(0.0, theme::MAX_HINT_STRENGTH)),
                        colour: colour.map(|c| theme::Color { r: c.r, g: c.g, b: c.b, a: c.a }),
                    },
                );
                let _ = responder.send();
                true
            }
            R::SetFonts { fonts, responder } => {
                s.edit_themes().set_fonts(from_fidl_fonts(fonts));
                log::info!("K4c: fonts are now {:?}", s.themes().fonts());
                let _ = responder.send();
                true
            }
        };
        if changed {
            s.theme_edited();
        }
    }
}

async fn serve_config(state: Rc<RefCell<State>>, mut stream: fsettings::ConfigRequestStream) {
    // E0's hanging-get contract, per connection (`camellia_hanging_get`):
    // the first call answers immediately, each later one parks until the
    // generation moves, and a second call while one is parked closes the
    // channel. The watcher (and anything parked in it) ends with the stream.
    let watcher = state.borrow_mut().config_watchers.connect();
    while let Ok(Some(fsettings::ConfigRequest::Watch { responder })) = stream.try_next().await {
        let s = state.borrow();
        match watcher.borrow_mut().watch(responder, &s.store.generation()) {
            WatchOutcome::Respond(responder, _) => match s.snapshot() {
                Ok(snap) => {
                    let _ = responder.send(snap);
                }
                Err(e) => log::warn!("G3: could not build a snapshot: {e:?}"),
            },
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(_) => {
                log::warn!("G3: Config.Watch called while one was pending; closing");
                return;
            }
        }
    }
}

async fn serve_manager(
    state: Rc<RefCell<State>>,
    mut stream: fsettings::ConfigManagerRequestStream,
) {
    while let Ok(Some(request)) = stream.try_next().await {
        match request {
            fsettings::ConfigManagerRequest::Set { fragment, responder } => {
                let result = read_buffer(&fragment).and_then(|text| {
                    let mut s = state.borrow_mut();
                    let admin = s.admin();
                    // G8a: written to a copy, committed only if the `intl`
                    // section it leaves in force can reach setui (§4.3).
                    let mut candidate = s.store.clone();
                    let wrote = candidate.write(&text, admin).map_err(|e| match e {
                        store::WriteError::NotAdmin => {
                            log::info!("U6: Set refused: a machine key needs an admin");
                            fsettings::SetError::NotAdmin
                        }
                        store::WriteError::Fragment(e) => {
                            log::warn!("G3: Set refused: {e:?}");
                            fsettings::SetError::Invalid
                        }
                    })?;
                    let before = s.store.effective();
                    check_intl(&before, &candidate.effective())?;
                    // G9: the automatic mode reads nothing here but the zone.
                    let moved =
                        intl::section(&before).ok() != intl::section(&candidate.effective()).ok();
                    s.store = candidate;
                    log::info!(
                        "G3: overrides updated ({wrote:?}, generation {})",
                        s.store.generation()
                    );
                    s.persist(persist::Kind::Config, wrote);
                    s.publish();
                    s.refresh_hints();
                    setui::wake(&s.intl_wake);
                    if moved {
                        setui::wake(&s.mode_wake);
                    }
                    Ok(())
                });
                let _ = responder.send(result);
            }
            fsettings::ConfigManagerRequest::Reset { responder } => {
                {
                    let mut s = state.borrow_mut();
                    let wrote = s.store.reset_scoped();
                    log::info!(
                        "G3: overrides reset ({wrote:?}, generation {})",
                        s.store.generation()
                    );
                    s.persist(persist::Kind::Config, wrote);
                    s.publish();
                    s.refresh_hints();
                    setui::wake(&s.intl_wake);
                    setui::wake(&s.mode_wake);
                }
                let _ = responder.send();
            }
        }
    }
}

/// G8a: refuse a write that changes the `intl` section in force to one
/// setui would not take. A write that leaves it alone is never refused for
/// it, so a stored value from before the check cannot block other settings.
fn check_intl(before: &str, after: &str) -> Result<(), fsettings::SetError> {
    let after = intl::section(after).map_err(|e| {
        log::warn!("G8a: Set refused: the intl section does not parse: {e}");
        fsettings::SetError::Invalid
    })?;
    if intl::section(before).ok().as_ref() == Some(&after) {
        return Ok(());
    }
    intl::validate(&after).map_err(|e| {
        log::warn!("G8a: Set refused: {e}");
        fsettings::SetError::Invalid
    })
}

fn read_buffer(buffer: &fidl_fuchsia_mem::Buffer) -> Result<String, fsettings::SetError> {
    let mut bytes = vec![0u8; buffer.size as usize];
    buffer.vmo.read(&mut bytes, 0).map_err(|_| fsettings::SetError::Invalid)?;
    String::from_utf8(bytes).map_err(|_| fsettings::SetError::Invalid)
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_settings"])]
async fn main() -> Result<(), Error> {
    log::info!("camellia_settings starting");
    // U8: `account/loaded`, read by the logout audit.
    let _inspect = inspect_runtime::publish(
        fuchsia_inspect::component::inspector(),
        inspect_runtime::PublishOptions::default(),
    );
    let mut store = store::Store::new(DEFAULTS).with_machine_keys(MACHINE_KEYS);
    match std::fs::read_to_string(OVERRIDES_PATH) {
        Ok(text) => match store.clone().with_overrides(&text) {
            Ok(restored) => {
                store = restored;
                log::info!("G3: restored overrides from {OVERRIDES_PATH}");
            }
            Err(e) => log::warn!("G3: {OVERRIDES_PATH} is unreadable ({e:?}); using the defaults"),
        },
        Err(_) => log::info!("G3: no overrides on file; serving the defaults"),
    }
    let themes = match std::fs::read_to_string(THEME_PATH) {
        Ok(text) => match theme::Themes::from_ron(&text) {
            Ok(t) => {
                log::info!("G3: restored theme state from {THEME_PATH}");
                t
            }
            Err(e) => {
                log::warn!("G3: {THEME_PATH} is unreadable ({e}); using cosmic-dark");
                theme::Themes::new(theme::State::default())
            }
        },
        Err(_) => theme::Themes::new(theme::State::default()),
    };
    log::info!("G3: active theme {}", themes.active().0);
    let mut library = store::Store::new(LIBRARY_DEFAULTS);
    match std::fs::read_to_string(LIBRARY_PATH) {
        Ok(text) => match library.clone().with_overrides(&text) {
            Ok(restored) => {
                library = restored;
                log::info!("E4: restored library overrides from {LIBRARY_PATH}");
            }
            Err(e) => log::warn!("E4: {LIBRARY_PATH} is unreadable ({e:?}); using the defaults"),
        },
        Err(_) => log::info!("E4: no library overrides on file; serving the defaults"),
    }
    let (persist_tx, persist_rx) = futures::channel::mpsc::unbounded();
    let (intl_wake, intl_wakes) = setui::wake_channel();
    let (mode_wake, mode_wakes) = setui::wake_channel();
    // C16: each mode's wallpaper hint, from the configuration just loaded.
    let mut themes = themes;
    let (dark_hint, light_hint) = theme::wallpaper_hints(&store.effective());
    themes.set_wallpaper_hints(dark_hint, light_hint);
    let state = Rc::new(RefCell::new(State {
        store,
        config_watchers: Watchers::default(),
        machine_themes: themes,
        user_themes: None,
        theme_generation: 1,
        machine_theme_generation: 1,
        theme_watchers: Watchers::default(),
        machine_theme_watchers: Watchers::default(),
        account: None,
        epoch: 0,
        library,
        library_watchers: Watchers::default(),
        persist_tx,
        intl_wake,
        mode_wake,
    }));
    // G9: before anyone is served the mode of the last shutdown.
    state.borrow_mut().apply_auto();
    let scope = fuchsia_async::Scope::new_with_name("camellia_settings");
    // G7: the one writer. It borrows the state only when a batch window ends,
    // by which time no request handler holds it (none awaits under a borrow).
    {
        let state = state.clone();
        scope.spawn_local(persist::write_behind(
            persist_rx,
            fuchsia_async::MonotonicDuration::from_millis(persist::DELAY_MS),
            move |doc| state.borrow().write_now(doc),
        ));
    }

    let mut fs = ServiceFs::new_local();
    fs.dir("svc")
        .add_fidl_service(Incoming::Config)
        .add_fidl_service(Incoming::Manager)
        .add_fidl_service(Incoming::Theme)
        .add_fidl_service(Incoming::ThemeManager)
        .add_fidl_service(Incoming::ModeManager)
        .add_fidl_service(Incoming::Library)
        .add_fidl_service(Incoming::LibraryManager)
        .add_fidl_service(Incoming::AssociationsManager)
        .add_fidl_service_at("camellia.settings.MachineTheme", Incoming::MachineTheme);
    scope.spawn_local(account::follow_account(state.clone()));
    // G8a: the one writer of setui's Intl; its first wake is its connection.
    scope.spawn_local(setui::reconcile(state.clone(), intl_wakes));
    scope.spawn_local(auto_mode::follow(state.clone(), mode_wakes));
    fs.take_and_serve_directory_handle().context("serve directory")?;
    // P1: compose the library from the store's packaged apps, beside the
    // services (joined, not detached).
    let follow_packaged = packaged::follow(state.clone(), LIBRARY_DEFAULTS);
    let serving = fs.for_each_concurrent(None, |incoming| {
        let state = state.clone();
        async move {
            match incoming {
                Incoming::Config(stream) => serve_config(state, stream).await,
                Incoming::Manager(stream) => serve_manager(state, stream).await,
                Incoming::Theme(stream) => serve_theme(state, stream, false).await,
                Incoming::MachineTheme(stream) => serve_theme(state, stream, true).await,
                Incoming::ThemeManager(stream) => serve_theme_manager(state, stream).await,
                Incoming::ModeManager(stream) => serve_mode_manager(state, stream).await,
                Incoming::Library(stream) => serve_library(state, stream).await,
                Incoming::LibraryManager(stream) => serve_library_manager(state, stream).await,
                Incoming::AssociationsManager(stream) => {
                    serve_associations_manager(state, stream).await
                }
            }
        }
    });
    futures::join!(serving, follow_packaged);
    Ok(())
}

/// SEC1: the service's own store, with its own key list and the shipped
/// defaults -- here rather than in `store.rs`, which other crates include.
#[cfg(test)]
mod privileged_keys {
    use super::{DEFAULTS, MACHINE_KEYS, store};

    /// C25: a layer saved when `panel.opacity` could be a word loads as the
    /// default, and one with a number keeps it.
    #[test]
    fn a_saved_auto_panel_opacity_is_dropped_as_it_loads() {
        let new = || store::Store::new(DEFAULTS).with_machine_keys(MACHINE_KEYS);
        let auto = r#"(panel: (opacity: "auto"), mod_key: "META")"#;
        let mut s = new();
        s.load_user(Some(auto)).unwrap();
        assert!(!s.user_overrides().contains("auto"), "{}", s.user_overrides());
        assert!(s.user_overrides().contains("META"), "the rest is kept");
        assert_eq!(s.effective(), {
            let mut plain = new();
            plain.load_user(Some(r#"(mod_key: "META")"#)).unwrap();
            plain.effective()
        });
        let s = new().with_overrides(auto).unwrap();
        assert!(!s.overrides().contains("auto"), "{}", s.overrides());
        let mut s = new();
        s.load_user(Some("(panel: (opacity: 0.25))")).unwrap();
        assert!(s.user_overrides().contains("0.25"));
    }

    #[test]
    fn an_account_cannot_choose_what_the_window_manager_launches() {
        let mut s = store::Store::new(DEFAULTS).with_machine_keys(MACHINE_KEYS);
        let evil = r#"(shell_surface: [(url: "fuchsia-pkg://camelliadesktop.org/evil#meta/evil.cm")], greeter: (url: "fuchsia-pkg://camelliadesktop.org/evil#meta/evil.cm"))"#;
        // A layer saved before SEC1 is stripped as it loads.
        s.load_user(Some(evil)).unwrap();
        assert!(!s.user_overrides().contains("evil"), "{}", s.user_overrides());
        assert!(!s.effective().contains("evil"));
        // A standard account's write is refused, whole.
        assert_eq!(s.write(evil, false), Err(store::WriteError::NotAdmin));
        assert!(!s.effective().contains("evil"));
        // An admin's lands in the machine's layer, which every account sees.
        assert_eq!(s.write(evil, true), Ok(store::Wrote::Machine));
        assert!(s.overrides().contains("evil"));
        assert!(!s.user_overrides().contains("evil"));
        assert!(s.effective().contains("evil"));
    }
}
