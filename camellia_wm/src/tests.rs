// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use crate::layout::{Rect, WindowMode};
use crate::viewport::ChromeConfig;

#[test]
fn test_viewport_rect_for_tiled() {
    let config = ChromeConfig {
        title_bar_height: 30,
        close_button_size: 10,
        close_button_inset: 5,
        floating_border: 8,
        ..ChromeConfig::default()
    };
    let win_rect = Rect { x: 10, y: 20, w: 100, h: 200 };
    // C8 QA (2026-09-12): a tiled SSD window is inset by the border like a
    // floating one, so the ring's rounded bottom corners land on the gutter
    // and not on the client's pixels.
    let vp = config.viewport_rect_for(win_rect, WindowMode::Tiled, Default::default());
    assert_eq!(vp.x, 18); // 10 + 8
    assert_eq!(vp.y, 50); // 20 + 30
    assert_eq!(vp.w, 84); // 100 - 16
    assert_eq!(vp.h, 162); // 200 - 30 - 8
    assert_eq!(vp, config.viewport_rect_for(win_rect, WindowMode::Floating, Default::default()));
}

#[test]
fn test_viewport_rect_for_floating() {
    let config = ChromeConfig {
        title_bar_height: 30,
        close_button_size: 10,
        close_button_inset: 5,
        floating_border: 8,
        ..ChromeConfig::default()
    };
    let win_rect = Rect { x: 10, y: 20, w: 100, h: 200 };
    let vp = config.viewport_rect_for(win_rect, WindowMode::Floating, Default::default());
    assert_eq!(vp.x, 18); // 10 + 8
    assert_eq!(vp.y, 50); // 20 + 30
    assert_eq!(vp.w, 84); // 100 - 16
    assert_eq!(vp.h, 162); // 200 - (30 + 8)
}

#[test]
fn test_extract_component_url() {
    use fidl_fuchsia_element as element;

    // Test with missing annotations
    let spec_no_ann = element::ViewSpec::default();
    assert_eq!(crate::wm::extract_component_url(&spec_no_ann), None);

    // Test with component URL annotation
    let spec_with_ann = element::ViewSpec {
        annotations: Some(vec![element::Annotation {
            key: element::AnnotationKey {
                namespace: "element_manager".to_string(),
                value: "url".to_string(),
            },
            value: element::AnnotationValue::Text(
                "fuchsia-pkg://fuchsia.com/test_app#meta/test_app.cm".to_string(),
            ),
        }]),
        ..Default::default()
    };
    assert_eq!(
        crate::wm::extract_component_url(&spec_with_ann),
        Some("fuchsia-pkg://fuchsia.com/test_app#meta/test_app.cm".to_string())
    );
}

/// C1: title source priority — a client's `camellia:title` beats the element
/// C1b: what the WM is willing to draw from a client-supplied title.
///
/// Pinned because every case here is a way a titlebar goes wrong that no one
/// would file a bug for: a window that blanks its own title, a newline that
/// makes the shaper draw a second line into the chrome tile, or a title that
/// clears the launcher's name instead of falling back to it.
#[fuchsia::test]
fn test_sanitize_client_title() {
    use crate::wm::sanitize_client_title as san;

    // The ordinary case, and the trim.
    assert_eq!(san("Camellia DE Gallery App"), Some("Camellia DE Gallery App".to_string()));
    assert_eq!(san("  Notes  "), Some("Notes".to_string()));

    // Empty and whitespace-only *clear* the client title (the caller then
    // falls back to the launcher's annotation title) rather than drawing blank
    // chrome. `None` is the whole signal.
    assert_eq!(san(""), None);
    assert_eq!(san("   "), None);
    assert_eq!(san("\t\n"), None);

    // Control characters become spaces: a `\n` would otherwise reach
    // cosmic-text as a line break inside a one-line tile, and a `\r` would
    // reach a shell's window list.
    assert_eq!(san("main.rs\nunsaved"), Some("main.rs unsaved".to_string()));
    assert_eq!(san("a\u{0}b"), Some("a b".to_string()));

    // Non-ASCII is untouched -- C1's shaping path handles CJK and emoji, and
    // this is the first source that can actually deliver them.
    assert_eq!(
        san("\u{7de8}\u{96c6} \u{2014} main.rs"),
        Some("\u{7de8}\u{96c6} \u{2014} main.rs".to_string())
    );

    // Over-long titles are clamped on a char boundary, never mid-codepoint.
    let long = "\u{4e00}".repeat(crate::render::title_text::MAX_TITLE_BYTES);
    let clamped = san(&long).expect("non-empty");
    assert!(clamped.len() <= crate::render::title_text::MAX_TITLE_BYTES);
    assert!(clamped.chars().all(|c| c == '\u{4e00}'));
}

/// A window's title before it sets its own: the launcher's `camellia`/`title`,
/// then the URL basename. Pinned because it is policy, and because a window
/// silently showing its URL instead of its title is the kind of regression
/// nobody files a bug for.
#[fuchsia::test]
fn test_extract_title_priority() {
    use fidl_fuchsia_element as element;

    // `element::Annotation` is not `Clone`, so build a fresh one per case.
    let url = || annotation("element_manager", "url", GALLERY_URL);

    // No annotations at all: nothing to show.
    assert_eq!(crate::wm::extract_title(&element::ViewSpec::default()), None);
    assert_eq!(crate::wm::extract_title(&spec(vec![])), None);

    // URL only -> basename, with the .cm suffix stripped.
    assert_eq!(
        crate::wm::extract_title(&spec(vec![url()])),
        Some("cosmic_gallery_app".to_string())
    );

    // P1a: the element's `name` is its app id, not a title.
    assert_eq!(
        crate::wm::extract_title(&spec(vec![
            url(),
            annotation("element_manager", "name", "org.camelliadesktop.CosmicGallery"),
        ])),
        Some("cosmic_gallery_app".to_string())
    );

    // The launcher's title outranks the URL.
    assert_eq!(
        crate::wm::extract_title(&spec(vec![
            url(),
            annotation("element_manager", "name", "org.camelliadesktop.CosmicGallery"),
            annotation("camellia", "title", "Widget Gallery"),
        ])),
        Some("Widget Gallery".to_string())
    );

    // Blank and whitespace-only values are ignored, not shown as an empty
    // titlebar; the next source down wins instead.
    assert_eq!(
        crate::wm::extract_title(&spec(vec![url(), annotation("camellia", "title", "   ")])),
        Some("cosmic_gallery_app".to_string())
    );

    // Surrounding whitespace is trimmed.
    assert_eq!(
        crate::wm::extract_title(&spec(vec![annotation("camellia", "title", "  Notes  ")])),
        Some("Notes".to_string())
    );
}

/// P1a: a window's app id is the element's name, which the launchers set to
/// the app id; an element proposed without one falls back to its URL leaf.
#[fuchsia::test]
fn test_extract_app_id() {
    use crate::wm::extract_app_id;
    let url = || annotation("element_manager", "url", GALLERY_URL);
    let name = |n: &str| annotation("element_manager", "name", n);

    assert_eq!(extract_app_id(&spec(vec![])), None);
    assert_eq!(extract_app_id(&spec(vec![url()])), Some("cosmic_gallery_app".to_string()));
    assert_eq!(
        extract_app_id(&spec(vec![url(), name("org.camelliadesktop.CosmicGallery")])),
        Some("org.camelliadesktop.CosmicGallery".to_string())
    );
    // A name `element_manager` generated is no identity: the URL wins.
    assert_eq!(
        extract_app_id(&spec(vec![url(), name("eu0x1e69zcxxvfsh")])),
        Some("cosmic_gallery_app".to_string())
    );
    // Another namespace's `name` is not the element's.
    assert_eq!(
        extract_app_id(&spec(vec![url(), annotation("camellia", "name", "org.camelliadesktop.X")])),
        Some("cosmic_gallery_app".to_string())
    );
}

const GALLERY_URL: &str =
    "fuchsia-pkg://camelliadesktop.org/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm";

