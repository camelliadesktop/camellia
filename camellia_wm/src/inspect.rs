// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The WM's Inspect adapter (B7), moved out of `wm.rs` unchanged (A21 step 2).
//! `wm` re-exports it.

/// B7 — the Inspect adapter: a thin, write-only mirror of [`WmMetrics`] into the
/// component's published Inspect tree (see documentation/b7_wm_instrumentation.md
/// §3.1 for the hierarchy). The WM never reads back from Inspect; the pure
/// `WmMetrics` is authoritative. Constructed from the published inspector's root
/// in `main`; if `InspectSink` is unrouted, `publish` degrades to a no-op and
/// these handles simply write into an unread VMO — the WM runs unchanged.
pub struct WmInspect {
    // Retained parent nodes (dropping them would unpublish their subtrees).
    // A12
    pub(crate) keyboard_layout: fuchsia_inspect::StringProperty,
    pub(crate) keyboard_layout_switches_total: fuchsia_inspect::UintProperty,
    /// G4/E3: the last mouse sample the WM saw and what it resolved to --
    /// the two facts a "the pointer is here and nothing happens" report
    /// needs, readable while the pointer is held there.
    ///
    /// T2: integers rather than the `"x,y buttons=0x.."` string they replace,
    /// which was `format!`ed on every sample (an allocation on the input hot
    /// path), and written by [`Self::record_mouse_sample`] only once the
    /// sample has been **fully handled** -- so a test that sees `mouse_x/y`
    /// at its target knows the WM has acted on that sample. `mouse_buttons`
    /// is the canonical mask (bit N = button N, 1 = primary, T1).
    mouse_x: fuchsia_inspect::IntProperty,
    mouse_y: fuchsia_inspect::IntProperty,
    mouse_buttons: fuchsia_inspect::UintProperty,
    mouse_samples_total: fuchsia_inspect::UintProperty,
    /// Written only when the target changes (T2), for the same reason.
    hover_target: fuchsia_inspect::StringProperty,
    hover_shown: Option<crate::render::hover::HoverTarget>,
    /// G4b: `root/input/cursor` -- the cursor on screen and who chose it,
    /// written only when it changes.
    _cursor_node: fuchsia_inspect::Node,
    cursor_shape: fuchsia_inspect::StringProperty,
    cursor_visible: fuchsia_inspect::UintProperty,
    cursor_source: fuchsia_inspect::StringProperty,
    cursor_hidden_by_typing: fuchsia_inspect::UintProperty,
    cursor_size: fuchsia_inspect::StringProperty,
    cursor_cell_px: fuchsia_inspect::UintProperty,
    cursor_atlas_raster_ms: fuchsia_inspect::DoubleProperty,
    cursor_shown: Option<(&'static str, bool, &'static str, bool)>,
    /// T2: key events the WM has finished handling (hotkey or forwarded),
    /// counted after the handler returns.
    keys_processed_total: fuchsia_inspect::UintProperty,
    modal_presses_total: fuchsia_inspect::UintProperty,
    /// S6d: drags dropped and cancelled.
    drags_dropped_total: fuchsia_inspect::UintProperty,
    drags_cancelled_total: fuchsia_inspect::UintProperty,
    /// T2: transitions (D2) in flight, so a visual test can wait for motion
    /// to end. 0 at rest.
    pub(crate) transitions_active: fuchsia_inspect::UintProperty,
    /// T3: popups open (A8: menus, the dock's hover label, toasts), so a test
    /// can wait for one to open or close.
    pub(crate) popups_open: fuchsia_inspect::UintProperty,
    /// T2: `root/windows/by_id/<id>`, one node per window.
    pub(crate) window_list: crate::window_inspect::WindowInspect,
    _input_node: fuchsia_inspect::Node,
    _present_node: fuchsia_inspect::Node,
    _render_node: fuchsia_inspect::Node,
    _windows_node: fuchsia_inspect::Node,
    _frame_node: fuchsia_inspect::Node,
    // present_pipeline
    presents_total: fuchsia_inspect::UintProperty,
    present_requests_total: fuchsia_inspect::UintProperty,
    present_stalls_total: fuchsia_inspect::UintProperty,
    present_frame_gated_total: fuchsia_inspect::UintProperty,
    present_credits: fuchsia_inspect::UintProperty,
    needs_present: fuchsia_inspect::UintProperty,
    last_present_monotonic_ns: fuchsia_inspect::IntProperty,
    // B23a present-liveness watchdog
    liveness_violations_total: fuchsia_inspect::UintProperty,
    liveness_in_violation: fuchsia_inspect::UintProperty,
    // render / allocation
    layout_passes_total: fuchsia_inspect::UintProperty,
    chrome_redraws_total: fuchsia_inspect::UintProperty,
    chrome_tiles: fuchsia_inspect::UintProperty,
    header_rasters_total: fuchsia_inspect::UintProperty,
    header_bytes_written_total: fuchsia_inspect::UintProperty,
    header_title_rasters_total: fuchsia_inspect::UintProperty,
    header_cap_rasters_total: fuchsia_inspect::UintProperty,
    shadows_active: fuchsia_inspect::UintProperty,
    rings_active: fuchsia_inspect::UintProperty,
    chips_lit: fuchsia_inspect::UintProperty,
    control_highlights_total: fuchsia_inspect::UintProperty,
    windows_detached: fuchsia_inspect::UintProperty,
    views_tracked: fuchsia_inspect::UintProperty,
    views_unresolved: fuchsia_inspect::UintProperty,
    observer_publishes_total: fuchsia_inspect::UintProperty,
    observer_publishes_skipped_total: fuchsia_inspect::UintProperty,
    /// E3: 1 while the dock is shown (or sliding in), 0 while hidden.
    pub(crate) dock_visible: fuchsia_inspect::UintProperty,
    // B6 text caches
    title_shape_hits_total: fuchsia_inspect::UintProperty,
    title_shape_misses_total: fuchsia_inspect::UintProperty,
    title_cache_evictions_total: fuchsia_inspect::UintProperty,
    title_cache_entries: fuchsia_inspect::UintProperty,
    glyph_raster_misses_total: fuchsia_inspect::UintProperty,
    glyph_cache_entries: fuchsia_inspect::UintProperty,
    // window model
    tiles: fuchsia_inspect::UintProperty,
    floating: fuchsia_inspect::UintProperty,
    tiled: fuchsia_inspect::UintProperty,
    minimized: fuchsia_inspect::UintProperty,
    workspaces: fuchsia_inspect::UintProperty,
    active_workspace: fuchsia_inspect::UintProperty,
    // frame_timing — exponential-bucket arrays mirrored from the pure Histogram.
    input_to_present_ns: fuchsia_inspect::UintArrayProperty,
    layout_ns: fuchsia_inspect::UintArrayProperty,
    // C13: `theme/` -- what the WM applied from the last theme snapshot, in
    // device pixels, so a test waits on the WM rather than the provider.
    theme_is_dark: fuchsia_inspect::UintProperty,
    theme_desktop: fuchsia_inspect::StringProperty,
    // C16: the header colour applied, which a wallpaper hint tints.
    theme_header: fuchsia_inspect::StringProperty,
    theme_shadow_margin: fuchsia_inspect::UintProperty,
    theme_shadow_opacity_focused: fuchsia_inspect::DoubleProperty,
    // C14: the panel backdrop's applied alpha, and 1 when the readability
    // floor raised it (C20: `panel.opacity` is Auto and the floor is above 0).
    theme_panel_backdrop_alpha: fuchsia_inspect::DoubleProperty,
    theme_panel_backdrop_raised: fuchsia_inspect::UintProperty,
    // C17: popup.opacity as applied, in whole percent (a test compares it).
    theme_popup_opacity_percent: fuchsia_inspect::UintProperty,
    _theme_node: fuchsia_inspect::Node,
    // U5 fixes 1 and 2: `curtain/up`, `curtain/fill_attached`, and how many
    // layouts put the fill over everything because no greeter was there.
    /// E6: `root/shell` -- per surface its effective properties, whether it
    /// is shown, and how many of its requests were refused; and which
    /// surface holds the keyboard on demand.
    shell_node: fuchsia_inspect::Node,
    shell_keyboard: fuchsia_inspect::StringProperty,
    shell_surfaces: std::cell::RefCell<std::collections::HashMap<String, ShellSurfaceInspect>>,
    curtain_up: fuchsia_inspect::UintProperty,
    curtain_fill_attached: fuchsia_inspect::UintProperty,
    curtain_fill_on_top_total: fuchsia_inspect::UintProperty,
    _curtain_node: fuchsia_inspect::Node,
    /// F3: `root/screen` -- whether the screen is off, how often it went
    /// off, and what the display said last ("off", "on", "unsupported",
    /// "absent": the fill stands in).
    screen_off: fuchsia_inspect::UintProperty,
    screen_offs_total: fuchsia_inspect::UintProperty,
    screen_display: fuchsia_inspect::StringProperty,
    _screen_node: fuchsia_inspect::Node,
}

