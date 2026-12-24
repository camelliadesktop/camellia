# camellia_e2e_tests

Hermetic end-to-end tests for the window manager (ROADMAP.md, Epic T, **T4**).
Each case builds its own realm -- the platform's test UI stack, the real
`camellia_wm`, and [puppet](../camellia_test_puppet/README.md) clients -- so it
runs under `fx test` on a device with **no session, no host script and no
state left behind**.

Design and results:
[documentation/t4_t5_hermetic_e2e.md](../documentation/t4_t5_hermetic_e2e.md).

## Running

```sh
fx test camellia_e2e_tests            # this package
fx test //src/camellia                # every Camellia test, this one included
fx test camellia_e2e_tests --count 10 # flakiness check
```

The package needs `--with //src/camellia:tests` in `fx set` (CLAUDE.md) and
an environment with Vulkan (FEMU has it). **Do not use `--no-build` after a
change**: `fx build <test>` does not publish, so `--no-build` runs the last
*published* package and a change appears to do nothing.

## The realm

```text
realm_builder:<n>/
  ui        test-ui-stack: Scenic on a fake display, scene_manager,
            the input pipeline, input-helper (fuchsia.ui.test.input)
  wm        camellia_wm (subpackage)
  icons     camellia_icons (subpackage)
  scene     local: fuchsia.session.scene.Manager -> GraphicalPresenter
  settings  local: camellia.settings.Config
  commands  local: one camellia.test.puppet.Controller per puppet (T5a)
  a, b, ..  camellia_test_puppet (subpackage), as the case asks
```

- **No WM test mode.** In a session the WM presents its root view with
  `fuchsia.session.scene.Manager.PresentRootView`. The test UI stack does not
  expose that protocol, but its `GraphicalPresenter` calls `PresentRootView`
  with the token it is handed, so the `scene` shim forwards one call to the
  other. It passes no `ViewController`: the stack treats that channel
  closing as a dismissal, which it does not support.
- **A fixed configuration.** `settings` serves the shipped `defaults.ron`
  plus `TEST_OVERRIDES` (scale 1.0, motion off, no shell surfaces, dock or
  launcher -- B8's deltas), merged by the settings provider's own
  `store.rs`, which the test compiles in. So a case runs on the product's
  defaults, exactly as the golden harness does.
- **Subpackages** mean a case runs the WM and puppet builds it was packaged
  with, never whatever the device has in base.

## Writing a case

```rust
#[fuchsia::test]
async fn my_case() -> Result<(), Error> {
    let mut d = Desktop::new(&["a", "b"]).await?;  // realm with two puppets
    let (a, b) = side_by_side(&mut d).await?;       // present both; snap b right
    d.click(x, y).await?;                           // input, waited until handled
    wait_focused(&d, a, "a").await?;                // WM and puppet agree
    d.wait_puppet("a", "one press", |t| {
        int_at(t, &["puppet", "presses_total"]) == Some(1)
    }).await?;
    Ok(())
}
```

- `Desktop::with_scale(&["a"], 1.5)` runs the realm at a fractional scale
  (G1); `Desktop::new` is 1.0.
- `d.command("a", Command::SetTitle(..))` sends puppet `a` a command (T5a);
  wait on its effect, never on time. `d.window_manager()` is E0's
  `WindowManager`, for what the WM tells a shell (`WatchWindows` titles).
- `Desktop::present(name)` presents a puppet the way `element_manager` does
  and returns its WM window id. The last window presented takes focus.
- Input: `tap(key)`, `hold(key)` / `release(key)` (the virtual keyboard
  really holds a key, which FEMU's host keyboard cannot), `move_to(x, y)` and
  `click(x, y)`. Each waits until the WM has **handled** it.
- Waits poll Inspect -- the WM's T2 facts (`input/*`, `windows/by_id/*`) or a
  puppet's `root/puppet/*` -- for up to 30 s, and fail with the last tree
  seen. **Never sleep for an outcome.**
- The puppet draws its own header (C6), so its content starts at the window's
  top-left (`csd_content_origin`), and the WM rasters no title for it.
- The second window cascades only 30 px from the first, which leaves no
  click target in the first's body. Use `side_by_side`, which separates them
  with `Mod+Right`, then `Window::exposed_body_point` to find where a click
  reaches a client.
- To assert that something did **not** happen, first wait for a later event
  that must arrive (e.g. type a key after a hotkey). Then read the tree:
  anything sent earlier has been delivered by then.

## Cases

| Case | Checks |
|---|---|
| `wm_presents_into_the_test_ui_stack` | the WM starts and presents (smoke) |
| `an_injected_key_reaches_the_wm` | synthetic keys reach the WM (smoke) |
| `injected_motion_reaches_the_wm` | homing and relative motion are exact (smoke) |
| `a_key_reaches_only_the_focused_app` | keys go to the focused window only |
| `click_raises_and_focuses` | a click focuses its window and reaches only that client |
| `a_hotkey_is_not_forwarded` | `Mod+Up` maximizes and the app never sees Up |
| `a_held_shift_follows_focus` | B25: a held modifier moves with focus |
| `typing_follows_focus_changes` | A15: after five focus changes, keys reach only the focused window |
| `a_popup_press_stays_in_the_popup` | E5 section 3: a press on a popup closed mid-press leaks nothing to the window under it |
| `a_retitle_reaches_the_wm` | C1b: a client title, CJK and emoji included, reaches the WM exactly |
| `client_state_requests_are_honoured` | C6c: maximize, restore, minimize requested by the client |
| `an_app_that_exits_releases_its_element` | an app that ends without closing its window can be started again |
| `an_app_starts_in_the_profiles_language_and_zone`, `an_app_starts_without_a_profile` | N1: the language and time zone an app starts with, and starting without them |
| `an_app_sets_the_cursor_over_its_content`, `an_app_hides_the_cursor_over_its_content_only` | G4b: an app's cursor shows over its content and nowhere else |
| `typing_hides_the_cursor_until_the_mouse_moves` | G4b |
| `a_window_resizes_from_its_wider_edges` | G4b: the resize band outside the edges and along the top |
| `the_spinner_animates_only_while_shown`, `a_spinner_ends_with_its_window` | presents stop when the spinner goes |
| `a_hung_app_gets_the_spinner_until_it_recovers` | G4c: an app that stops responding |
| `a_dialog_*`, `closing_a_dialog_unblocks_its_window` | S3.3: a dialog is centred, focused, modal, sized in the app's units, and minimizes with its window |
| `the_chooser_*`, `a_save_onto_an_existing_name_asks_to_replace`, `a_maximized_dialog_keeps_the_picker` | S3.4, S3.5: opening and saving through the file chooser |
| `a_second_request_for_one_window_is_busy`, `two_apps_each_get_their_own_dialog` | one chooser per window, and one per app at once |
| `closing_the_window_cancels_its_dialog`, `stopping_the_picker_fails_every_open_dialog` | a chooser that ends early answers the app |
| `pointer_hits_at_scale` | G1: at scale 1.5, 150 device px of motion is 100 logical px in the client |

The package also runs `camellia_settings/src/store.rs`'s own unit tests,
which come along with the shared source.