fn annotation(namespace: &str, key: &str, value: &str) -> fidl_fuchsia_element::Annotation {
    fidl_fuchsia_element::Annotation {
        key: fidl_fuchsia_element::AnnotationKey {
            namespace: namespace.to_string(),
            value: key.to_string(),
        },
        value: fidl_fuchsia_element::AnnotationValue::Text(value.to_string()),
    }
}

fn spec(annotations: Vec<fidl_fuchsia_element::Annotation>) -> fidl_fuchsia_element::ViewSpec {
    fidl_fuchsia_element::ViewSpec { annotations: Some(annotations), ..Default::default() }
}

#[test]
fn test_window_state_serialization() {
    use crate::wm::SavedWindowState;
    use std::collections::HashMap;

    let mut states = HashMap::new();
    states.insert("app_1".to_string(), SavedWindowState { x: 100, y: 150, w: 800, h: 600 });

    let serialized = serde_json::to_string(&states).unwrap();
    let deserialized: HashMap<String, SavedWindowState> =
        serde_json::from_str(&serialized).unwrap();

    assert_eq!(states, deserialized);
}

#[test]
fn test_clamping_restored_state() {
    use crate::layout::Rect as LayoutRect;
    use crate::layout::floating::clamp_rect;

    let root = LayoutRect { x: 0, y: 0, w: 1024, h: 768 };

    // Rect completely outside the screen (to the right and bottom)
    let outside_rect = LayoutRect { x: 2000, y: 2000, w: 500, h: 500 };
    let clamped = clamp_rect(outside_rect, root);

    // Verify it is clamped to fit within the root bounds
    assert!(clamped.x + clamped.w as i32 <= root.w as i32);
    assert!(clamped.y + clamped.h as i32 <= root.h as i32);
    assert!(clamped.x >= root.x);
    assert!(clamped.y >= root.y);
}

#[test]
fn test_key_combo_parsing() {
    use crate::keyboard::KeyCombo;
    use fidl_fuchsia_input::Key;

    let combo = KeyCombo::parse("Mod+Shift+Enter").unwrap();
    assert!(combo.mod_key);
    assert!(combo.shift);
    assert!(!combo.alt);
    assert!(!combo.ctrl);
    assert_eq!(combo.key, Key::Enter);

    let combo2 = KeyCombo::parse("Ctrl+Alt+Space").unwrap();
    assert!(!combo2.mod_key);
    assert!(!combo2.shift);
    assert!(combo2.alt);
    assert!(combo2.ctrl);
    assert_eq!(combo2.key, Key::Space);
}

/// C6a's FEMU pass found `mod_pressed` permanently `false` on a default
/// config: it was maintained with `parse_key(mod_key)`, and `parse_key("Mod")`
/// is `None`, because "Mod" names a *policy* (Meta or Alt) rather than a key.
///
/// It went unnoticed for a year because a hotkey never reads it — a chord
/// carries its modifier state on the event that completes it — so the only
/// consumer was the fallback arm for custom modifiers like CapsLock. A
/// modifier-held mouse drag is the first thing that has to know the modifier
/// is down *between* key events, and it read the flag that was never set.
#[test]
fn mod_key_tracking_recognizes_the_default_policy_names() {
    use crate::keyboard::is_mod_key;
    use fidl_fuchsia_input::Key;

    // "Mod" is either Meta or Alt, matching KeyCombo::matches' own rule.
    for key in [Key::LeftMeta, Key::RightMeta, Key::LeftAlt, Key::RightAlt] {
        assert!(is_mod_key("Mod", key), "{key:?} should be Mod");
    }
    assert!(!is_mod_key("Mod", Key::LeftCtrl));
    assert!(!is_mod_key("Mod", Key::A));

    // The narrower names bind only their own key, both sides.
    assert!(is_mod_key("Meta", Key::RightMeta));
    assert!(!is_mod_key("Meta", Key::LeftAlt));
    assert!(is_mod_key("Alt", Key::LeftAlt));
    assert!(!is_mod_key("Alt", Key::LeftMeta));
    assert!(is_mod_key("Ctrl", Key::RightCtrl));

    // A custom modifier still resolves through parse_key, which is the one
    // case that used to work.
    assert!(is_mod_key("CapsLock", Key::CapsLock));
    assert!(!is_mod_key("CapsLock", Key::LeftMeta));
}

/// The stuck-modifier bug: `mod_pressed` was a latch fed only by `PRESSED`
/// and `RELEASED`, on a channel that is provably lossy. `input3` notifies only
/// the *focused leaf*, and the window manager hands Scenic focus to a child on
/// every focus change before its focus-chain listener pulls it back, so a key
/// de-actuated inside that round trip is never delivered as `RELEASED` and the
/// latch stays on forever. With the packaged `mod_key = "LEFTALT"` -- a custom
/// modifier, which `KeyCombo::matches` resolves through this flag rather than
/// through the event's modifier bits -- every subsequent bare key then matched
/// a `Mod+` binding and was swallowed instead of forwarded.
///
/// `events.fidl` states the remedy for a recipient that keeps keyboard state:
/// `SYNC` means actuated, `CANCEL` means de-actuated. `CANCEL` is precisely
/// what a focus change with a key down produces.
#[test]
fn the_mod_latch_honours_sync_and_cancel() {
    use crate::keyboard::mod_latch;
    use fidl_fuchsia_ui_input3::KeyEventType;

    // The two obvious ones, unchanged.
    assert!(mod_latch(false, KeyEventType::Pressed));
    assert!(!mod_latch(true, KeyEventType::Released));

    // Focus left with the modifier down: the release will never arrive, and
    // CANCEL is the event that says so.
    assert!(!mod_latch(true, KeyEventType::Cancel));

    // Focus came back with the modifier still down: SYNC re-states it, so a
    // modifier held across a focus change survives the CANCEL above.
    assert!(mod_latch(false, KeyEventType::Sync));

    // Every type is total on the latch: none of them can leave a stale `true`
    // that only another PRESSED could clear.
    for type_ in [KeyEventType::Released, KeyEventType::Cancel] {
        assert!(!mod_latch(true, type_), "{type_:?} must clear the latch");
    }
}