impl WmInspect {
    pub fn new(root: &fuchsia_inspect::Node) -> Self {
        use crate::render::metrics::HISTOGRAM_BUCKETS;
        let present = root.create_child("present_pipeline");
        let render = root.create_child("render");
        let windows = root.create_child("windows");
        let frame = root.create_child("frame_timing");
        let input = root.create_child("input");
        let cursor = input.create_child("cursor");
        let theme = root.create_child("theme");
        let curtain = root.create_child("curtain");
        let shell = root.create_child("shell");
        let screen = root.create_child("screen");
        let s = Self {
            shell_keyboard: shell.create_string("on_demand_keyboard", ""),
            shell_node: shell,
            shell_surfaces: Default::default(),
            curtain_up: curtain.create_uint("up", 0),
            curtain_fill_attached: curtain.create_uint("fill_attached", 0),
            curtain_fill_on_top_total: curtain.create_uint("fill_on_top_total", 0),
            _curtain_node: curtain,
            screen_off: screen.create_uint("off", 0),
            screen_offs_total: screen.create_uint("offs_total", 0),
            screen_display: screen.create_string("display", ""),
            _screen_node: screen,
            theme_is_dark: theme.create_uint("is_dark", 0),
            theme_desktop: theme.create_string("desktop", ""),
            theme_header: theme.create_string("header", ""),
            theme_shadow_margin: theme.create_uint("shadow_margin", 0),
            theme_shadow_opacity_focused: theme.create_double("shadow_opacity_focused", 0.0),
            theme_panel_backdrop_alpha: theme.create_double("panel_backdrop_alpha", 0.0),
            theme_panel_backdrop_raised: theme.create_uint("panel_backdrop_raised", 0),
            theme_popup_opacity_percent: theme.create_uint("popup_opacity_percent", 0),
            _theme_node: theme,
            keyboard_layout: input.create_string("keyboard_layout", ""),
            keyboard_layout_switches_total: input.create_uint("keyboard_layout_switches_total", 0),
            mouse_x: input.create_int("mouse_x", 0),
            mouse_y: input.create_int("mouse_y", 0),
            mouse_buttons: input.create_uint("mouse_buttons", 0),
            mouse_samples_total: input.create_uint("mouse_samples_total", 0),
            hover_target: input.create_string("hover_target", ""),
            hover_shown: None,
            cursor_shape: cursor.create_string("shape", ""),
            cursor_visible: cursor.create_uint("visible", 0),
            cursor_source: cursor.create_string("source", ""),
            cursor_hidden_by_typing: cursor.create_uint("hidden_by_typing", 0),
            cursor_size: cursor.create_string("size", ""),
            cursor_cell_px: cursor.create_uint("cell_px", 0),
            cursor_atlas_raster_ms: cursor.create_double("atlas_raster_ms", 0.0),
            cursor_shown: None,
            _cursor_node: cursor,
            keys_processed_total: input.create_uint("keys_processed_total", 0),
            modal_presses_total: input.create_uint("modal_presses_total", 0),
            drags_dropped_total: input.create_uint("drags_dropped_total", 0),
            drags_cancelled_total: input.create_uint("drags_cancelled_total", 0),
            transitions_active: render.create_uint("transitions_active", 0),
            popups_open: render.create_uint("popups_open", 0),
            window_list: crate::window_inspect::WindowInspect::new(&windows),
            _input_node: input,
            presents_total: present.create_uint("presents_total", 0),
            present_requests_total: present.create_uint("present_requests_total", 0),
            present_stalls_total: present.create_uint("present_stalls_total", 0),
            present_frame_gated_total: present.create_uint("present_frame_gated_total", 0),
            present_credits: present.create_uint("present_credits", 0),
            needs_present: present.create_uint("needs_present", 0),
            last_present_monotonic_ns: present.create_int("last_present_monotonic_ns", 0),
            liveness_violations_total: present.create_uint("liveness_violations_total", 0),
            liveness_in_violation: present.create_uint("liveness_in_violation", 0),
            layout_passes_total: render.create_uint("layout_passes_total", 0),
            chrome_redraws_total: render.create_uint("chrome_redraws_total", 0),
            chrome_tiles: render.create_uint("chrome_tiles", 0),
            header_rasters_total: render.create_uint("header_rasters_total", 0),
            header_bytes_written_total: render.create_uint("header_bytes_written_total", 0),
            header_title_rasters_total: render.create_uint("header_title_rasters_total", 0),
            header_cap_rasters_total: render.create_uint("header_cap_rasters_total", 0),
            shadows_active: render.create_uint("shadows_active", 0),
            rings_active: render.create_uint("rings_active", 0),
            chips_lit: render.create_uint("chips_lit", 0),
            control_highlights_total: render.create_uint("control_highlights_total", 0),
            windows_detached: render.create_uint("windows_detached", 0),
            views_tracked: render.create_uint("views_tracked", 0),
            views_unresolved: render.create_uint("views_unresolved", 0),
            observer_publishes_total: render.create_uint("observer_publishes_total", 0),
            observer_publishes_skipped_total: render
                .create_uint("observer_publishes_skipped_total", 0),
            dock_visible: render.create_uint("dock_visible", 0),
            title_shape_hits_total: render.create_uint("title_shape_hits_total", 0),
            title_shape_misses_total: render.create_uint("title_shape_misses_total", 0),
            title_cache_evictions_total: render.create_uint("title_cache_evictions_total", 0),
            title_cache_entries: render.create_uint("title_cache_entries", 0),
            glyph_raster_misses_total: render.create_uint("glyph_raster_misses_total", 0),
            glyph_cache_entries: render.create_uint("glyph_cache_entries", 0),
            tiles: windows.create_uint("tiles", 0),
            floating: windows.create_uint("floating", 0),
            tiled: windows.create_uint("tiled", 0),
            minimized: windows.create_uint("minimized", 0),
            workspaces: windows.create_uint("workspaces", 0),
            active_workspace: windows.create_uint("active_workspace", 0),
            input_to_present_ns: frame.create_uint_array("input_to_present_ns", HISTOGRAM_BUCKETS),
            layout_ns: frame.create_uint_array("layout_ns", HISTOGRAM_BUCKETS),
            _present_node: present,
            _render_node: render,
            _windows_node: windows,
            _frame_node: frame,
        };
        s
    }

