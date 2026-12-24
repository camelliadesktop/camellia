// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Live configuration and theme application, plus keyboard-layout persistence.

use anyhow::{Context, Error};
use fidl_camellia_settings as fsettings;
use log::{info, warn};

use crate::wm::*;

impl CamelliaWm {
    /// Apply a configuration document (RON, `AppConfig`'s schema).
    ///
    /// Called once at bring-up with the provider's first snapshot (or the
    /// compiled-in defaults) and again on every `ConfigUpdated`. A document
    /// that does not parse is refused whole: the previous configuration
    /// stays, because half a configuration is worse than the last good one.
    pub(crate) fn apply_config_text(&mut self, text: &str) -> Result<(), Error> {
        let parsed = AppConfig::from_ron(text)
            .map_err(|e| anyhow::anyhow!("{e}"))
            .context("the configuration document does not parse")?;
        self.base_config = parsed;
        self.reapply_config()
    }

    /// G3: a new theme from the provider. The chrome table overlays the
    /// configuration's `theme` values, so every consumer downstream of
    /// `reapply_config` -- the corner mask, the ring and shadow textures, the
    /// palette, the gaps, the shell backdrops -- follows without knowing a
    /// theme exists. The configuration's own `theme` keys remain the
    /// **fallback** for a desktop with no provider.
    pub(crate) fn apply_theme(
        &mut self,
        chrome: fsettings::Chrome,
        fonts: Option<fsettings::Fonts>,
    ) -> Result<(), Error> {
        self.visuals.theme_chrome = Some(chrome);
        self.visuals.theme_fonts = fonts;
        self.reapply_config()
    }