/// The provider's `defaults.ron` is the document that actually ships (G3): it
/// is what the settings provider serves under a user's overrides, and what the
/// window manager applies when no provider answers. Before G3 the same role was
/// played by `camellia.toml`, copied to `/data` once and then *overriding*
/// every `#[serde(default)]` in the code -- C6b shipped with
/// `mod_resize_button = 2` as the Rust default and `3` still written in the
/// file, so the secondary-button resize was dead on arrival.
///
/// So this test parses the real document and holds it to the defaults it is
/// meant to mirror. It also proves the document *parses at all*, which is
/// worth having on its own: a malformed defaults document is not a bad
/// default, it is a window manager that starts on serde's zero values.
#[test]
fn the_packaged_config_agrees_with_the_code_defaults() {
    use crate::wm::AppConfig;

    let packaged: AppConfig = crate::wm::AppConfig::from_ron(crate::wm::default_config_text())
        .expect("the packaged defaults.ron must parse as AppConfig");
    let defaults = AppConfig::default();

    // C6a/C6b: the button numbering is the one that bit us, and it is invisible
    // in every counter -- a wrongly-bound button produces no error, just a
    // gesture that does nothing.
    assert_eq!(
        packaged.input.mod_resize_button, defaults.input.mod_resize_button,
        "packaged mod_resize_button disagrees with the Rust default"
    );
    assert_eq!(packaged.input.mod_drag, defaults.input.mod_drag);
    assert_eq!(packaged.input.double_click_ms, defaults.input.double_click_ms);
    assert_eq!(packaged.input.double_click_slop_px, defaults.input.double_click_slop_px);
    assert_eq!(packaged.input.drag_slop_px, defaults.input.drag_slop_px);
    // G4b: the pointer settings and the wider resize bands. The size is a
    // string in the file (the Settings app writes strings), so pin that it
    // names a real size rather than falling back.
    assert_eq!(packaged.input.pointer_size, defaults.input.pointer_size);
    assert!(
        crate::render::cursor_shapes::PointerSize::from_name(&packaged.input.pointer_size)
            .is_some(),
        "packaged pointer_size {:?} is not a size",
        packaged.input.pointer_size
    );
    assert_eq!(packaged.input.hide_pointer_while_typing, defaults.input.hide_pointer_while_typing);
    assert_eq!(packaged.theme.grab_outset, defaults.theme.grab_outset);
    assert_eq!(packaged.theme.grab_top_inset, defaults.theme.grab_top_inset);
    assert_eq!(packaged.theme.corner_reach, defaults.theme.corner_reach);
    // `grab_margin` deliberately differs: 3 packaged, so that with the
    // packaged 2-unit border the band reaches only 5 inside and a scrollbar at
    // the window's edge stays usable (G4b section 11.2); the code default
    // stays C7's 7 over a 4-unit border.
    assert_eq!(packaged.theme.grab_margin, 3);
    assert_eq!(packaged.theme.grab_margin + packaged.theme.floating_border, 5);
    assert_eq!(packaged.animations.enabled, defaults.animations.enabled);
    // D6: `duration_scale` is the one value in this file that deliberately
    // *differs* from the Rust default. The packaged value is slowed down (an
    // animation is about the frames between two states, and FEMU's ~11 Hz
    // signal makes 1.0 unwatchable) -- 5.0 while the D epic was built, 2.0
    // since 2026-09-13 now that it is complete; the code default stays 1.0
    // for anyone running without this file.
    //
    // Pinned rather than skipped, so that changing it is a decision someone
    // makes on purpose -- both directions. It must go back to 1.0 before
    // hardware bring-up or a release.
    assert_eq!(
        packaged.animations.duration_scale, 2.0,
        "the packaged slow-motion setting is deliberate; see defaults.ron and \
         documentation/d6_reduced_motion.md §8.3"
    );
    assert_eq!(defaults.animations.duration_scale, 1.0, "the code default is the shippable one");

    // The mode is unreachable without its binding, so pin that the packaged
    // file actually carries one.
    assert_eq!(
        packaged.keybindings.get("Mod+G").map(String::as_str),
        Some("grab_mode"),
        "the packaged config must bind grab mode, or C6b has no way in"
    );
    // A12: the layout switch, and the packaged pair it cycles.
    assert_eq!(
        packaged.keybindings.get("Mod+Shift+Space").map(String::as_str),
        Some("cycle_layout")
    );
    assert_eq!(packaged.input.layouts, vec!["us".to_string(), "gr".to_string()]);
    assert_eq!(defaults.input.layouts, vec!["us".to_string()], "the code default is US alone");
    for name in &packaged.input.layouts {
        assert!(crate::layout_data::find(name).is_some(), "{name} is not a shipped layout");
    }
    // Mod+M minimizes, Mod+H hides without animation, and Mod+Shift+M restores.
    assert_eq!(packaged.keybindings.get("Mod+M").map(String::as_str), Some("minimize"));
    assert_eq!(packaged.keybindings.get("Mod+H").map(String::as_str), Some("hide"));
    assert_eq!(packaged.keybindings.get("Mod+Shift+M").map(String::as_str), Some("restore_last"));
    assert_eq!(packaged.keybindings.get("Mod+Shift+F").map(String::as_str), Some("maximize"));
    assert_eq!(packaged.keybindings.get("Mod+Space").map(String::as_str), Some("toggle_float"));
    // M1: the System Monitor's chord parses to its action.
    assert_eq!(packaged.keybindings.get("Mod+Shift+Escape").map(String::as_str), Some("monitor"));
    assert_eq!(crate::keyboard::Action::parse("monitor"), Some(crate::keyboard::Action::Monitor));
    // Mode-specific arrow tables: tiling focus/swap and floating snap.
    assert_eq!(packaged.tiling_keybindings.get("Mod+Left").map(String::as_str), Some("focus_left"));
    assert_eq!(
        packaged.tiling_keybindings.get("Mod+Shift+Left").map(String::as_str),
        Some("swap_left")
    );
    assert_eq!(
        packaged.floating_keybindings.get("Mod+Left").map(String::as_str),
        Some("snap_left")
    );
    assert_eq!(
        packaged.floating_keybindings.get("Mod+Right").map(String::as_str),
        Some("snap_right")
    );
    // A13: the cycle has no hard-coded chord either, and the pair is useless
    // one-sided -- a ring you can only walk forwards is a ring you overshoot.
    assert_eq!(packaged.keybindings.get("Mod+Tab").map(String::as_str), Some("focus_next"));
    assert_eq!(packaged.keybindings.get("Mod+Shift+Tab").map(String::as_str), Some("focus_prev"));
    // ...and the emulator-testable twin, because Mod+Tab never reaches FEMU:
    // the host desktop claims Alt+Tab for its own window cycling before AEMU
    // sees it. Pinned so the pair cannot be dropped as a duplicate.
    assert_eq!(packaged.keybindings.get("Mod+A").map(String::as_str), Some("focus_next"));
    assert_eq!(packaged.keybindings.get("Mod+Shift+A").map(String::as_str), Some("focus_prev"));

    // E1: the packaged shell surface. Pinned for the same reason as the
    // keybindings above -- a `[[shell_surface]]` block that stops parsing (a
    // renamed field, a typo'd anchor) produces no error at all: serde defaults
    // fill it in, the surface launches somewhere unintended, and the only
    // symptom is a bar in the wrong place.
    assert_eq!(
        packaged.shell_surfaces.len(),
        3,
        "the packaged config ships E2's panel, G5's wallpaper layer and F5's OSD"
    );
    let panel = &packaged.shell_surfaces[0];
    assert_eq!(panel.anchor(), crate::layout::shell::Anchor::Top);
    assert_eq!(panel.layer(), crate::layout::Layer::Top);
    assert_eq!(panel.size, 36);
    assert_eq!(panel.reserve(), 36, "the panel reserves its own depth");
    // E2: the window manager paints this behind the panel's viewport, so a
    // blank or unparseable value is a bar with no background rather than an
    // error.
    // C14: the header colour by name, resolved with or without a theme.
    assert_eq!(panel.background, "theme");
    assert_eq!(
        crate::wm::shell_backdrop(&panel.background, &packaged.theme),
        crate::wm::parse_hex_color(&packaged.theme.focused_color),
    );
    assert_eq!(
        crate::layout::shell::child_name(panel),
        "camellia_panel",
        "the collection child name is derived from the manifest stem"
    );
    assert!(
        panel.url.starts_with("fuchsia-pkg://"),
        "a shell surface URL is resolved by the package resolver"
    );

    // G5: the wallpaper layer. A typo'd anchor here would parse as `Top`
    // (the serde fallback) and put a display-sized surface *over* every
    // window; a non-empty background would paint a filled rect behind the
    // image for nothing.
    let bg = &packaged.shell_surfaces[1];
    assert_eq!(crate::layout::shell::child_name(bg), "camellia_bg");
    assert_eq!(bg.anchor(), crate::layout::shell::Anchor::Fill);
    assert!(bg.fills_display());
    assert_eq!(bg.layer(), crate::layout::Layer::Background);
    assert_eq!(bg.reserve(), 0, "the wallpaper reserves no strut");
    assert!(bg.background.is_empty(), "no backdrop beneath the wallpaper");

    // F5: the volume OSD -- centred, above fullscreen windows, never taking a
    // click, hidden until a key, on at once and faded out as a notification
    // is (150 ms). A
    // typo'd field would leave it in the `top` layer or clickable.
    let osd = &packaged.shell_surfaces[2];
    assert_eq!(crate::layout::shell::child_name(osd), "camellia_osd");
    assert_eq!(osd.anchor(), crate::layout::shell::Anchor::Center);
    assert_eq!(osd.layer(), crate::layout::Layer::Overlay);
    assert_eq!(osd.pointer_mode(), crate::layout::shell::PointerMode::None);
    assert_eq!(osd.reserve(), 0);
    assert_eq!((osd.fade_ms(true), osd.fade_ms(false)), (0, 150));

    // E3: the dock section is the single authority for the dock, and the
    // window manager synthesises its shell surface from it -- so there must
    // be no `shell_surface` entry for it, and the synthesis must produce a
    // surface that is client-sized, unpainted, in the top band.
    assert!(
        !packaged.shell_surfaces.iter().any(|s| s.url.contains("camellia_dock")),
        "the dock is synthesised from `dock`, never listed under `shell_surface`"
    );
    assert_eq!(
        packaged.dock,
        crate::wm::DockConfig::default(),
        "the packaged dock section must agree with the code defaults"
    );
    let dock = packaged.dock.shell_spec().expect("the packaged dock is enabled");
    assert_eq!(crate::layout::shell::child_name(&dock), "dock");
    assert_eq!(dock.anchor(), crate::layout::shell::Anchor::Bottom);
    assert_eq!(dock.layer(), crate::layout::Layer::Top);
    assert_eq!(dock.autohide(), crate::layout::shell::Autohide::Dodge);
    assert_eq!(dock.size, 0, "the depth comes from the dock's SetShellSize");
    assert!(dock.background.is_empty(), "the dock paints its own pill");
    assert_eq!(dock.reserve(), 0, "a dodging dock reserves no strut");
    // And under `never` it would reserve its reported depth plus margin.
    let mut never = dock.clone();
    never.autohide = "never".into();
    let never =
        never.with_reported(Some(crate::layout::shell::ShellSize { width: 600, height: 64 }));
    assert_eq!(never.reserve(), 64 + packaged.dock.margin);

    // E4: the launcher is synthesised the same way -- centred, overlay,
    // toggleable, client-sized, unpainted -- and the packaged section agrees
    // with the code defaults.
    assert!(
        !packaged.shell_surfaces.iter().any(|s| s.url.contains("camellia_launcher")),
        "the launcher is synthesised from `launcher`, never listed under `shell_surface`"
    );
    assert_eq!(packaged.launcher, crate::wm::LauncherConfig::default());
    let launcher = packaged.launcher.shell_spec().expect("the packaged launcher is enabled");
    assert_eq!(crate::layout::shell::child_name(&launcher), "launcher");
    assert_eq!(launcher.anchor(), crate::layout::shell::Anchor::Center);
    assert_eq!(launcher.layer(), crate::layout::Layer::Overlay);
    assert!(launcher.toggle);
    assert_eq!(launcher.reserve(), 0);
    assert!(launcher.background.is_empty());
    assert_eq!(
        packaged.keybindings.get("Mod+Enter").map(String::as_str),
        Some("launcher"),
        "Mod+Enter opens the launcher"
    );
}