    /// C13: the theme the WM is painting with, after the overlay and G1.
    pub(crate) fn record_theme(
        &self,
        is_dark: bool,
        desktop: &str,
        header: &str,
        shadow_margin: u32,
        opacity: f32,
    ) {
        use fuchsia_inspect::Property;
        self.theme_is_dark.set(is_dark as u64);
        self.theme_desktop.set(desktop);
        self.theme_header.set(header);
        self.theme_shadow_margin.set(shadow_margin as u64);
        self.theme_shadow_opacity_focused.set(opacity as f64);
    }

    /// C14: the panel backdrop's alpha and whether the floor raised it.
    pub(crate) fn record_panel_backdrop(&self, alpha: f32, raised: bool) {
        use fuchsia_inspect::Property;
        self.theme_panel_backdrop_alpha.set(alpha as f64);
        self.theme_panel_backdrop_raised.set(raised as u64);
    }

    /// U5: the curtain as the last layout left it; `on_top` when the fill
    /// went over everything because there was no greeter.
    /// E6: one shell surface's effective properties and visibility.
    pub(crate) fn record_shell_surface(&self, name: &str, properties: &str, shown: bool) {
        use fuchsia_inspect::Property;
        let mut surfaces = self.shell_surfaces.borrow_mut();
        let entry = surfaces
            .entry(name.to_string())
            .or_insert_with(|| ShellSurfaceInspect::new(&self.shell_node, name));
        entry.properties.set(properties);
        entry.shown.set(shown as u64);
    }

