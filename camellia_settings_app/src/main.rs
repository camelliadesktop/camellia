// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_settings_app` (G6) -- the Settings application.
//!
//! A privileged libcosmic application: the window manager launches it into
//! its `#privileged` collection (the only place `camellia.settings.
//! ConfigManager` and `ThemeManager` are offered) when the panel's System
//! Settings button asks, and it comes up as an ordinary client-decorated
//! window. A nav bar of categories on the left, cosmic-settings' section
//! rows on the right.
//!
//! The pure halves are their own modules and tests: `schema` (every config
//! key, tested for bijection with the provider's `defaults.ron`),
//! `keybindings` (the composed-chord editor), `theme_edit` (the builder's
//! fields and the fragments that change them). `client` is the FIDL bridge
//! over the runtime's fasync worker; `pages` renders.
//!
//! Design: [documentation/g6_settings_app.md](../../documentation/g6_settings_app.md).

camellia_l10n::catalogue!();

mod accounts;
mod appearance_page;
mod apps;
mod chooser;
mod client;
mod display_page;
mod dock_panel_page;
mod drafts;
mod fonts;
mod fonts_page;
/// M1: byte figures as the System Monitor writes them, shared by path.
#[allow(dead_code)]
mod input_page;
mod intl;
mod keybindings;
mod keyboard_page;
mod labels;
mod languages;
#[rustfmt::skip] // Generated: its generator owns the format (STYLE.md).
#[path = "../../camellia_settings/src/machine_keys.rs"]
mod machine_keys;
mod page_common;
mod pages;
mod panel_applets;
mod schema;
mod theme_edit;
mod wallpaper_page;
mod zones;

use camellia_l10n::fl;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::Subscription;
use cosmic::widget::color_picker::ColorPickerUpdate;
use cosmic::widget::{ColorPickerModel, nav_bar};
use cosmic::{Application, Element};
use cosmic_theme::ThemeBuilder;
use fidl_camellia_settings as fsettings;
use std::collections::BTreeMap;

use appearance_page::ThemeMsg;
use client::{Event, Outcome, ThemeCall, ThemeState};
use drafts::{DraftKey, Drafts};
use fonts_page::FontsMsg;
use intl::IntlMsg;
use keybindings::{Binding, Bindings};
use keyboard_page::KeyboardMsg;
use schema::{Kind, Page};
use theme_edit::ColorField;

/// Which colour a picker edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PickerKey {
    Field(ColorField),
    Shadow,
    Desktop,
    /// C16: the wallpaper hint's override colour.
    Hint,
}

impl PickerKey {
    pub const ALL: [PickerKey; 8] = [
        PickerKey::Field(ColorField::Accent),
        PickerKey::Field(ColorField::BgColor),
        PickerKey::Field(ColorField::PrimaryContainerBg),
        PickerKey::Field(ColorField::TextTint),
        PickerKey::Field(ColorField::WindowHint),
        PickerKey::Shadow,
        PickerKey::Desktop,
        PickerKey::Hint,
    ];

    pub fn title(self) -> String {
        match self {
            PickerKey::Field(ColorField::Accent) => fl!("custom-accent"),
            PickerKey::Field(f) => f.label(),
            PickerKey::Shadow => fl!("shadow-colour"),
            PickerKey::Desktop => fl!("desktop-colour"),
            PickerKey::Hint => fl!("hint-colour"),
        }
    }
}