/// E3: the synthesised dock spec follows the position and refuses the
/// anchors a dock cannot have.
#[test]
fn the_dock_spec_follows_its_position_and_can_be_disabled() {
    use crate::layout::shell::Anchor;
    use crate::wm::DockConfig;
    let mut dock = DockConfig::default();
    assert_eq!(dock.shell_spec().unwrap().anchor(), Anchor::Bottom);
    dock.position = "left".into();
    assert_eq!(dock.shell_spec().unwrap().anchor(), Anchor::Left);
    dock.position = "Right".into();
    assert_eq!(dock.shell_spec().unwrap().anchor(), Anchor::Right);
    dock.position = "top".into();
    assert_eq!(dock.shell_spec().unwrap().anchor(), Anchor::Bottom, "a dock is never a top bar");
    dock.position = "fill".into();
    assert_eq!(dock.shell_spec().unwrap().anchor(), Anchor::Bottom);
    dock.enabled = false;
    assert!(dock.shell_spec().is_none());
}

/// E3: the dock's margin scales with the desktop like a shell surface's;
/// `icon_size` does not (the client runtime scales it).
#[test]
fn the_dock_margin_scales_and_the_icon_size_does_not() {
    let mut cfg = crate::wm::AppConfig::default();
    cfg.dock.margin = 8;
    cfg.dock.icon_size = 48;
    crate::wm::scale_config_in_place(&mut cfg, crate::render::scale::UiScale::new(1.5));
    assert_eq!(cfg.dock.margin, 12);
    assert_eq!(cfg.dock.icon_size, 48);
}

/// A13: the two cycle actions, and the key they are bound to.
///
/// `parse_key` had no `TAB` entry before this task, so a `Mod+Tab` line in the
/// config parsed to `None` and was silently skipped -- which would have looked
/// exactly like the host desktop swallowing the chord.
#[test]
fn a13_cycle_actions_and_tab_key_parse() {
    use crate::keyboard::{Action, parse_key};
    assert_eq!(Action::parse("focus_next"), Some(Action::FocusNext));
    assert_eq!(Action::parse("focus_prev"), Some(Action::FocusPrev));
    assert_ne!(Action::parse("focus_next"), Action::parse("focus_right"));
    assert_eq!(parse_key("Tab"), Some(fidl_fuchsia_input::Key::Tab));
    assert_eq!(parse_key("TAB"), Some(fidl_fuchsia_input::Key::Tab));

    // The chord must survive `KeyCombo::parse`, not just `parse_key`.
    let combo = crate::keyboard::KeyCombo::parse("Mod+Shift+Tab").expect("Mod+Shift+Tab parses");
    assert!(combo.mod_key && combo.shift);
    assert_eq!(combo.key, fidl_fuchsia_input::Key::Tab);
}

/// A13 §2.3: what each key does to a live cycle session.
#[test]
fn a13_cycle_key_effects() {
    use crate::keyboard::{CycleKey, cycle_key_effect};
    use fidl_fuchsia_input::Key;

    use crate::keyboard::Action;

    // The step is the *bound action*, whatever key carries it. The first
    // version asked `key == Tab` and forward cycling died the moment the
    // chord moved to Mod+A: the step committed its own session, so every
    // press restarted a one-step walk and only ever reached the second
    // window. Backwards looked fine, because a one-step walk backwards from a
    // freshly-bumped origin *is* the next window down each time -- which is
    // why this read as a FEMU quirk on the device.
    for key in [Key::Tab, Key::A, Key::GraveAccent] {
        assert_eq!(cycle_key_effect(key, Some(&Action::FocusNext)), CycleKey::Step);
        assert_eq!(cycle_key_effect(key, Some(&Action::FocusPrev)), CycleKey::Step);
    }
    // ...and a key that merely *used* to be the step key is not one.
    assert_eq!(cycle_key_effect(Key::Tab, None), CycleKey::Commit);
    // Another hotkey ends the walk, rather than silently riding it.
    assert_eq!(cycle_key_effect(Key::M, Some(&Action::Minimize)), CycleKey::Commit);
    assert_eq!(cycle_key_effect(Key::Escape, None), CycleKey::Cancel);
    // The one that matters: on FEMU the modifier's own release arrives
    // 0.345 ms after its press (C6a §12). Were that an end, the session would
    // close after every single step and the third window would be unreachable.
    for key in [Key::LeftAlt, Key::RightAlt, Key::LeftMeta, Key::LeftShift, Key::LeftCtrl] {
        assert_eq!(cycle_key_effect(key, None), CycleKey::Ignore, "{key:?} must not end a cycle");
    }
    for key in [Key::A, Key::Enter, Key::Space, Key::Key1] {
        assert_eq!(cycle_key_effect(key, None), CycleKey::Commit, "{key:?} must end a cycle");
    }
}

/// C6b's action must round-trip from the config file, since the binding is
/// the *only* way to reach the mode -- there is no default hard-coded chord.
#[test]
fn grab_mode_action_parses_from_config() {
    use crate::keyboard::Action;
    assert_eq!(Action::parse("grab_mode"), Some(Action::GrabMode));
    assert_eq!(Action::parse("cycle_layout"), Some(Action::CycleLayout));
    assert_eq!(Action::parse("resize_mode"), Some(Action::ResizeMode));
    assert_eq!(Action::parse("grab"), None);
}