    /// Re-derive everything from the last configuration document and the
    /// last theme, in that order: theme over config, then G1's scale, then
    /// every consumer.
    fn reapply_config(&mut self) -> Result<(), Error> {
        let mut parsed = self.base_config.clone();
        if let Some(chrome) = &self.visuals.theme_chrome {
            overlay_theme(&mut parsed, chrome);
        }

        // G1. The scale is fixed for the session (design D4): a chrome tile is
        // allocated once at insert, so growing `title_bar_height` live clips
        // the strip until the window reopens (C2 §9), and an application read
        // its own scale once at bootstrap. So a changed factor is reported and
        // refused, and the rest of the file still reloads normally.
        let requested = parsed.scale.ui_scale();
        if requested != self.ui_scale {
            warn!(
                "G1: [scale] factor changed {} -> {}; restart the session to apply. The rest of \
                 the config is reloaded.",
                self.ui_scale.get(),
                requested.get()
            );
        }
        self.content_mode = parsed.scale.mode();
        // Design units -> device pixels, once, here. Everything below this
        // line reads `self.config` and is written as if G1 did not exist.
        crate::config::clamp_band_metrics(&mut parsed);
        scale_config_in_place(&mut parsed, self.ui_scale);
        self.config = parsed;
        self.inspect.record_theme(
            self.visuals.theme_chrome.as_ref().and_then(|c| c.is_dark).unwrap_or(true),
            &self.config.theme.background_color,
            &self.config.theme.focused_color,
            self.config.theme.shadow_margin,
            self.config.theme.shadow_opacity_focused,
        );
        // C17.
        if let Err(e) = self.reapply_popup_opacity() {
            warn!("C17: popup opacity not applied: {e:#}");
        }

        // A12: the installed layouts. The active one survives a reorder and
        // moves to the first when it is removed.
        let (moved, unknown) = self.kbd.layouts.reconfigure(&self.config.input.layouts);
        for name in unknown {
            warn!("A12: input.layouts names no shipped layout {name:?}; ignored");
        }
        if moved {
            info!("A12: active layout is now {}", self.kbd.layouts.active().name);
            self.kbd.compose.clear();
            self.persist_layout();
        }
        self.publish_layout();

        // Apply config to chrome parameters
        self.chrome.title_bar_height = self.config.theme.title_bar_height;
        self.chrome.close_button_size = self.config.theme.close_button_size;
        self.chrome.control_icon_size = self.config.theme.control_icon_size;
        self.chrome.close_button_inset = self.config.theme.close_button_inset;
        self.chrome.control_spacing = self.config.theme.control_spacing;
        self.chrome.title_padding = self.config.theme.title_padding;
        self.chrome.csd_drag_band = self.config.theme.csd_drag_band;
        self.chrome.corner_radius = self.config.theme.corner_radius;
        self.chrome.floating_border = self.config.theme.floating_border;
        // C2: regenerate the corner mask for the new radius. Once per reload,
        // not once per tile -- every titlebar shares the one mask. The radius
        // is already in device pixels: G1 scales the config once, above, which
        // is why the seam C2 left here is called with 1.0 and stays that way.
        self.visuals.corner_mask = crate::render::corners::quadrant_mask(
            crate::render::corners::scaled_radius(self.chrome.corner_radius, 1.0),
        );
        // C3: the shadow follows C2's radius, so both are re-derived here. The
        // texture is re-blurred **in place** in the buffer that was sized for
        // the largest permitted shape, which is what lets a theme reload avoid
        // re-creating every window's eight images; `refresh_shadows` below then
        // re-applies the slices, which is transform work.
        self.chrome.shadow_offset_y = self.config.theme.shadow_offset_y;
        let shadow_geom = crate::render::shadow::clamp_geometry(
            self.config.theme.shadow_margin,
            self.chrome.corner_radius,
            self.chrome.shadow_offset_y,
        );
        let shadow_color = parse_hex_color(&self.config.theme.shadow_color).unwrap_or_else(|| {
            warn!("Failed to parse shadow_color: {:?}", self.config.theme.shadow_color);
            crate::chrome::Rgba { r: 0, g: 0, b: 0, a: 255 }
        });
        if let Some(tex) = self.visuals.shadow_texture.as_mut() {
            if !tex.raster(shadow_geom, shadow_color, self.chrome.shadow_offset_y) {
                warn!(
                    "C3: shadow geometry {shadow_geom:?} exceeds the allocated texture; keeping the previous one"
                );
            }
        }
        self.visuals.shadow_geometry = shadow_geom;
        self.visuals.shadow_refresh_pending = true;
        // A8 phase 3: the popup shadow has its own radius (libcosmic's
        // `radius_m`, not C2's window radius) and its own texture; it followed
        // the theme nowhere until G3 made the radius a theme value, and a
        // popup under a small-radius theme would have kept a 16 px shadow arc around a
        // 2 px client corner -- C6 §10's crescent, on every menu.
        let popup_geom = crate::render::shadow::clamp_geometry(
            self.config.theme.shadow_margin,
            self.config.theme.popup_corner_radius,
            self.chrome.shadow_offset_y,
        );
        if let Some(tex) = self.popups.shadow_texture.as_mut() {
            if !tex.raster(popup_geom, shadow_color, self.chrome.shadow_offset_y) {
                warn!(
                    "A8: popup shadow geometry {popup_geom:?} exceeds the allocated texture; keeping the previous one"
                );
            }
        }
        self.popups.shadow_geometry = popup_geom;
        // C5: the ring follows C2's radius too, and re-draws in the same
        // already-allocated buffer for the same reason.
        self.chrome.ring_width = self.config.theme.ring_width;
        let ring_style = crate::render::ring::RingStyle::new(
            self.config.theme.ring_width,
            self.chrome.corner_radius,
        );
        let ring_focused =
            parse_hex_color(&self.config.theme.ring_focused_color).unwrap_or_else(|| {
                warn!(
                    "Failed to parse ring_focused_color: {:?}",
                    self.config.theme.ring_focused_color
                );
                crate::chrome::Rgba::opaque(0xcb, 0xa6, 0xf7)
            });
        let ring_muted =
            parse_hex_color(&self.config.theme.ring_muted_color).unwrap_or_else(|| {
                warn!("Failed to parse ring_muted_color: {:?}", self.config.theme.ring_muted_color);
                crate::chrome::Rgba::opaque(0x45, 0x47, 0x5a)
            });
        if let Some(tex) = self.visuals.ring_texture.as_mut() {
            if !tex.raster(ring_style, ring_focused, ring_muted) {
                warn!(
                    "C5: ring style {ring_style:?} exceeds the allocated texture; keeping the previous one"
                );
            }
        }
        self.visuals.ring_style = ring_style;
        self.visuals.ring_refresh_pending = true;
        // C8: the hover chip follows the theme too -- its colour is
        // `icon_button.hover`, its size the (scaled) button, its radius
        // `radius_xl`. One small raster into the shared buffer; the placed
        // images are views of it and need no touch.
        let chip_style = self.chip_style();
        if let Some(tex) = self.visuals.chip_texture.as_mut() {
            if !tex.raster(chip_style) {
                warn!(
                    "C8: chip size {} exceeds the allocated texture; keeping the previous one",
                    chip_style.size
                );
            }
        }
        // C7: the grab-band inflation and the hover hysteresis are live-
        // reloadable like every other theme value, because both are feel
        // parameters people will want to tune without a rebuild (A4).
        self.chrome.grab_margin = self.config.theme.grab_margin;
        self.chrome.grab_outset = self.config.theme.grab_outset;
        self.chrome.grab_top_inset = self.config.theme.grab_top_inset;
        self.chrome.corner_reach = self.config.theme.corner_reach;
        self.chrome.hover_hysteresis = self.config.theme.hover_hysteresis;
        // D1/D6: reduced motion. A scale *change* applies to tweens started
        // from here on -- in-flight motion finishes at its original speed, so
        // 1.0 -> 5.0 does not lurch. Turning motion **off** is the exception
        // (D6 §4): someone asking not to see motion means the motion on screen
        // too, so every live tween is finished at its target. They complete
        // through the normal `done` path, which is what keeps a closing
        // window's viewport release and a minimize's park firing exactly once.
        let motion = self.config.animations.motion_scale();
        self.motion.tweener.set_motion_scale(motion);
        if motion == 0.0 && self.motion.tweener.len() > 0 {
            let at = crate::render::animate::Timestamp::from_nanos(
                zx::MonotonicInstant::get().into_nanos(),
            );
            self.motion.tweener.finish_all(at);
            self.queue_present();
        }
        // D7: pointer resampling is a feel parameter, so it is live-tunable
        // (and live-disable-able) like the rest of A4's config.
        self.pointer.resample_cfg = self.config.input.resample_config();
        // G4b: the pointer size redraws the atlas off the loop (the old one
        // stays on screen until the new one is ready); turning hide-while-
        // typing off shows a cursor it had hidden.
        if let Some(cursor) = self.pointer.cursor.as_mut() {
            cursor.begin_rebuild(
                self.config.input.pointer_size(),
                &self.flatland,
                &self.allocator,
                &mut self.id_generator,
                self.internal_sender.clone(),
            );
        }
        if !self.config.input.hide_pointer_while_typing && self.pointer.hidden_by_typing {
            self.pointer.hidden_by_typing = false;
            self.update_cursor();
        }

        // Apply gaps to every workspace, then apply the configured workspace
        // count (A9); new workspaces inherit the gaps just set.
        self.model.set_gaps(self.config.layout.inner_gap, self.config.layout.outer_gap);
        self.model.set_count(self.config.workspaces.count.max(1) as usize);

        // The desktop backdrop. Sized in `layout_tiles`, which is the one place
        // that knows the current display rect.
        match parse_hex_color(&self.config.theme.background_color) {
            Some(bg) => self.backdrop.desktop_color = bg,
            None => {
                warn!("Failed to parse background_color: {:?}", self.config.theme.background_color)
            }
        }

        // Apply parsed colors to the palette
        if let Some(focused) = parse_hex_color(&self.config.theme.focused_color) {
            self.visuals.chrome_layer.palette.focused = focused;
        } else {
            warn!("Failed to parse focused_color: {:?}", self.config.theme.focused_color);
        }
        if let Some(unfocused) = parse_hex_color(&self.config.theme.unfocused_color) {
            self.visuals.chrome_layer.palette.unfocused = unfocused;
        } else {
            warn!("Failed to parse unfocused_color: {:?}", self.config.theme.unfocused_color);
        }
        if let Some(accent) = parse_hex_color(&self.config.theme.control_accent_color) {
            self.visuals.chrome_layer.palette.control_accent = accent;
        } else {
            warn!(
                "Failed to parse control_accent_color: {:?}",
                self.config.theme.control_accent_color
            );
        }
        if let Some(close_btn) = parse_hex_color(&self.config.theme.close_button_color) {
            self.visuals.chrome_layer.palette.close_button = close_btn;
        } else {
            warn!("Failed to parse close_button_color: {:?}", self.config.theme.close_button_color);
        }
        if let Some(resize_handle) = parse_hex_color(&self.config.theme.resize_handle_color) {
            self.visuals.chrome_layer.palette.resize_handle = resize_handle;
        } else {
            warn!(
                "Failed to parse resize_handle_color: {:?}",
                self.config.theme.resize_handle_color
            );
        }
        // C1: titlebar text colour.
        if let Some(title_text) = parse_hex_color(&self.config.theme.title_text_color) {
            self.visuals.chrome_layer.palette.title_text = title_text;
        } else {
            warn!("Failed to parse title_text_color: {:?}", self.config.theme.title_text_color);
        }

        // B6: a reload can have changed `title_font_px` (or, with G1, the
        // scale), which invalidates every shaped placement and every glyph
        // mask. Bump the style generation so the level-2 cache stops serving
        // the old geometry and level 1 starts empty. Unconditional because a
        // reload is rare and getting this wrong renders visibly-wrong chrome:
        // the cost of an unnecessary bump is one re-shape per visible title.
        //
        // K4c: the interface font is part of that style. Point SansSerif at
        // it first, so the re-shape below is in the chosen family.
        let ui_family = self
            .visuals
            .theme_fonts
            .as_ref()
            .and_then(|f| f.interface.as_ref())
            .map(|c| c.family.as_str());
        self.visuals.chrome_fonts.set_ui_family(ui_family);
        // K5, K11: how glyphs are drawn, from the same settings.
        let fonts = self.visuals.theme_fonts.as_ref();
        let hinting = fonts.and_then(|f| f.hinting).unwrap_or(camellia_fonts::DEFAULT_HINTING);
        let darkening =
            fonts.and_then(|f| f.stem_darkening).unwrap_or(camellia_fonts::DEFAULT_STEM_DARKENING);
        self.visuals.chrome_fonts.set_rendering(hinting, darkening);
        self.visuals.chrome_fonts.on_style_changed();
        // ...and every titlebar has to be redrawn in the new style. See
        // `chrome_restyle_pending`.
        self.visuals.chrome_restyle_pending = true;

        // E1: reconcile `[[shell_surface]]` on the way out of the message
        // loop. Unconditional -- `shell::diff` decides what actually happens,
        // and an unchanged entry is explicitly not relaunched (A4's contract).
        self.shell.sync_pending = true;

        info!(
            "G3: configuration applied (G1 scale {:.2}, content_mode \
             {:?}; title bar {} px, radius {}, ring {}, shadow margin {})",
            self.ui_scale.get(),
            self.content_mode,
            self.config.theme.title_bar_height,
            self.config.theme.corner_radius,
            self.config.theme.ring_width,
            self.config.theme.shadow_margin,
        );
        Ok(())
    }