    /// E6: a request of `name`'s was refused.
    pub(crate) fn record_shell_refusal(&self, name: &str) {
        use fuchsia_inspect::NumericProperty;
        let mut surfaces = self.shell_surfaces.borrow_mut();
        let entry = surfaces
            .entry(name.to_string())
            .or_insert_with(|| ShellSurfaceInspect::new(&self.shell_node, name));
        entry.refused_total.add(1);
    }

    /// E6: the surface holding the keyboard on demand ("" for none).
    pub(crate) fn record_shell_keyboard(&self, name: Option<&str>) {
        use fuchsia_inspect::Property;
        self.shell_keyboard.set(name.unwrap_or(""));
    }

    /// F3: the screen went off or came back on.
    pub(crate) fn record_screen_off(&self, off: bool) {
        use fuchsia_inspect::{NumericProperty, Property};
        self.screen_off.set(off as u64);
        if off {
            self.screen_offs_total.add(1);
        }
    }

    /// F3: what the display said.
    pub(crate) fn record_display_power(&self, outcome: &str) {
        use fuchsia_inspect::Property;
        self.screen_display.set(outcome);
    }

    pub(crate) fn record_curtain(&self, up: bool, fill_attached: bool, on_top: bool) {
        use fuchsia_inspect::{NumericProperty, Property};
        self.curtain_up.set(up as u64);
        self.curtain_fill_attached.set(fill_attached as u64);
        if on_top {
            self.curtain_fill_on_top_total.add(1);
        }
    }