/// `minimize` and `restore_or_minimize` are different verbs and must not be
/// confused: `Mod+Down` un-manages a maximized window *instead* of minimizing
/// it, while `Mod+M` always minimizes.
#[test]
fn minimize_and_restore_or_minimize_are_distinct_actions() {
    use crate::keyboard::Action;
    assert_eq!(Action::parse("minimize"), Some(Action::Minimize));
    assert_eq!(Action::parse("restore_or_minimize"), Some(Action::RestoreOrMinimize));
    assert_ne!(Action::parse("minimize"), Action::parse("restore_or_minimize"));
}

#[test]
fn test_action_parsing() {
    use crate::keyboard::Action;

    assert_eq!(Action::parse("focus_left"), Some(Action::FocusLeft));
    assert_eq!(Action::parse("toggle_float"), Some(Action::ToggleFloat));
    assert_eq!(
        Action::parse("launch:org.camelliadesktop.CosmicHello"),
        Some(Action::Launch("org.camelliadesktop.CosmicHello".to_string()))
    );
    assert_eq!(Action::parse("unknown_action"), None);
}

#[test]
fn test_a6_action_parsing() {
    use crate::keyboard::Action;

    assert_eq!(Action::parse("maximize"), Some(Action::Maximize));
    assert_eq!(Action::parse("fullscreen"), Some(Action::Fullscreen));
    assert_eq!(Action::parse("restore_or_minimize"), Some(Action::RestoreOrMinimize));
    assert_eq!(Action::parse("snap_left"), Some(Action::SnapLeft));
    assert_eq!(Action::parse("snap_right"), Some(Action::SnapRight));
    assert_eq!(Action::parse("restore_last"), Some(Action::RestoreLast));
}

#[test]
fn test_a9_workspace_action_parsing() {
    use crate::keyboard::Action;

    // 1-indexed in config, 0-indexed internally.
    assert_eq!(Action::parse("workspace:1"), Some(Action::SwitchWorkspace(0)));
    assert_eq!(Action::parse("workspace:4"), Some(Action::SwitchWorkspace(3)));
    assert_eq!(Action::parse("move_to_workspace:2"), Some(Action::MoveToWorkspace(1)));
    // 0 and garbage are rejected.
    assert_eq!(Action::parse("workspace:0"), None);
    assert_eq!(Action::parse("workspace:x"), None);
}

#[test]
fn test_workspaces_config_parsing() {
    let config = crate::wm::AppConfig::from_ron("(workspaces: (count: 6))").unwrap();
    assert_eq!(config.workspaces.count, 6);

    // Default when omitted.
    let empty = crate::wm::AppConfig::from_ron("()").unwrap();
    assert_eq!(empty.workspaces.count, 4);
}

#[test]
fn test_extract_initial_window_state() {
    use crate::layout::WindowState;
    use crate::wm::extract_initial_window_state;
    use fidl_fuchsia_element as element;

    // No annotations → None.
    assert_eq!(extract_initial_window_state(&element::ViewSpec::default()), None);

    let spec = element::ViewSpec {
        annotations: Some(vec![element::Annotation {
            key: element::AnnotationKey {
                namespace: "camellia".to_string(),
                value: "window_state".to_string(),
            },
            value: element::AnnotationValue::Text("maximized".to_string()),
        }]),
        ..Default::default()
    };
    assert_eq!(extract_initial_window_state(&spec), Some(WindowState::Maximized));

    // Unknown value → None.
    let spec_bad = element::ViewSpec {
        annotations: Some(vec![element::Annotation {
            key: element::AnnotationKey {
                namespace: "camellia".to_string(),
                value: "window_state".to_string(),
            },
            value: element::AnnotationValue::Text("wobbly".to_string()),
        }]),
        ..Default::default()
    };
    assert_eq!(extract_initial_window_state(&spec_bad), None);
}

#[test]
fn test_app_config_parsing() {
    let doc = r##"(
        layout: (inner_gap: 8, outer_gap: 12),
        struts: (top: 40, bottom: 60),
        theme: (focused_color: "#112233"),
    )"##;
    let config = crate::wm::AppConfig::from_ron(doc).unwrap();
    assert_eq!(config.layout.inner_gap, 8);
    assert_eq!(config.layout.outer_gap, 12);
    assert_eq!(config.struts.top, 40);
    assert_eq!(config.struts.bottom, 60);
    assert_eq!(config.struts.left, 0);
    assert_eq!(config.theme.focused_color, "#112233");
    assert_eq!(config.theme.title_bar_height, 43); // default (C19)
}

#[test]
fn test_layout_gaps() {
    use crate::layout::{Rect as LayoutRect, TileId, Workspace};

    let mut ws = Workspace::new();
    ws.set_gaps(10, 15);

    let root = LayoutRect { x: 0, y: 0, w: 1000, h: 800 };
    ws.insert(TileId("a".to_string()), root);
    ws.toggle_float(&TileId("a".to_string())); // Tiled
    ws.insert(TileId("b".to_string()), root);
    ws.toggle_float(&TileId("b".to_string())); // Tiled

    let placements = ws.arrange(root);
    assert_eq!(placements.len(), 2);

    // With inner_gap = 10, outer_gap = 15:
    // Left window (a): left=15 (outer), right=5 (inner/2), top=15 (outer), bottom=15 (outer)
    // Right window (b): left=5 (inner/2), right=15 (outer), top=15 (outer), bottom=15 (outer)
    let rect_a = placements[0].rect;
    let rect_b = placements[1].rect;

    assert_eq!(rect_a.x, 15);
    assert_eq!(rect_a.y, 15);
    assert_eq!(rect_a.w, 500 - 15 - 5); // 480
    assert_eq!(rect_a.h, 800 - 30); // 770

    assert_eq!(rect_b.x, 500 + 5); // 505
    assert_eq!(rect_b.y, 15);
    assert_eq!(rect_b.w, 500 - 5 - 15); // 480
    assert_eq!(rect_b.h, 800 - 30); // 770
}

#[test]
fn test_custom_mod_key() {
    use crate::keyboard::KeyCombo;
    use fidl_fuchsia_input::Key;
    use fidl_fuchsia_ui_input3 as input3;

    let combo = KeyCombo::parse("Mod+H").unwrap();

    let event = input3::KeyEvent {
        key: Some(Key::H),
        type_: Some(input3::KeyEventType::Pressed),
        ..Default::default()
    };

    assert!(!combo.matches(&event, false, "Mod"));
    assert!(combo.matches(&event, true, "CapsLock"));
}

#[test]
fn mod_space_and_mod_shift_space_are_distinct_under_leftalt() {
    use crate::keyboard::KeyCombo;
    use fidl_fuchsia_input::Key;
    use fidl_fuchsia_ui_input3 as input3;

    let toggle = KeyCombo::parse("Mod+Space").unwrap();
    let cycle = KeyCombo::parse("Mod+Shift+Space").unwrap();

    let alt_space = input3::KeyEvent {
        key: Some(Key::Space),
        type_: Some(input3::KeyEventType::Pressed),
        modifiers: Some(input3::Modifiers::LEFT_ALT | input3::Modifiers::ALT),
        ..Default::default()
    };
    assert!(toggle.matches(&alt_space, true, "LEFTALT"));
    assert!(!cycle.matches(&alt_space, true, "LEFTALT"));

    let alt_shift_space = input3::KeyEvent {
        key: Some(Key::Space),
        type_: Some(input3::KeyEventType::Pressed),
        modifiers: Some(
            input3::Modifiers::LEFT_ALT
                | input3::Modifiers::ALT
                | input3::Modifiers::LEFT_SHIFT
                | input3::Modifiers::SHIFT,
        ),
        ..Default::default()
    };
    assert!(!toggle.matches(&alt_shift_space, true, "LEFTALT"));
    assert!(cycle.matches(&alt_shift_space, true, "LEFTALT"));
}