pub struct App {
    core: Core,
    nav: nav_bar::Model,
    /// The effective configuration, as the provider last published it.
    config: Option<ron::Value>,
    theme: Option<ThemeState>,
    /// The effective builder, parsed from `theme.builder`.
    builder: Option<ThemeBuilder>,
    themes: Vec<(String, bool)>,
    /// libcosmic's colour picker, one per colour; the active one is shown in
    /// the context drawer (cosmic-settings' arrangement).
    pickers: BTreeMap<PickerKey, ColorPickerModel>,
    /// The keyboard editor's working copy, and whether it differs from the
    /// document.
    bindings: Bindings,
    bindings_dirty: bool,
    /// The last error a manager call returned, shown at the page foot.
    status: Option<String>,
    /// U6: whether the account is an admin (the display rows are read-only
    /// otherwise). Assumed until `SessionObserver` says.
    admin: bool,
    /// U7: the Accounts page.
    accounts: accounts::Accounts,
    /// P7: the Apps page.
    apps: apps::Apps,
    confirm_reset: bool,
    /// G5: the bundled wallpapers, read once from `/wallpapers/index.ron`.
    /// Empty when the directory is not routed; the chooser then offers only
    /// "None".
    wallpapers: Vec<camellia_wallpapers::Entry>,
    /// G7: slider values being dragged, shown instead of the document's and
    /// sent on release.
    drafts: Drafts,
    /// K4c: every family the font server lists, in its order.
    families: Vec<fonts::Family>,
    /// K4d: installed fonts, (file name, families).
    installed: Vec<(String, Vec<String>)>,
    /// F9: the installed apps' panel applets, from the library.
    panel_installed: Vec<panel_applets::Installed>,
    /// SEC3 §8: the placement last written, edited in place of the
    /// configuration's until the configuration reports it back (or the
    /// write fails), so two quick edits never undo each other.
    applets_written: panel_applets::Written,
    /// G8b: the language or time zone list, while its drawer is open.
    chooser: Option<chooser::Chooser>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Nav(nav_bar::Id),
    /// U7: the Accounts page.
    Accounts(accounts::Msg),
    /// P7: the Apps page.
    Apps(apps::Msg),
    /// Appearance, theme, colours, shadows, tinting, and bar gap.
    Theme(ThemeMsg),
    /// Fonts page.
    Fonts(FontsMsg),
    /// Keyboard layouts and shortcuts.
    Keyboard(KeyboardMsg),
    /// G8b: Region & Language, Date & Time and their chooser.
    Intl(IntlMsg),
    Event(Box<Event>),
    Done(Outcome),
    // Config rows.
    SetBool(&'static str, bool),
    SetNum(&'static str, f64),
    SetAuto(&'static str),
    Draft(DraftKey, f32),
    Commit(DraftKey),
    FlushDrafts,
    SetEnum(&'static str, usize),
    DoubleClickStop(u8),
    /// Unified GNOME-style wallpaper choice: sets dark and/or light wallpaper
    /// names (`None` for both selects the solid desktop colour).
    WallpaperChoice {
        dark: Option<String>,
        light: Option<String>,
    },
    /// F9: a panel applet on or off, and one place up (true) or down.
    AppletOn(String, bool),
    AppletShift(String, bool),
    ResetPage(Page),
    ResetAll,
    ConfirmResetAll(bool),
}

impl App {
    /// K4c: the font settings as last published.
    fn fonts(&self) -> fsettings::Fonts {
        self.theme.as_ref().map(|t| t.fonts.clone()).unwrap_or_default()
    }

    /// C20: what an `AutoF32` row's `"auto"` currently means -- for the
    /// panel, the provider's calculated backdrop opacity.
    pub fn auto_value(&self, path: &str) -> f32 {
        match path {
            "panel.opacity" => {
                self.theme.as_ref().and_then(|t| t.chrome.panel_auto_opacity).unwrap_or(0.0)
            }
            _ => 0.0,
        }
    }

    /// C24: the family and weight a chooser is in effect at -- the choice, or
    /// what an unset one means (Camellia's families; the interface at Medium).
    pub fn effective_font(&self, mono: bool) -> (String, u16) {
        let fonts = self.fonts();
        let choice = if mono { fonts.monospace } else { fonts.interface };
        match choice {
            Some(c) => (c.family, c.weight),
            None if mono => (camellia_fonts::DEFAULT_MONOSPACE_FAMILY.to_string(), 400),
            None => (
                camellia_fonts::DEFAULT_INTERFACE_FAMILY.to_string(),
                camellia_fonts::DEFAULT_INTERFACE_WEIGHT,
            ),
        }
    }

    /// C24: the upright weights of the family a chooser is in effect at.
    pub fn font_weights(&self, mono: bool) -> Vec<u16> {
        let (family, _) = self.effective_font(mono);
        self.families
            .iter()
            .find(|f| f.name == family)
            .map(|f| f.weights.clone())
            .unwrap_or_default()
    }

    /// K4c: the families a font chooser offers, in order: the user's stars,
    /// then the rest (see `fonts::listing`).
    fn font_options(&self, mono: bool) -> Vec<&fonts::Family> {
        let starred = self.starred();
        let (stars, rest) = fonts::listing(&self.families, &starred, mono);
        stars.into_iter().chain(rest).collect()
    }

    /// K7b: the stars shown -- the user's, else the catalog's defaults.
    pub fn starred(&self) -> Vec<String> {
        fonts::effective_starred(&self.fonts().starred.unwrap_or_default(), &self.families)
    }

    fn set_fonts(&self, fonts: fsettings::Fonts) -> Task<Message> {
        self.theme_call(ThemeCall::SetFonts(fonts))
    }

    fn page(&self) -> Page {
        self.nav.active_data::<Page>().copied().unwrap_or(Page::Appearance)
    }

    fn prefer_dark(&self) -> bool {
        self.theme.as_ref().map(|t| t.is_dark).unwrap_or(true)
    }

    fn load_document(&mut self, text: &str) {
        match ron::from_str::<ron::Value>(text) {
            Ok(doc) => {
                if !self.bindings_dirty {
                    self.bindings = Bindings::from_document(&doc);
                }
                self.config = Some(doc);
                // SEC3 §8: the write has come back; the configuration is
                // the truth again.
                let configured = self.configured_placement();
                self.applets_written.configured(&configured);
            }
            Err(e) => log::warn!("G6: the configuration document does not parse: {e}"),
        }
    }

    /// G7: the one manager call a committed slider value makes.
    fn send_draft(&mut self, key: DraftKey, v: f32) -> Task<Message> {
        match key {
            DraftKey::Config(path) => self.update(Message::SetNum(path, v as f64)),
            DraftKey::ShadowOpacity(focused) => {
                self.handle_theme(ThemeMsg::ShadowOpacity { focused, value: v })
            }
        }
    }

    fn config_set(&self, fragment: String) -> Task<Message> {
        log::info!("G6: ConfigManager.Set {fragment}");
        client::config_set(fragment, Message::Done)
    }

    fn theme_call(&self, call: ThemeCall) -> Task<Message> {
        log::info!("G6: ThemeManager {call:?}");
        client::theme(call, Message::Done)
    }

    /// C16: change one part of the active mode's hint and keep the rest as
    /// the provider last published it.
    fn set_hint(
        &self,
        enabled: Option<bool>,
        strength: Option<f32>,
        colour: Option<Option<fidl_camellia_settings::Color>>,
    ) -> Task<Message> {
        let now = self.theme.as_ref().map(|t| t.hint.clone()).unwrap_or_default();
        self.theme_call(ThemeCall::SetHint {
            prefer_dark: self.prefer_dark(),
            enabled: enabled.or(now.enabled).unwrap_or(true),
            strength: strength.or(now.strength).unwrap_or(0.03),
            colour: colour.unwrap_or(now.colour),
        })
    }

    fn customize(&self, fragment: String) -> Task<Message> {
        self.theme_call(ThemeCall::Customize { prefer_dark: self.prefer_dark(), fragment })
    }

    /// What a picker currently edits, as the provider last published it.
    fn picker_color(&self, key: PickerKey) -> Option<cosmic::iced::Color> {
        let rgb =
            |c: &fidl_camellia_settings::Color| cosmic::iced::Color::from_rgba(c.r, c.g, c.b, c.a);
        match key {
            PickerKey::Field(f) => self
                .builder
                .as_ref()
                .and_then(|b| f.current(b))
                .map(|c| cosmic::iced::Color::from_rgba(c.red, c.green, c.blue, c.alpha)),
            PickerKey::Shadow => self
                .theme
                .as_ref()
                .and_then(|t| t.chrome.shadow.as_ref())
                .and_then(|s| s.color.as_ref())
                .map(rgb),
            PickerKey::Desktop => {
                self.theme.as_ref().and_then(|t| t.chrome.desktop_bg.as_ref()).map(rgb)
            }
            // The override if set, else what the wallpaper gives.
            PickerKey::Hint => self
                .theme
                .as_ref()
                .and_then(|t| t.hint.colour.as_ref().or(t.hint.calculated.as_ref()))
                .map(rgb),
        }
    }

    /// Re-seed every picker that is not being edited from the published
    /// state, so a change made elsewhere shows on its button.
    fn refresh_pickers(&mut self) {
        for key in PickerKey::ALL {
            if self.pickers.get(&key).is_some_and(|m| m.get_is_active()) {
                continue;
            }
            let current = self.picker_color(key);
            self.pickers.insert(key, ColorPickerModel::new("Hex", "RGB", None, current));
        }
    }

    pub fn picker(&self, key: PickerKey) -> Option<&ColorPickerModel> {
        self.pickers.get(&key)
    }

    fn active_picker(&self) -> Option<PickerKey> {
        PickerKey::ALL.into_iter().find(|k| self.pickers.get(k).is_some_and(|m| m.get_is_active()))
    }

    /// Write a picked colour to wherever it belongs.
    fn apply_picked(&self, key: PickerKey, c: cosmic::iced::Color) -> Task<Message> {
        let srgba = cosmic_theme::palette::Srgba::new(c.r, c.g, c.b, c.a);
        match key {
            PickerKey::Field(f) => self.customize(f.set_fragment(srgba)),
            PickerKey::Shadow => {
                let mut s = self.shadow();
                s.color = Some(fidl_camellia_settings::Color { r: c.r, g: c.g, b: c.b, a: 1.0 });
                self.theme_call(ThemeCall::SetShadow { prefer_dark: self.prefer_dark(), shadow: s })
            }
            PickerKey::Hint => self.set_hint(
                None,
                None,
                Some(Some(fidl_camellia_settings::Color { r: c.r, g: c.g, b: c.b, a: 1.0 })),
            ),
            PickerKey::Desktop => self.theme_call(ThemeCall::SetDesktopBackground {
                prefer_dark: self.prefer_dark(),
                color: Some(fidl_camellia_settings::Color { r: c.r, g: c.g, b: c.b, a: 1.0 }),
            }),
        }
    }

    /// A12: `input.layouts` as the document has it (empty if it is missing).
    pub fn installed_layouts(&self) -> Vec<String> {
        self.config
            .as_ref()
            .and_then(|d| schema::get_string_list(d, schema::LAYOUTS_PATH))
            .unwrap_or_default()
    }

    /// A12: the shipped layouts not yet installed, in the shipped order.
    pub fn available_layouts(&self) -> Vec<(&'static str, &'static str)> {
        let installed = self.installed_layouts();
        camellia_layouts::LAYOUTS
            .iter()
            .copied()
            .filter(|(n, _)| !installed.iter().any(|i| i == n))
            .collect()
    }

    /// F9: the panel's applets as the page shows them: SEC3 §8, the last
    /// placement written until the configuration reports it back.
    pub fn applet_placement(&self) -> panel_applets::Placement {
        self.applets_written.shown(self.configured_placement())
    }

    /// F9: the panel's applets as the configuration places them.
    fn configured_placement(&self) -> panel_applets::Placement {
        panel_applets::Placement::read(self.config.as_ref(), &self.panel_installed)
    }

    /// SEC3 §8: write `placement` and show it at once.
    fn write_placement(&mut self, placement: panel_applets::Placement) -> Task<Message> {
        let fragment = placement.fragment();
        self.applets_written.wrote(placement);
        self.config_set(fragment)
    }

    pub fn applet_rows(&self) -> Vec<(panel_applets::Zone, Vec<panel_applets::Row>)> {
        self.applet_placement().rows(&self.panel_installed)
    }

    fn set_layouts(&self, list: &[String]) -> Task<Message> {
        self.config_set(schema::fragment(schema::LAYOUTS_PATH, &schema::literal_string_list(list)))
    }

    fn shadow(&self) -> fidl_camellia_settings::Shadow {
        self.theme.as_ref().and_then(|t| t.chrome.shadow.clone()).unwrap_or_default()
    }

    fn handle_fonts(&mut self, msg: FontsMsg) -> Task<Message> {
        match msg {
            FontsMsg::Choose { mono, index } => {
                let choice = match index {
                    0 => None,
                    i => self.font_options(mono).get(i - 1).map(|f| fsettings::FontChoice {
                        family: f.name.clone(),
                        weight: fonts::pick_weight(self.effective_font(mono).1, &f.weights),
                    }),
                };
                let mut fonts = self.fonts();
                if mono {
                    fonts.monospace = choice;
                } else {
                    fonts.interface = choice;
                }
                self.set_fonts(fonts)
            }
            FontsMsg::Weight { mono, index } => {
                let Some(&weight) = self.font_weights(mono).get(index) else { return Task::none() };
                let family = self.effective_font(mono).0;
                let mut fonts = self.fonts();
                let choice = Some(fsettings::FontChoice { family, weight });
                if mono {
                    fonts.monospace = choice;
                } else {
                    fonts.interface = choice;
                }
                self.set_fonts(fonts)
            }
            FontsMsg::Remove(file_name) => client::font_remove(file_name, Message::Done),
            FontsMsg::Hinting(hinting) => {
                let mut fonts = self.fonts();
                fonts.hinting = Some(hinting);
                self.set_fonts(fonts)
            }
            FontsMsg::Star(name) => {
                let mut fonts = self.fonts();
                fonts.starred = Some(fonts::toggle_star(&self.starred(), &name));
                self.set_fonts(fonts)
            }
        }
    }

    fn handle_keyboard(&mut self, msg: KeyboardMsg) -> Task<Message> {
        match msg {
            KeyboardMsg::LayoutMove(i, up) => {
                let mut list = self.installed_layouts();
                let j = if up { i.checked_sub(1) } else { Some(i + 1) };
                if let Some(j) = j.filter(|j| *j < list.len() && i < list.len()) {
                    list.swap(i, j);
                    return self.set_layouts(&list);
                }
            }
            KeyboardMsg::LayoutRemove(i) => {
                let mut list = self.installed_layouts();
                if list.len() > 1 && i < list.len() {
                    list.remove(i);
                    return self.set_layouts(&list);
                }
            }
            KeyboardMsg::LayoutAdd(j) => {
                let mut list = self.installed_layouts();
                if let Some((name, _)) = self.available_layouts().get(j) {
                    list.push(name.to_string());
                    return self.set_layouts(&list);
                }
            }
            KeyboardMsg::Mod(i, m, on) => {
                if let Some(b) = self.bindings.rows.get_mut(i) {
                    b.set(m, on);
                    self.bindings_dirty = true;
                }
            }
            KeyboardMsg::Key(i, k) => {
                if let Some(b) = self.bindings.rows.get_mut(i) {
                    b.key = k;
                    self.bindings_dirty = true;
                }
            }
            KeyboardMsg::Bind(slot) => {
                if self.bindings.row_for(&slot).is_none() {
                    self.bindings.rows.push(Binding::for_slot(&slot));
                    self.bindings_dirty = true;
                }
            }
            KeyboardMsg::Apply => {
                if let Some(problem) = self.bindings.problem() {
                    self.status = Some(problem);
                    return Task::none();
                }
                self.bindings_dirty = false;
                return self.config_set(self.bindings.to_fragment());
            }
            KeyboardMsg::Revert => {
                self.bindings_dirty = false;
                if let Some(doc) = &self.config {
                    self.bindings = Bindings::from_document(doc);
                }
            }
        }
        Task::none()
    }

    fn handle_theme(&mut self, msg: ThemeMsg) -> Task<Message> {
        match msg {
            ThemeMsg::SetMode(prefer_dark) => self.theme_call(ThemeCall::SetMode { prefer_dark }),
            ThemeMsg::SelectTheme { dark, index } => {
                let names: Vec<&String> =
                    self.themes.iter().filter(|(_, d)| *d == dark).map(|(n, _)| n).collect();
                let Some(name) = names.get(index) else { return Task::none() };
                let name = (*name).clone();
                self.theme_call(if dark {
                    ThemeCall::SelectDark(name)
                } else {
                    ThemeCall::SelectLight(name)
                })
            }
            ThemeMsg::Accent(i) => {
                let Some(b) = &self.builder else { return Task::none() };
                let swatches = theme_edit::accent_swatches(b);
                let Some(s) = swatches.get(i) else { return Task::none() };
                self.customize(ColorField::Accent.set_fragment(s.color))
            }
            ThemeMsg::ColorClear(field) => self.customize(field.clear_fragment()),
            ThemeMsg::ActivePicker(update) => match self.active_picker() {
                Some(key) => self.handle_theme(ThemeMsg::Picker(key, update)),
                None => Task::none(),
            },
            ThemeMsg::Picker(key, update) => {
                let Some(model) = self.pickers.get_mut(&key) else { return Task::none() };
                if matches!(update, ColorPickerUpdate::ActionFinished) {
                    return Task::none();
                }
                let applied = matches!(update, ColorPickerUpdate::AppliedColor);
                let reset = matches!(update, ColorPickerUpdate::Reset);
                let _ = model.update::<Message>(update);
                let active = model.get_is_active();
                let picked = model.get_applied_color();
                self.core.set_show_context(active);
                if reset {
                    return match key {
                        PickerKey::Field(f) => self.customize(f.clear_fragment()),
                        PickerKey::Shadow => self.apply_picked(key, cosmic::iced::Color::BLACK),
                        PickerKey::Desktop => self.theme_call(ThemeCall::SetDesktopBackground {
                            prefer_dark: self.prefer_dark(),
                            color: None,
                        }),
                        PickerKey::Hint => self.set_hint(None, None, Some(None)),
                    };
                }
                if applied {
                    if let Some(c) = picked {
                        return self.apply_picked(key, c);
                    }
                }
                Task::none()
            }
            ThemeMsg::CloseDrawer => {
                for m in self.pickers.values_mut() {
                    if m.get_is_active() {
                        let _ = m.update::<Message>(ColorPickerUpdate::Cancel);
                    }
                }
                self.core.set_show_context(false);
                Task::none()
            }
            ThemeMsg::Roundness(i) => {
                let Some(r) = theme_edit::ROUNDNESS.get(i) else { return Task::none() };
                self.customize(theme_edit::roundness_fragment(*r))
            }
            ThemeMsg::Density(i) => {
                let Some(d) = theme_edit::DENSITY.get(i) else { return Task::none() };
                self.customize(theme_edit::density_fragment(*d))
            }
            ThemeMsg::ThemeGap { outer, px } => {
                let Some(b) = &self.builder else { return Task::none() };
                let (o, i) = b.gaps;
                let (o, i) = if outer { (px, i) } else { (o, px) };
                self.customize(theme_edit::gaps_fragment(o, i))
            }
            ThemeMsg::ActiveHint(px) => self.customize(theme_edit::active_hint_fragment(px)),
            ThemeMsg::ResetCustom => {
                self.theme_call(ThemeCall::ResetCustomizations { prefer_dark: self.prefer_dark() })
            }
            ThemeMsg::ShadowMargin(m) => {
                let mut s = self.shadow();
                s.margin = Some(m);
                self.theme_call(ThemeCall::SetShadow { prefer_dark: self.prefer_dark(), shadow: s })
            }
            ThemeMsg::ShadowOffset(o) => {
                let mut s = self.shadow();
                s.offset_y = Some(o);
                self.theme_call(ThemeCall::SetShadow { prefer_dark: self.prefer_dark(), shadow: s })
            }
            ThemeMsg::ShadowOpacity { focused, value } => {
                let mut s = self.shadow();
                if focused {
                    s.opacity_focused = Some(value);
                } else {
                    s.opacity_unfocused = Some(value);
                }
                self.theme_call(ThemeCall::SetShadow { prefer_dark: self.prefer_dark(), shadow: s })
            }
            ThemeMsg::HintEnabled(on) => self.set_hint(Some(on), None, None),
            ThemeMsg::HintStrength(p) => self.set_hint(None, Some(p as f32 / 100.0), None),
            ThemeMsg::HintAuto => self.set_hint(None, None, Some(None)),
            ThemeMsg::DesktopFollowTheme => self.theme_call(ThemeCall::SetDesktopBackground {
                prefer_dark: self.prefer_dark(),
                color: None,
            }),
            ThemeMsg::BarGap(px) => self.theme_call(ThemeCall::SetBarMenuGap(px)),
        }
    }
}

/// The page-scoped reset: every row of `page` editable by this account back to
/// its packaged default. Returns one or more RON fragments (`Keyboard` emits a
/// second fragment for the three keybinding maps so `MAP_PATHS` replaces them
/// cleanly).
fn page_reset_fragments(page: Page, admin: bool) -> Vec<String> {
    let Ok(defaults) = ron::from_str::<ron::Value>(DEFAULTS) else { return Vec::new() };
    let mut parts = Vec::new();
    for row in schema::rows_for(page) {
        if !admin && schema::is_machine_key(row.path) {
            continue;
        }
        let lit = match row.kind {
            Kind::Bool => schema::get_bool(&defaults, row.path).map(schema::literal_bool),
            Kind::U32 { .. } => {
                schema::get_f64(&defaults, row.path).map(|v| format!("{}", v as u32))
            }
            Kind::F32 { .. } => {
                schema::get_f64(&defaults, row.path).map(|v| schema::literal_f32(v as f32))
            }
            Kind::AutoF32 { .. } => match schema::get_f64(&defaults, row.path) {
                Some(v) => Some(schema::literal_f32(v as f32)),
                None => schema::get_string(&defaults, row.path).map(|s| schema::literal_string(&s)),
            },
            Kind::Enum(_) => {
                schema::get_string(&defaults, row.path).map(|s| schema::literal_string(&s))
            }
        };
        if let Some(lit) = lit {
            parts.push(schema::fragment(row.path, &lit));
        }
    }
    // G5: the wallpapers have a custom editor rather than a `Kind`, and reset
    // with the Wallpaper & Desktop page -- both modes.
    if page == Page::Wallpaper {
        for path in [schema::WALLPAPER_DARK_PATH, schema::WALLPAPER_LIGHT_PATH] {
            if let Some(name) = schema::get_string(&defaults, path) {
                parts.push(schema::fragment(path, &schema::literal_string(&name)));
            }
        }
    }
    // A12: the installed layouts reset with the Keyboard page.
    if page == Page::Keyboard {
        if let Some(list) = schema::get_string_list(&defaults, schema::LAYOUTS_PATH) {
            parts.push(schema::fragment(schema::LAYOUTS_PATH, &schema::literal_string_list(&list)));
        }
    }
    // F9: the panel's applets reset with the Dock & Panel page (installed
    // applets turned off come back).
    if page == Page::DockPanel {
        parts.push(panel_applets::Placement::read(Some(&defaults), &[]).fragment());
    }
    parts.extend(intl::reset_fragments(page, &defaults, admin));
    let mut out = Vec::new();
    if !parts.is_empty() {
        out.push(merge_fragments(&parts));
    }
    if page == Page::Keyboard {
        out.push(Bindings::from_document(&defaults).to_fragment());
    }
    out
}

/// Merge single-key fragments into one RON document.
fn merge_fragments(parts: &[String]) -> String {
    let mut acc = ron::Value::Map(ron::Map::new());
    for p in parts {
        if let Ok(v) = ron::from_str::<ron::Value>(p) {
            acc = merge(&acc, &v);
        }
    }
    emit(&acc)
}

fn merge(base: &ron::Value, over: &ron::Value) -> ron::Value {
    match (base, over) {
        (ron::Value::Map(b), ron::Value::Map(o)) => {
            let mut out = b.clone();
            for (k, v) in o.iter() {
                let merged = match out.get(k) {
                    Some(existing) => merge(existing, v),
                    None => v.clone(),
                };
                out.insert(k.clone(), merged);
            }
            ron::Value::Map(out)
        }
        _ => over.clone(),
    }
}

/// Write a struct-shaped value as a RON struct (`(k: v)`), which is what the
/// provider's merge expects at every level of a config fragment.
fn emit(v: &ron::Value) -> String {
    match v {
        ron::Value::Map(m) => {
            let fields: Vec<String> = m
                .iter()
                .map(|(k, v)| {
                    let key = match k {
                        ron::Value::String(s) => s.clone(),
                        other => emit(other),
                    };
                    format!("{key}: {}", emit(v))
                })
                .collect();
            format!("({})", fields.join(", "))
        }
        ron::Value::Bool(b) => b.to_string(),
        ron::Value::Number(n) => {
            let f = n.into_f64();
            if f.fract() == 0.0
                && f.abs() < 1e9
                && matches!(
                    n,
                    ron::Number::I8(_)
                        | ron::Number::I16(_)
                        | ron::Number::I32(_)
                        | ron::Number::I64(_)
                        | ron::Number::U8(_)
                        | ron::Number::U16(_)
                        | ron::Number::U32(_)
                        | ron::Number::U64(_)
                )
            {
                format!("{}", f as i64)
            } else {
                schema::literal_f32(f as f32)
            }
        }
        ron::Value::String(s) => format!("{s:?}"),
        ron::Value::Seq(items) => {
            format!("[{}]", items.iter().map(emit).collect::<Vec<_>>().join(", "))
        }
        ron::Value::Option(Some(inner)) => format!("Some({})", emit(inner)),
        ron::Value::Option(None) => "None".into(),
        ron::Value::Char(c) => format!("{c:?}"),
        ron::Value::Unit => "()".into(),
        ron::Value::Bytes(_) => "\"\"".into(),
    }
}

const DEFAULTS: &str = include_str!("../../camellia_settings/data/defaults.ron");

/// Build the `background` RON fragment for a unified wallpaper selection.
/// `dark: None, light: None` clears both modes to the solid desktop colour;
/// `Some(name)` updates the specified mode(s).
fn wallpaper_choice_fragment(dark: Option<&str>, light: Option<&str>) -> String {
    match (dark, light) {
        (None, None) => "(background: (wallpaper_dark: \"\", wallpaper_light: \"\"))".into(),
        (Some(d), Some(l)) => format!(
            "(background: (wallpaper_dark: {}, wallpaper_light: {}))",
            schema::literal_string(d),
            schema::literal_string(l)
        ),
        (Some(d), None) => format!("(background: (wallpaper_dark: {}))", schema::literal_string(d)),
        (None, Some(l)) => {
            format!("(background: (wallpaper_light: {}))", schema::literal_string(l))
        }
    }
}

/// G5: the bundled set, from the routed `wallpapers` directory. Read once:
/// the set is packaged, so it cannot change while the app runs.
fn load_wallpapers() -> Vec<camellia_wallpapers::Entry> {
    let path =
        format!("{}/{}", camellia_wallpapers::WALLPAPERS_DIR, camellia_wallpapers::INDEX_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => match camellia_wallpapers::parse_index(&text) {
            Ok(index) => index,
            Err(e) => {
                log::warn!("G6: {path} does not parse ({e}); no wallpapers to choose from");
                Vec::new()
            }
        },
        Err(e) => {
            log::warn!("G6: cannot read {path} ({e}); no wallpapers to choose from");
            Vec::new()
        }
    }
}

impl Application for App {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.Settings";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        core.set_header_title(fl!("settings"));
        // P7b: the library pump (Settings > Apps), as the launcher's.
        camellia_apps::watch::start("P7b");
        let mut nav = nav_bar::Model::default();
        for page in Page::ALL {
            let mut entity = nav.insert();
            entity = entity
                .text(page.title())
                .icon(cosmic::widget::icon::from_name(page.icon()).size(16))
                .data(page);
            if page == Page::Appearance {
                entity.activate();
            }
        }
        client::start();
        let app = App {
            core,
            nav,
            config: None,
            theme: None,
            builder: None,
            themes: Vec::new(),
            pickers: BTreeMap::new(),
            bindings: Bindings::default(),
            bindings_dirty: false,
            status: None,
            admin: false,
            accounts: accounts::Accounts::default(),
            apps: apps::Apps::default(),
            confirm_reset: false,
            wallpapers: load_wallpapers(),
            families: Vec::new(),
            installed: Vec::new(),
            panel_installed: Vec::new(),
            applets_written: Default::default(),
            chooser: None,
            drafts: Drafts::default(),
        };
        (app, Task::none())
    }

    fn nav_model(&self) -> Option<&nav_bar::Model> {
        Some(&self.nav)
    }

    fn on_nav_select(&mut self, id: nav_bar::Id) -> Task<Message> {
        self.nav.activate(id);
        self.close_chooser();
        self.status = None;
        // P7: the Apps page reads the permissions afresh each time it opens.
        if self.nav.active_data::<Page>() == Some(&Page::Apps) {
            return apps_request(apps::Request::Load);
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let events = client::subscription().map(|e| Message::Event(Box::new(e)));
        // P7b: the library, for each app's file types and the defaults.
        let library = Subscription::run(camellia_apps::watch::events)
            .map(|l| Message::Apps(apps::Msg::Library(l)));
        let events = Subscription::batch([events, library]);
        if !self.drafts.has_outstanding() {
            return events;
        }
        let flush = cosmic::iced::time::every(std::time::Duration::from_millis(drafts::FLUSH_MS))
            .map(|_| Message::FlushDrafts);
        Subscription::batch([events, flush])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Nav(id) => return self.on_nav_select(id),
            Message::Event(event) => match *event {
                // A redraw is all it takes.
                Event::Time => {}
                Event::Config(text) => {
                    self.drafts.published(true);
                    self.load_document(&text);
                }
                Event::Theme(state) => {
                    self.drafts.published(false);
                    let state = *state;
                    match ron::from_str::<ThemeBuilder>(&state.builder) {
                        Ok(b) => self.builder = Some(b),
                        Err(e) => log::warn!("G6: the builder document does not parse: {e}"),
                    }
                    self.theme = Some(state);
                    self.refresh_pickers();
                }
                Event::Themes(list) => self.themes = list,
                Event::Families(list) => self.families = list,
                Event::Installed(list) => self.installed = list,
                Event::Me(me) => {
                    self.admin = me.as_ref().is_none_or(|m| m.admin);
                    self.accounts.me = me;
                }
                Event::AccountList(rows) => self.accounts.list = rows,
            },
            Message::Apps(msg) => {
                if let apps::Msg::Library(library) = &msg {
                    self.panel_installed = panel_applets::installed_in(library);
                }
                if let Some(request) = self.apps.update(msg) {
                    return apps_request(request);
                }
            }
            Message::Accounts(msg) => {
                if let Some(request) = self.accounts.update(msg) {
                    return client::accounts_request(request, |r| {
                        Message::Accounts(accounts::Msg::Done(r))
                    });
                }
            }
            Message::Theme(msg) => return self.handle_theme(msg),
            Message::Fonts(msg) => return self.handle_fonts(msg),
            Message::Keyboard(msg) => return self.handle_keyboard(msg),
            Message::Intl(msg) => return self.handle_intl(msg),
            Message::Done(Ok(())) => self.status = None,
            Message::Done(Err(e)) => {
                self.drafts.failed();
                // SEC3 §8: a refused write is not waited for.
                self.applets_written.failed();
                log::warn!("G6: a settings call failed: {e}");
                self.status = Some(e);
            }
            Message::SetAuto(path) => {
                self.drafts.clear(DraftKey::Config(path));
                return self
                    .config_set(schema::fragment(path, &schema::literal_string(schema::AUTO)));
            }
            Message::SetBool(path, v) => {
                return self.config_set(schema::fragment(path, &schema::literal_bool(v)));
            }
            Message::SetNum(path, v) => {
                let row = schema::ROWS.iter().find(|r| r.path == path);
                let lit = match row.map(|r| r.kind) {
                    Some(Kind::F32 { .. } | Kind::AutoF32 { .. }) => schema::literal_f32(v as f32),
                    _ => format!("{}", v.round() as i64),
                };
                return self.config_set(schema::fragment(path, &lit));
            }
            Message::Draft(key, v) => self.drafts.set(key, v, std::time::Instant::now()),
            Message::Commit(key) => {
                if let Some(v) = self.drafts.commit(key) {
                    return self.send_draft(key, v);
                }
            }
            Message::FlushDrafts => {
                let sends: Vec<_> = self
                    .drafts
                    .flush(std::time::Instant::now())
                    .into_iter()
                    .map(|(k, v)| self.send_draft(k, v))
                    .collect();
                return Task::batch(sends);
            }
            Message::SetEnum(path, i) => {
                let Some(row) = schema::ROWS.iter().find(|r| r.path == path) else {
                    return Task::none();
                };
                let Kind::Enum(options) = row.kind else { return Task::none() };
                let Some(v) = options.get(i) else { return Task::none() };
                return self.config_set(schema::fragment(path, &schema::literal_string(v)));
            }
            Message::DoubleClickStop(i) => {
                let ms = schema::DOUBLE_CLICK_STOPS[(i as usize).min(2)];
                return self.config_set(schema::fragment("input.double_click_ms", &ms.to_string()));
            }
            Message::WallpaperChoice { dark, light } => {
                return self
                    .config_set(wallpaper_choice_fragment(dark.as_deref(), light.as_deref()));
            }
            Message::AppletOn(name, on) => {
                let mut p = self.applet_placement();
                p.toggle(&name, on, &self.panel_installed);
                return self.write_placement(p);
            }
            Message::AppletShift(name, up) => {
                let mut p = self.applet_placement();
                p.shift(&name, up);
                return self.write_placement(p);
            }
            Message::ResetPage(Page::Fonts) => {
                return self.set_fonts(fsettings::Fonts::default());
            }
            Message::ResetPage(page) => {
                if page == Page::Keyboard {
                    self.bindings_dirty = false;
                }
                let tasks: Vec<_> = page_reset_fragments(page, self.admin)
                    .into_iter()
                    .map(|f| self.config_set(f))
                    .collect();
                if !tasks.is_empty() {
                    return Task::batch(tasks);
                }
            }
            Message::ResetAll => self.confirm_reset = true,
            Message::ConfirmResetAll(yes) => {
                self.confirm_reset = false;
                if yes {
                    self.bindings_dirty = false;
                    return client::config_reset(Message::Done);
                }
            }
        }
        Task::none()
    }

    /// The active colour picker, in the context drawer -- where
    /// cosmic-settings shows its own.
    /// U7: the Accounts page's dialogs.
    fn dialog(&self) -> Option<Element<'_, Message>> {
        // P7b: the Apps page's uninstall question.
        if let Some(d) = self.apps.dialog() {
            return Some(d.map(Message::Apps));
        }
        self.accounts.dialog().map(|e| e.map(Message::Accounts))
    }

    fn context_drawer(&self) -> Option<cosmic::app::context_drawer::ContextDrawer<'_, Message>> {
        if !self.core.window.show_context {
            return None;
        }
        if let Some(chooser) = &self.chooser {
            return Some(chooser.view());
        }
        let key = self.active_picker()?;
        let model = self.pickers.get(&key)?;
        let picker = model
            .builder(|u| Message::Theme(ThemeMsg::ActivePicker(u)))
            .reset_label(match key {
                PickerKey::Field(_) => fl!("automatic"),
                PickerKey::Shadow => fl!("black"),
                PickerKey::Desktop => fl!("follow-theme"),
                PickerKey::Hint => fl!("auto"),
            })
            .save_label(fl!("apply"))
            .cancel_label(fl!("cancel"))
            .build(fl!("recent-colours"), fl!("copy-to-clipboard"), fl!("copied-to-clipboard"));
        Some(
            cosmic::app::context_drawer::context_drawer(
                picker,
                Message::Theme(ThemeMsg::CloseDrawer),
            )
            .title(key.title()),
        )
    }

    fn view(&self) -> Element<'_, Message> {
        pages::view(self, self.page())
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_settings_app"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_settings_app starting");
    winit_fuchsia_runtime::bootstrap().await?;
    let settings = Settings::default().size(cosmic::iced::Size::new(900.0, 900.0));
    cosmic::app::run::<App>(settings, ())?;
    Ok(())
}