    /// A12: the layout the user last switched to, so a session starts where
    /// it left off. WM-owned runtime state like `window_states.json`, not a
    /// setting: it is what was chosen, not what was configured.
    const LAYOUT_STATE_PATH: &'static str = "/user_state/keyboard_layout.ron";

    pub(crate) fn load_persisted_layout() -> Option<String> {
        let text = std::fs::read_to_string(Self::LAYOUT_STATE_PATH).ok()?;
        match ron::from_str::<crate::render::keyboard_layout::Persisted>(&text) {
            Ok(p) => Some(p.active),
            Err(e) => {
                warn!("A12: {} does not parse ({e}); ignoring it", Self::LAYOUT_STATE_PATH);
                None
            }
        }
    }

    pub(crate) fn persist_layout(&self) {
        match ron::to_string(&self.kbd.layouts.persisted()) {
            Ok(text) => {
                // Write off-thread with atomic temp + rename so Fxfs I/O
                // never stalls the single-threaded compositor loop.
                std::thread::spawn(move || {
                    let tmp = format!("{}.tmp", Self::LAYOUT_STATE_PATH);
                    if let Err(e) = std::fs::write(&tmp, text)
                        .and_then(|()| std::fs::rename(&tmp, Self::LAYOUT_STATE_PATH))
                    {
                        warn!("A12: could not persist the keyboard layout: {e}");
                    }
                });
            }
            Err(e) => warn!("A12: could not serialise the keyboard layout: {e}"),
        }
    }