#[test]
fn test_tiling_mode_workspace_transitions() {
    use crate::layout::{Rect as LayoutRect, TileId, Workspace};

    let mut ws = Workspace::new();
    let root = LayoutRect { x: 0, y: 0, w: 1000, h: 800 };

    let a = TileId("a".to_string());
    let b = TileId("b".to_string());

    ws.insert(a.clone(), root);
    ws.insert(b.clone(), root);

    // By default, they are inserted as floating
    assert!(ws.is_floating(&a));
    assert!(ws.is_floating(&b));

    let rect_a_orig = ws.floating_rect(&a).unwrap();
    let rect_b_orig = ws.floating_rect(&b).unwrap();

    // Emulate entering tiling mode: toggle all floating to tiled
    if ws.is_floating(&a) {
        ws.toggle_float(&a);
    }
    if ws.is_floating(&b) {
        ws.toggle_float(&b);
    }

    assert!(!ws.is_floating(&a));
    assert!(!ws.is_floating(&b));

    // Emulate exiting tiling mode: toggle back to float and restore original rects
    if !ws.is_floating(&a) {
        ws.toggle_float(&a);
        ws.set_floating_rect(&a, rect_a_orig);
    }
    if !ws.is_floating(&b) {
        ws.toggle_float(&b);
        ws.set_floating_rect(&b, rect_b_orig);
    }

    assert!(ws.is_floating(&a));
    assert!(ws.is_floating(&b));
    assert_eq!(ws.floating_rect(&a).unwrap(), rect_a_orig);
    assert_eq!(ws.floating_rect(&b).unwrap(), rect_b_orig);
}

// --- Drag-to-edge snap zones: hysteresis at the band boundary -------------
//
// A snap preview covers half the screen (or all of it, for Maximize), and a
// toggle marks that whole rect as damage. A pointer parked on a boundary must
// therefore settle rather than re-classify every frame.

use crate::wm::{SNAP_EDGE_PX, SNAP_HYSTERESIS_PX, SnapZone, snap_zone_at};

fn work_area() -> Rect {
    Rect { x: 0, y: 0, w: 1000, h: 800 }
}

#[test]
fn snap_zones_classify_from_no_candidate() {
    let w = work_area();
    assert_eq!(snap_zone_at(w, 500.0, 5.0, None), Some(SnapZone::Maximize));
    assert_eq!(snap_zone_at(w, 5.0, 400.0, None), Some(SnapZone::Left));
    assert_eq!(snap_zone_at(w, 995.0, 400.0, None), Some(SnapZone::Right));
    assert_eq!(snap_zone_at(w, 500.0, 400.0, None), None);
}

#[test]
fn snap_zone_holds_past_its_entry_threshold() {
    let w = work_area();
    // Just outside the Left band: not entered from nothing...
    let just_outside = SNAP_EDGE_PX + 1.0;
    assert_eq!(snap_zone_at(w, just_outside, 400.0, None), None);
    // ...but held when Left is already the candidate.
    assert_eq!(
        snap_zone_at(w, just_outside, 400.0, Some(SnapZone::Left)),
        Some(SnapZone::Left),
        "hysteresis must keep the current zone past its entry threshold"
    );
    // And released once past the widened band.
    let past_hysteresis = SNAP_EDGE_PX + SNAP_HYSTERESIS_PX + 1.0;
    assert_eq!(snap_zone_at(w, past_hysteresis, 400.0, Some(SnapZone::Left)), None);
}

/// The regression this exists for: a pointer sitting exactly on the boundary
/// must produce a stable classification, not a per-frame flip. Each flip would
/// damage half the screen.
#[test]
fn pointer_on_the_boundary_does_not_oscillate() {
    let w = work_area();
    let boundary = SNAP_EDGE_PX;
    let mut current = None;
    let mut flips = 0;
    // Jitter of well under the hysteresis band, as a resampled pointer at rest
    // on the boundary would produce.
    for i in 0..200 {
        let jitter = if i % 2 == 0 { -0.4 } else { 0.4 };
        let next = snap_zone_at(w, boundary + jitter, 400.0, current);
        if next != current {
            flips += 1;
        }
        current = next;
    }
    assert_eq!(flips, 1, "expected one settle, got {flips} preview toggles");
    assert_eq!(current, Some(SnapZone::Left));
}

/// Hysteresis widens only the zone we are already in. A different zone must
/// still be entered on the normal threshold, or the sticky top band would
/// swallow the corners.
#[test]
fn hysteresis_does_not_widen_a_zone_we_are_not_in() {
    let w = work_area();
    let just_outside_top = SNAP_EDGE_PX + 1.0;
    // Holding Left does not grant Maximize any extra depth.
    assert_eq!(
        snap_zone_at(w, 500.0, just_outside_top, Some(SnapZone::Left)),
        None,
        "a non-current zone must use the normal entry threshold"
    );
    assert_eq!(
        snap_zone_at(w, 500.0, just_outside_top, Some(SnapZone::Maximize)),
        Some(SnapZone::Maximize)
    );
}

#[test]
fn snap_zones_need_a_work_area() {
    let empty = Rect { x: 0, y: 0, w: 0, h: 0 };
    assert_eq!(snap_zone_at(empty, 0.0, 0.0, None), None);
    assert_eq!(snap_zone_at(empty, 0.0, 0.0, Some(SnapZone::Left)), None);
}

// --- G1: UI scaling ------------------------------------------------------

/// The identity property, and the one B8's goldens depend on: at `scale = 1.0`
/// the config that reaches every consumer is byte-for-byte the one that was
/// parsed. A scaled desktop is a feature; a scaled-by-one desktop that differs
/// from today by a pixel is a regression, and it would churn all ten goldens.
#[test]
fn scaling_at_one_changes_nothing() {
    use crate::render::scale::UiScale;
    use crate::wm::{AppConfig, scale_config_in_place};

    let packaged: AppConfig =
        crate::wm::AppConfig::from_ron(crate::wm::default_config_text()).unwrap();
    let mut scaled = packaged.clone();
    scale_config_in_place(&mut scaled, UiScale::new(1.0));
    assert_eq!(scaled, packaged, "a unit scale must be the exact identity");
}

/// Design units become device pixels, once, with one rounding rule.
#[test]
fn a_scaled_config_is_in_device_pixels() {
    use crate::render::scale::UiScale;
    use crate::wm::{AppConfig, scale_config_in_place};

    let mut cfg: AppConfig =
        crate::wm::AppConfig::from_ron(crate::wm::default_config_text()).unwrap();
    let before = cfg.clone();
    scale_config_in_place(&mut cfg, UiScale::new(1.5));

    // C2 §11's header numbers, at 1.5.
    assert_eq!(cfg.theme.title_bar_height, 65); // C19: 43 x 1.5 = 64.5
    assert_eq!(cfg.theme.close_button_size, 48);
    assert_eq!(cfg.theme.control_icon_size, 24);
    assert_eq!(cfg.theme.corner_radius, 15, "C11's fallback radius, 10");
    assert_eq!(cfg.theme.shadow_margin, 60, "C18's fallback shadow, 40");
    // Type stays fractional: 14.0 -> 21.0 here, but never rounded on the way.
    assert_eq!(cfg.theme.title_font_px, before.theme.title_font_px * 1.5);
    // Desktop composition scales with the chrome it frames.
    assert_eq!(cfg.layout.inner_gap, 15);
    assert_eq!(cfg.layout.outer_gap, 23); // 22.5
    // E1/E2: a 36-unit panel is 54 px at 1.5, and its strut with it.
    if let Some(spec) = cfg.shell_surfaces.first() {
        assert_eq!(spec.size, 54);
        assert_eq!(spec.exclusive_zone, Some(54));
    }

    // Pointer *feel* is measured in physical travel and real time: a person's
    // hand does not scale, and neither do colours or durations.
    assert_eq!(cfg.input.drag_slop_px, before.input.drag_slop_px);
    assert_eq!(cfg.input.double_click_slop_px, before.input.double_click_slop_px);
    assert_eq!(cfg.input.double_click_ms, before.input.double_click_ms);
    assert_eq!(cfg.animations.duration_scale, before.animations.duration_scale);
    assert_eq!(cfg.theme.focused_color, before.theme.focused_color);
    assert_eq!(cfg.theme.shadow_opacity_focused, before.theme.shadow_opacity_focused);
}