    /// C17: the popup content opacity applied.
    pub(crate) fn record_popup_opacity(&self, opacity: f32) {
        use fuchsia_inspect::Property;
        self.theme_popup_opacity_percent.set((opacity * 100.0).round() as u64);
    }

    /// T2: a mouse sample the WM has finished handling.
    pub(crate) fn record_mouse_sample(&self, x: i32, y: i32, buttons: u64) {
        use fuchsia_inspect::{NumericProperty, Property};
        self.mouse_x.set(x as i64);
        self.mouse_y.set(y as i64);
        self.mouse_buttons.set(buttons);
        self.mouse_samples_total.add(1);
    }

    /// The hover target, written only when it changes: the `Debug` string is
    /// an allocation, and the target is the same for most samples.
    pub(crate) fn set_hover(&mut self, target: &crate::render::hover::HoverTarget) {
        use fuchsia_inspect::Property;
        if self.hover_shown.as_ref() != Some(target) {
            self.hover_target.set(&format!("{target:?}"));
            self.hover_shown = Some(target.clone());
        }
    }

    /// G4b: the cursor decision just applied.
    pub(crate) fn set_cursor(
        &mut self,
        shape: &'static str,
        visible: bool,
        source: &'static str,
        hidden_by_typing: bool,
    ) {
        use fuchsia_inspect::Property;
        let now = (shape, visible, source, hidden_by_typing);
        if self.cursor_shown == Some(now) {
            return;
        }
        self.cursor_shown = Some(now);
        self.cursor_shape.set(shape);
        self.cursor_visible.set(visible as u64);
        self.cursor_source.set(source);
        self.cursor_hidden_by_typing.set(hidden_by_typing as u64);
    }