    pub(crate) fn desktop_row(&self) -> crate::snapshot::DesktopRow {
        crate::snapshot::DesktopRow {
            tiling: self.motion.tiling_mode,
            keep_screen_on: self.session.keep_screen_on.is_some(),
        }
    }

    /// F10: tell every `DesktopControl.Watch` watcher.
    pub(crate) fn publish_desktop(&mut self) {
        let row = self.desktop_row();
        self.lifecycle.observers.publish_desktop(&row);
    }

    /// F10: hold back the idle lock and the screen-off for as long as the
    /// connection `by` lives, or stop.
    pub(crate) fn set_keep_screen_on(&mut self, by: Option<crate::window_service::ConnectionId>) {
        if self.session.keep_screen_on != by {
            info!("F10: keep the screen on: {}", by.is_some());
            self.session.keep_screen_on = by;
            // The time so far was not idling towards anything.
            self.note_input();
            self.publish_desktop();
        }
    }

    /// The pure row `WatchLayout` answers with.
    pub(crate) fn layout_row(&self) -> crate::snapshot::LayoutRow {
        let active = self.kbd.layouts.active();
        crate::snapshot::LayoutRow {
            active_name: active.name.to_string(),
            active_label: active.label.to_string(),
            order: self.kbd.layouts.order().map(|l| l.name.to_string()).collect(),
        }
    }