/// C5's standing requirement survives scaling: the ring fills the gutter the
/// border reserves, so if they were equal they must stay equal — at every
/// scale, including the fractional ones where two independent roundings could
/// land a pixel apart.
#[test]
fn the_ring_and_the_border_stay_equal_at_every_scale() {
    use crate::render::scale::UiScale;
    use crate::wm::{AppConfig, scale_config_in_place};

    for factor in [1.0f32, 1.1, 1.2, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
        let mut cfg: AppConfig =
            crate::wm::AppConfig::from_ron(crate::wm::default_config_text()).unwrap();
        assert_eq!(cfg.theme.ring_width, cfg.theme.floating_border, "premise");
        scale_config_in_place(&mut cfg, UiScale::new(factor));
        assert_eq!(
            cfg.theme.ring_width, cfg.theme.floating_border,
            "ring and border drifted apart at {factor}"
        );
    }
}

/// G3, restated by C10 and C11: camellia-dark's chrome table, as the
/// provider derives it (the values `camellia_settings`' lint holds the
/// packaged fallback to). Overlaid on the packaged defaults it changes **no
/// colour and no chrome metric**: the fallback is camellia-dark's. Only the
/// gaps move (the configuration's own tiling gaps, which the theme owns) and
/// the panel backdrop, `"theme"`, becomes the header colour it names.
#[test]
fn camellia_dark_overlaid_on_the_defaults_moves_no_colour() {
    use crate::wm::{AppConfig, default_config_text, overlay_theme};
    use fidl_camellia_settings::{Chrome, Color, Shadow};
    let hex = |v: u32, a: f32| Color {
        r: (v >> 16) as f32 / 255.0,
        g: ((v >> 8) & 0xff) as f32 / 255.0,
        b: (v & 0xff) as f32 / 255.0,
        a,
    };
    let chrome = Chrome {
        is_dark: Some(true),
        accent: Some(hex(0x4fbf97, 1.0)),
        ring_focused: Some(hex(0x4fbf97, 1.0)),
        ring_muted: Some(hex(0x484848, 1.0)),
        unfocused_text: Some(hex(0x727272, 1.0)),
        control_spacing: Some(8),
        ring_width: Some(2),
        header_bg: Some(hex(0x1e1e1e, 1.0)),
        header_on: Some(hex(0xeeeeee, 1.0)),
        desktop_bg: Some(hex(0x161616, 1.0)),
        window_radius: Some(10),
        popup_radius: Some(10),
        gaps_outer: Some(0),
        gaps_inner: Some(8),
        control_hover: Some(hex(0x636363, 0x33 as f32 / 255.0)),
        control_radius: Some(160),
        shadow: Some(Shadow {
            margin: Some(40),
            offset_y: Some(12),
            opacity_focused: Some(0.80),
            opacity_unfocused: Some(0.55),
            color: Some(hex(0x000000, 1.0)),
            ..Default::default()
        }),
        bar_menu_gap: Some(6),
        ..Default::default()
    };
    let base = AppConfig::from_ron(default_config_text()).unwrap();
    let mut themed = base.clone();
    overlay_theme(&mut themed, &chrome);

    let mut expected = base.clone();
    expected.layout.outer_gap = 0;
    expected.layout.inner_gap = 8;
    for spec in expected.shell_surfaces.iter_mut().filter(|s| !s.background.is_empty()) {
        spec.background = "#1e1e1e".into();
    }
    assert_eq!(themed, expected, "something moved: the fallback is not camellia-dark's");
    assert_eq!(themed.theme.ring_width, themed.theme.floating_border);
}

/// C11: the hairline and the unfocused text are two colours, and SSD controls
/// take the theme's spacing.
#[test]
fn unfocused_text_and_control_spacing_come_from_the_theme() {
    use crate::wm::{AppConfig, default_config_text, overlay_theme};
    use fidl_camellia_settings::{Chrome, Color};
    let grey = |v: f32| Color { r: v, g: v, b: v, a: 1.0 };
    let mut cfg = AppConfig::from_ron(default_config_text()).unwrap();
    overlay_theme(
        &mut cfg,
        &Chrome {
            ring_muted: Some(grey(0.25)),
            unfocused_text: Some(grey(0.5)),
            control_spacing: Some(4),
            ..Default::default()
        },
    );
    assert_eq!(cfg.theme.ring_muted_color, "#404040");
    assert_eq!(cfg.theme.unfocused_color, "#808080");
    assert_eq!(cfg.theme.control_spacing, 4);
    // A provider without the new field: the muted ring serves both, as before.
    let mut old = AppConfig::from_ron(default_config_text()).unwrap();
    overlay_theme(&mut old, &Chrome { ring_muted: Some(grey(0.25)), ..Default::default() });
    assert_eq!(old.theme.unfocused_color, "#404040");
}

/// C11: the control gap is the rounded pitch less the rounded button, so the
/// third button's edge is within half a pixel of `3 * (size + gap) * scale`.
#[test]
fn the_control_pitch_is_rounded_once() {
    use crate::render::scale::UiScale;
    use crate::wm::{AppConfig, default_config_text, scale_config_in_place};
    for (gap, s) in [(4u32, 1.35f32), (8, 1.35), (4, 1.25), (8, 1.5), (6, 2.0)] {
        let mut cfg = AppConfig::from_ron(default_config_text()).unwrap();
        cfg.theme.control_spacing = gap;
        let size = cfg.theme.close_button_size;
        scale_config_in_place(&mut cfg, UiScale::new(s));
        let pitch = (cfg.theme.close_button_size + cfg.theme.control_spacing) as f32;
        let exact = (size + gap) as f32 * s;
        assert!((pitch - exact).abs() <= 0.5, "gap {gap} at {s}: {pitch} vs {exact}");
    }
}