/// P7: sends one Settings > Apps request.
fn apps_request(request: apps::Request) -> Task<Message> {
    client::apps_request(request, |request, r| Message::Apps(apps::Msg::Answered(request, r)))
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn a_paired_wallpaper_sets_both_modes() {
        let read = |f: &str| -> (Option<String>, Option<String>) {
            let v: ron::Value = ron::from_str(f).unwrap_or_else(|e| panic!("{f}: {e}"));
            (
                schema::get_string(&v, schema::WALLPAPER_DARK_PATH),
                schema::get_string(&v, schema::WALLPAPER_LIGHT_PATH),
            )
        };
        let s = |v: &str| Some(v.to_string());
        assert_eq!(
            read(&wallpaper_choice_fragment(Some("f-d"), Some("f-l"))),
            (s("f-d"), s("f-l"))
        );
        assert_eq!(read(&wallpaper_choice_fragment(Some("amber"), None)), (s("amber"), None));
        assert_eq!(read(&wallpaper_choice_fragment(None, Some("drool"))), (None, s("drool")));
        assert_eq!(read(&wallpaper_choice_fragment(None, None)), (s(""), s("")));
    }

    #[test]
    fn a_page_reset_is_one_parsable_fragment_at_the_defaults() {
        let f = page_reset_fragments(Page::Input, true).pop().unwrap();
        let v: ron::Value = ron::from_str(&f).unwrap_or_else(|e| panic!("{f}: {e}"));
        assert_eq!(schema::get_f64(&v, "input.double_click_ms"), Some(400.0));

        // Keyboard reset resets modifier, layouts, AND all three shortcut maps.
        let kb = page_reset_fragments(Page::Keyboard, true);
        assert_eq!(kb.len(), 2);
        let k0: ron::Value = ron::from_str(&kb[0]).unwrap();
        assert_eq!(schema::get_string(&k0, "mod_key").as_deref(), Some("LEFTALT"));
        assert_eq!(schema::get_string_list(&k0, schema::LAYOUTS_PATH).unwrap(), vec!["us", "gr"]);
        let k1: ron::Value = ron::from_str(&kb[1]).unwrap();
        assert!(schema::get(&k1, "keybindings").is_some());
        assert!(schema::get(&k1, "tiling_keybindings").is_some());
        assert!(schema::get(&k1, "floating_keybindings").is_some());

        // Display reset includes scale for admins, skips machine keys for standard users.
        let d_admin: ron::Value =
            ron::from_str(&page_reset_fragments(Page::Display, true)[0]).unwrap();
        assert_eq!(schema::get_f64(&d_admin, "scale.factor"), Some(1.35));
        let d_std: ron::Value =
            ron::from_str(&page_reset_fragments(Page::Display, false)[0]).unwrap();
        assert_eq!(schema::get_f64(&d_std, "scale.factor"), None);
        assert_eq!(schema::get_f64(&d_std, "lock.idle_minutes"), Some(5.0));

        let w: ron::Value = ron::from_str(&page_reset_fragments(Page::Wallpaper, true)[0]).unwrap();
        assert_eq!(
            schema::get_string(&w, schema::WALLPAPER_DARK_PATH).as_deref(),
            Some("camellia-dark")
        );
        assert_eq!(
            schema::get_string(&w, schema::WALLPAPER_LIGHT_PATH).as_deref(),
            Some("camellia-light")
        );
    }

    #[test]
    fn merged_fragments_emit_as_nested_structs() {
        let out = merge_fragments(&[
            "(layout: (inner_gap: 1))".into(),
            "(layout: (outer_gap: 2))".into(),
            "(mod_key: \"X\")".into(),
        ]);
        let v: ron::Value = ron::from_str(&out).unwrap();
        assert_eq!(schema::get_f64(&v, "layout.inner_gap"), Some(1.0));
        assert_eq!(schema::get_f64(&v, "layout.outer_gap"), Some(2.0));
        assert_eq!(schema::get_string(&v, "mod_key").as_deref(), Some("X"));
        assert!(out.starts_with('('), "a struct, not a map: {out}");
    }
}