    /// Mirror the active layout to Inspect and to every `WatchLayout` watcher.
    pub(crate) fn publish_layout(&mut self) {
        use fuchsia_inspect::Property;
        self.inspect.keyboard_layout.set(self.kbd.layouts.active().name);
        let row = self.layout_row();
        self.lifecycle.observers.publish_layout(&row);
    }

    /// `Mod+Shift+Space`: the next installed layout.
    pub(crate) fn cycle_layout(&mut self) {
        if !self.kbd.layouts.cycle() {
            info!("A12: one layout installed; nothing to cycle to");
            return;
        }
        self.on_layout_switched();
    }

    /// `WindowManager.SetLayout`, the panel's list: a specific installed layout.
    pub(crate) fn set_layout(&mut self, name: &str) -> Result<(), ()> {
        if self.kbd.layouts.set(name)? {
            self.on_layout_switched();
        }
        Ok(())
    }

    fn on_layout_switched(&mut self) {
        use fuchsia_inspect::NumericProperty;
        let l = self.kbd.layouts.active();
        info!("A12: keyboard layout -> {} ({})", l.name, l.label);
        // A pending dead key never crosses a layout switch (design §3.2.4).
        self.kbd.compose.clear();
        self.inspect.keyboard_layout_switches_total.add(1);
        self.persist_layout();
        self.publish_layout();
    }
}