/// G3: a theme with a different radius and ring width re-derives every
/// dependent number, and the ring and the border still move together.
#[test]
fn a_theme_with_a_square_corner_and_a_thin_ring_is_honoured() {
    use crate::wm::{AppConfig, default_config_text, overlay_theme};
    use fidl_camellia_settings::{Chrome, Color};
    let chrome = Chrome {
        ring_width: Some(1),
        window_radius: Some(2),
        popup_radius: Some(2),
        gaps_outer: Some(0),
        gaps_inner: Some(12),
        ring_focused: Some(Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
        ..Default::default()
    };
    let mut cfg = AppConfig::from_ron(default_config_text()).unwrap();
    overlay_theme(&mut cfg, &chrome);
    assert_eq!(cfg.theme.corner_radius, 2);
    assert_eq!(cfg.theme.popup_corner_radius, 2);
    assert_eq!((cfg.theme.ring_width, cfg.theme.floating_border), (1, 1));
    assert_eq!((cfg.layout.outer_gap, cfg.layout.inner_gap), (0, 12));
    assert_eq!(cfg.theme.ring_focused_color, "#000000");
    // Absent fields leave the fallback alone.
    assert_eq!(cfg.theme.focused_color, "#1e1e1e");
}

/// G5: the theme's header colour repaints every shell surface's backdrop
/// **except** one that asked for none. E1 defines an empty `background` as
/// "paint nothing"; the wallpaper layer relies on it, and the overlay used
/// to override it because no surface had ever asked.
#[test]
fn the_theme_overlay_leaves_an_empty_shell_backdrop_empty() {
    use crate::wm::{AppConfig, default_config_text, overlay_theme};
    use fidl_camellia_settings::{Chrome, Color};
    let chrome =
        Chrome { header_bg: Some(Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), ..Default::default() };
    let mut cfg = AppConfig::from_ron(default_config_text()).unwrap();
    let before: Vec<String> = cfg.shell_surfaces.iter().map(|s| s.background.clone()).collect();
    assert!(before.iter().any(|b| b.is_empty()), "the packaged set has a backdrop-less surface");
    assert!(before.iter().any(|b| !b.is_empty()), "...and one with a backdrop");
    overlay_theme(&mut cfg, &chrome);
    for (spec, was) in cfg.shell_surfaces.iter().zip(&before) {
        if was.is_empty() {
            assert!(spec.background.is_empty(), "{} gained a backdrop", spec.url);
        } else {
            assert_eq!(spec.background, "#ff0000", "{} was not restyled", spec.url);
        }
    }
}

/// A12: the event-to-table mapping at the seam. Shift is either shift key,
/// AltGr is the right Alt or the pipeline's ALT_GRAPH, Caps is the *lock
/// state*; Ctrl/Meta make a press a shortcut (design §3.4); Alt does not.
#[test]
fn a12_key_mods_and_shortcut_from_an_input3_event() {
    use crate::keyboard::{is_shortcut, key_mods};
    use fidl_fuchsia_ui_input3::{KeyEvent, LockState, Modifiers};
    let ev = |mods: Modifiers, lock: LockState| KeyEvent {
        modifiers: Some(mods),
        lock_state: Some(lock),
        ..Default::default()
    };
    let m = key_mods(&ev(Modifiers::LEFT_SHIFT | Modifiers::SHIFT, LockState::empty()));
    assert!(m.shift && !m.altgr && !m.caps);
    let m = key_mods(&ev(Modifiers::RIGHT_ALT | Modifiers::ALT, LockState::empty()));
    assert!(m.altgr, "right Alt is AltGr");
    let m = key_mods(&ev(Modifiers::ALT_GRAPH, LockState::empty()));
    assert!(m.altgr);
    let m = key_mods(&ev(Modifiers::LEFT_ALT | Modifiers::ALT, LockState::empty()));
    assert!(!m.altgr, "left Alt (Mod) is not AltGr");
    // Caps is the lock, not the key.
    let m = key_mods(&ev(Modifiers::CAPS_LOCK, LockState::empty()));
    assert!(!m.caps);
    let m = key_mods(&ev(Modifiers::empty(), LockState::CAPS_LOCK));
    assert!(m.caps);
    assert!(is_shortcut(&ev(Modifiers::LEFT_CTRL | Modifiers::CTRL, LockState::empty())));
    assert!(is_shortcut(&ev(Modifiers::META, LockState::empty())));
    assert!(!is_shortcut(&ev(Modifiers::LEFT_ALT | Modifiers::SHIFT, LockState::empty())));
    assert!(!is_shortcut(&KeyEvent::default()));
}

/// C14: the panel's readability floor from the packaged configuration --
/// the wallpaper the active mode names, under the fallback's colours
/// (camellia-dark's light text on its slate header).
#[test]
fn the_panel_floor_follows_the_wallpaper_under_it() {
    use crate::wm::{AppConfig, default_config_text, panel_floor};
    let cfg = AppConfig::from_ron(default_config_text()).unwrap();
    let bg = |dark: &str| camellia_wallpapers::BackgroundConfig {
        wallpaper_dark: dark.into(),
        wallpaper_light: String::new(),
        scaling: String::new(),
    };
    // Series of Tubes dark's near-black top: light text reads, the bar stays clear.
    assert_eq!(panel_floor(&cfg, &bg("series-of-tubes-dark"), true), 0.0);
    // Drool's light-blue top under light text: the header fades in.
    let raised = panel_floor(&cfg, &bg("drool-light"), true);
    assert!(raised > 0.5 && raised <= 1.0, "{raised}");
    // No wallpaper: the slate desktop colour, which reads.
    assert_eq!(panel_floor(&cfg, &bg(""), true), 0.0);
    // No wallpaper layer configured: the desktop colour too, whatever is named.
    let mut bare = cfg.clone();
    bare.shell_surfaces.retain(|s| !s.fills_display());
    assert_eq!(panel_floor(&bare, &bg("drool-light"), true), 0.0);
    // No panel: nothing to raise.
    let mut none = cfg.clone();
    none.shell_surfaces.clear();
    assert_eq!(panel_floor(&none, &bg("drool-light"), true), 0.0);
}

/// C14: `"theme"` is the header colour; `""` paints nothing.
#[test]
fn the_theme_backdrop_keyword_resolves_to_the_header_colour() {
    use crate::wm::{AppConfig, default_config_text, parse_hex_color, shell_backdrop};
    let cfg = AppConfig::from_ron(default_config_text()).unwrap();
    assert_eq!(shell_backdrop("theme", &cfg.theme), parse_hex_color("#1e1e1e"));
    assert_eq!(shell_backdrop("#123456", &cfg.theme), parse_hex_color("#123456"));
    assert_eq!(shell_backdrop("", &cfg.theme), None);
}

/// G4b review finding 4: the band metrics are user-writable, so a hostile
/// value is clamped before use, and the band geometry itself never overflows
/// (a panic here, with debug assertions on, would take the desktop down).
#[test]
fn huge_band_metrics_are_clamped_and_cannot_overflow() {
    use crate::render::hover::{self, MAX_BAND_METRIC};
    let mut cfg = crate::wm::AppConfig::default();
    cfg.theme.grab_outset = u32::MAX;
    cfg.theme.grab_margin = 2_000_000_000;
    cfg.theme.grab_top_inset = u32::MAX;
    cfg.theme.corner_reach = u32::MAX;
    cfg.theme.hover_hysteresis = u32::MAX;
    crate::config::clamp_band_metrics(&mut cfg);
    for v in [
        cfg.theme.grab_outset,
        cfg.theme.grab_margin,
        cfg.theme.grab_top_inset,
        cfg.theme.corner_reach,
        cfg.theme.hover_hysteresis,
    ] {
        assert!(v <= MAX_BAND_METRIC, "{v}");
    }
    // And unclamped, the geometry saturates rather than panicking.
    let m = hover::ChromeMetrics {
        grab_outset: u32::MAX,
        grab_margin: u32::MAX,
        grab_top_inset: u32::MAX,
        corner_reach: u32::MAX,
        hover_hysteresis: u32::MAX,
        ..Default::default()
    };
    // A window on the display (windows always are); the metrics and the
    // pointer are the extreme inputs.
    let cell = crate::layout::Rect { x: 100, y: 100, w: 400, h: 300 };
    let _ = hover::grab_rect(cell, m);
    let w = vec![hover::HitWindow::new(
        crate::layout::TileId("w".into()),
        cell,
        crate::layout::WindowMode::Floating,
        crate::render::decorations::DecorationMode::Ssd,
    )];
    let mut h = hover::HoverTracker::new();
    let _ = h.update(&w, m, &crate::grabs::Grab::None, 0, 0);
    let _ = h.update(&w, m, &crate::grabs::Grab::None, i32::MAX, i32::MIN);
    let _ = h.update(&w, m, &crate::grabs::Grab::None, i32::MIN, i32::MAX);
    let _ = h.update(&w, m, &crate::grabs::Grab::None, 101, 101);
}

/// F3b: the power key's press is counted, its other edges only swallowed,
/// and no other key is touched.
#[test]
fn power_key_press_is_counted_and_every_edge_swallowed() {
    use crate::keyboard::power_key;
    use fidl_fuchsia_input::Key;
    use fidl_fuchsia_ui_input3::KeyEventType;
    assert_eq!(power_key(Some(Key::Power), KeyEventType::Pressed), Some(true));
    assert_eq!(power_key(Some(Key::Power), KeyEventType::Released), Some(false));
    assert_eq!(power_key(Some(Key::Power), KeyEventType::Sync), Some(false));
    assert_eq!(power_key(Some(Key::Power), KeyEventType::Cancel), Some(false));
    assert_eq!(power_key(Some(Key::Escape), KeyEventType::Pressed), None);
    assert_eq!(power_key(None, KeyEventType::Pressed), None);
}