    /// G4b: the atlas now on screen: its size setting, cell and raster time.
    pub(crate) fn set_cursor_atlas(&self, size: &str, cell_px: u32, raster_ns: i64) {
        use fuchsia_inspect::Property;
        self.cursor_size.set(size);
        self.cursor_cell_px.set(cell_px as u64);
        self.cursor_atlas_raster_ms.set(raster_ns as f64 / 1.0e6);
    }

    /// T2: a key event the WM has finished handling.
    pub(crate) fn record_key(&self) {
        use fuchsia_inspect::NumericProperty;
        self.keys_processed_total.add(1);
    }

    /// Mirror the pure metrics into the published tree. Cheap (a bounded set of
    /// atomic writes; no allocation) and idempotent — called after any handler
    /// that mutated `metrics`.
    pub fn sync(&self, m: &crate::render::metrics::WmMetrics) {
        use fuchsia_inspect::{ArrayProperty, Property};
        self.presents_total.set(m.presents_total);
        self.present_requests_total.set(m.present_requests_total);
        self.present_stalls_total.set(m.present_stalls_total);
        self.present_frame_gated_total.set(m.present_frame_gated_total);
        self.present_credits.set(m.present_credits as u64);
        self.needs_present.set(m.needs_present as u64);
        self.last_present_monotonic_ns.set(m.last_present_monotonic_ns);
        self.liveness_violations_total.set(m.liveness_violations_total);
        self.liveness_in_violation.set(m.liveness_in_violation as u64);
        self.layout_passes_total.set(m.layout_passes_total);
        self.chrome_redraws_total.set(m.chrome_redraws_total);
        self.chrome_tiles.set(m.chrome_tiles);
        self.header_rasters_total.set(m.header_rasters_total);
        self.header_bytes_written_total.set(m.header_bytes_written_total);
        self.header_title_rasters_total.set(m.header_title_rasters_total);
        self.header_cap_rasters_total.set(m.header_cap_rasters_total);
        self.shadows_active.set(m.shadows_active);
        self.rings_active.set(m.rings_active);
        self.chips_lit.set(m.chips_lit);
        self.control_highlights_total.set(m.control_highlights_total);
        self.modal_presses_total.set(m.modal_presses_total);
        self.drags_dropped_total.set(m.drags_dropped_total);
        self.drags_cancelled_total.set(m.drags_cancelled_total);
        self.windows_detached.set(m.windows_detached);
        self.views_tracked.set(m.views_tracked);
        self.views_unresolved.set(m.views_unresolved);
        self.observer_publishes_total.set(m.observer_publishes_total);
        self.observer_publishes_skipped_total.set(m.observer_publishes_skipped_total);
        self.title_shape_hits_total.set(m.title_shape_hits_total);
        self.title_shape_misses_total.set(m.title_shape_misses_total);
        self.title_cache_evictions_total.set(m.title_cache_evictions_total);
        self.title_cache_entries.set(m.title_cache_entries);
        self.glyph_raster_misses_total.set(m.glyph_raster_misses_total);
        self.glyph_cache_entries.set(m.glyph_cache_entries);
        self.tiles.set(m.tiles);
        self.floating.set(m.floating);
        self.tiled.set(m.tiled);
        self.minimized.set(m.minimized);
        self.workspaces.set(m.workspaces);
        self.active_workspace.set(m.active_workspace);
        for (i, &c) in m.input_to_present_ns.buckets().iter().enumerate() {
            self.input_to_present_ns.set(i, c);
        }
        for (i, &c) in m.layout_ns.buckets().iter().enumerate() {
            self.layout_ns.set(i, c);
        }
    }
}

/// E6: `root/shell/<name>`.
struct ShellSurfaceInspect {
    properties: fuchsia_inspect::StringProperty,
    shown: fuchsia_inspect::UintProperty,
    refused_total: fuchsia_inspect::UintProperty,
    _node: fuchsia_inspect::Node,
}

impl ShellSurfaceInspect {
    fn new(parent: &fuchsia_inspect::Node, name: &str) -> Self {
        let node = parent.create_child(name);
        Self {
            properties: node.create_string("properties", ""),
            shown: node.create_uint("shown", 0),
            refused_total: node.create_uint("refused_total", 0),
            _node: node,
        }
    }
}
