# T4 + T5 — Hermetic end-to-end tests, and a puppet client

Tasks: [ROADMAP.md](../ROADMAP.md) Epic T (complete), **T4** (hermetic on-device
e2e tests under `fx test`, no host) and **T5** (a test puppet client;
[ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) **B34**). Builds on T0-T3
([t0_t1_scripted_input.md](t0_t1_scripted_input.md),
[t2_t3_waits_and_scenarios.md](t2_t3_waits_and_scenarios.md)). Written
2026-10-23.

## 0. Facts that shaped it

1. **The spike passed first time: the WM owns the scene inside the
   platform's test UI stack with no WM change.** The open question was
   whether `camellia_wm` could be the scene owner inside a RealmBuilder
   realm. It can, through one bridge (fact 2). Three spike cases ran in
   parallel realms on FEMU and passed: the WM presents, an injected key is
   handled, injected relative motion lands exactly where homing predicts.
2. **The bridge is one call.** In a session the WM presents its root view
   with `fuchsia.session.scene.Manager.PresentRootView(token)`. The test UI
   stack (`//src/ui/testing/test_ui_stack`) does not expose
   `scene.Manager`, but it does expose `fuchsia.element.GraphicalPresenter`,
   whose implementation (`scene_provider.cc`, `PresentView`) calls
   `PresentRootView` with the token it is handed. So a local component
   serves `scene.Manager` to the WM and forwards to `PresentView`. It must
   pass **no** `ViewController`: `scene_provider` treats that channel closing
   as a dismissal, which it does not support (`FX_LOGS(FATAL)`).
3. **The realm provides everything else the WM uses.** Flatland, the
   composition allocator, `FocusChainListenerRegistry`, `input3.Keyboard` and
   `pointerinjector.Registry` all come from the stack, which is G4's and the
   interposer's whole dependency list. Settings and fonts are `optional`
   uses, so an absent provider means the compiled-in defaults and the packaged
   Roboto floor -- a known, fixed desktop, which is what a test wants.
   `fuchsia.element.Manager` is connected only when the launcher launches, so
   it need not be routed.
4. **The input path is the product's.** `fuchsia.ui.test.input.Registry` in
   the stack is the same `input-helper` T0 put on FEMU, feeding the same
   input pipeline, so a case drives exactly what `wm-ctl input` drives, and
   T1's canonical buttons and homing rules hold unchanged.
5. **Subpackages make it hermetic.** The WM, the icons and the UI stack are
   subpackages of the test package, so a test resolves the builds it was
   packaged with, never whatever the device has in base.
6. **The virtual keyboard can hold a key.** B25 (held keys across a focus
   change) could not be reproduced on FEMU by hand because FEMU's host
   keyboard reports every key as a press/release pair around the event it
   belongs to. The test's keyboard is ours (T1 fact 1): a report that keeps
   `LeftShift` in the pressed set holds it for as long as the case wants.

## 1. Goals and non-goals

**Goals**
- **T5:** `camellia_test_puppet`, a libcosmic app built only for tests, that
  records what it received in its own Inspect tree.
- **T4:** `camellia_e2e_tests`, one realm per case, in `fx test
  //src/camellia`, no session running, under two minutes. First cases: a key
  reaches only the focused app; click-to-raise; a hotkey is swallowed and not
  forwarded; a held modifier follows focus to the next window (B25).

**Non-goals (this batch)**
- **The popup-press case** (E5 §3) and B34's **commands** (open a second
  window, open a popup, request a state, set a title). They need the puppet
  to take orders, which is a FIDL server on the iced side of the executor
  boundary (G6's `run_on_worker`). Recorded as **T5a**; the realm, the shim
  and the reporting do not change for it.
- Pixels. Goldens stay in B8/T3; a hermetic realm renders to a fake display
  and is not the place to judge them.

## 2. T5: the puppet

`camellia_test_puppet/` -- an ordinary libcosmic application on
`winit_fuchsia_runtime`, with no widgets that capture input, so every event
reaches its `update`. It listens to **all** events
(`event::listen_with`, ignoring capture status, so window events arrive too)
and records them under `root/puppet`:

| Property | Type | Meaning |
|---|---|---|
| `keys_pressed_total`, `keys_released_total` | uint | iced `KeyPressed` / `KeyReleased` |
| `text` | string | concatenated `text` of key presses (last 256 bytes) |
| `key_log` | string | the last 64 key events, `+name` / `-name`, space separated |
| `modifiers` | string | held modifiers from `ModifiersChanged`: `shift,ctrl,alt,logo` subset |
| `focused` | uint | 0/1, from `window::Event::Focused`/`Unfocused` |
| `focus_changes_total` | uint | |
| `pointer_x`, `pointer_y` | int | last `CursorMoved`, logical, window-local |
| `presses_total`, `releases_total` | uint | mouse button events |
| `scale` | double | from `window::Event::Rescaled` (and the opening scale) |
| `width`, `height` | uint | from `Resized` |

**Why Inspect, not the platform's `*InputListener` protocols** (which B34
named): (1) they carry neither focus nor window state, which half the cases
are about; (2) `KeyboardInputListener.ReportTextInput` has no component
identity, so two puppets reporting to one listener are indistinguishable,
while Inspect is per component by construction; (3) calling them from iced
needs a FIDL bridge per event, while Inspect is a write into a VMO from any
thread; (4) the test already waits on the WM's Inspect (T2), so both sides
of every assertion are read the same way. The runtime already publishes the
component inspector (`winit_fuchsia_runtime::bootstrap`), so the puppet adds
a node to it and nothing else.

`key_log` names a key by its iced `Key`: a character as itself, a named key
by its `Named` variant (`ArrowUp`, `Shift`). It exists for **absence**
assertions ("the puppet never saw `+ArrowUp`"), which counters cannot make.

## 3. T4: the realm and the cases

```text
test component (camellia_e2e_tests)
  realm_builder:<n>/
    ui      test-ui-stack (Scenic on a fake display, scene_manager,
            input pipeline, input-helper)
    wm      camellia_wm (subpackage)
    icons   camellia_icons (subpackage; the WM uses its directory)
    scene   local: scene.Manager -> GraphicalPresenter.PresentView
    a, b    camellia_test_puppet (subpackage), as a case needs
```

Two-window cases first snap `b` to the right half (`Mod+Right`): A2's
cascade puts the second window 30 px from the first, which leaves no body
in the first to click (section 7.2). The realm's WM runs on the shipped
defaults plus B8's deltas (scale 1.0, motion off, no shell surfaces), served
by a local `camellia.settings.Config` built with the provider's own
`store.rs` merge.

A case presents a puppet the way `element_manager` does: connect to the
puppet's exposed `ViewProvider`, `CreateView2` with a fresh token pair, and
`PresentView` on the **WM's** `GraphicalPresenter` with the viewport token
and an `element_manager/url` annotation (the WM derives the window's app id
from it). Windows are told apart by order: a case presents `a`, waits for
one window in `windows/by_id`, then presents `b`, whose id is larger.

Waits are T2's, in-process: poll the WM's or a puppet's Inspect tree through
the test's `ArchiveAccessor` until a predicate holds, 30 s timeout, failing
with the last tree seen. The 50 ms between polls paces the reader; it is not
a wait for the condition.

| Case | Drives | Asserts |
|---|---|---|
| `a_key_reaches_only_the_focused_app` | two puppets, `b` focused (last presented); type `x` | `b.text == "x"`, `a.keys_pressed_total == 0` |
| `click_raises_and_focuses` | two overlapping puppets; click the part of `a` not under `b` | WM: `a` focused; `a.presses_total == 1`, `b.presses_total == 0` |
| `a_hotkey_is_not_forwarded` | one puppet; `Mod+Up` (LeftAlt held, Up pressed) | WM: window `maximized`; puppet `key_log` has no `+ArrowUp` |
| `a_held_shift_follows_focus` (B25) | two puppets; hold `LeftShift` in `a`; click `b`; press `a` | `b.text == "A"`; `a.modifiers == ""` (section 7.2) |

The spike's three cases stay as the realm's smoke tests.

## 4. Performance

Test-only code: the puppet ships only under `//src/camellia:tests`, and the
WM is unchanged.

## 5. Security

No capability, protocol or product routing change. The puppet and the test
exist only in the test package; the realm is torn down after each case.

## 6. Tests

The cases above are the tests. Each realm is independent, so the cases run
in parallel under the Rust test runner.

## 7. Results

FEMU, 2026-10-23.

### 7.1 Runs

- `camellia_e2e_tests`: the 7 cases (3 smoke + 4 T4) **pass 10/10**
  (`fx test camellia_e2e_tests --count 10`); one run takes **~12 s** on
  FEMU including realm start-up, since each case's realm runs in parallel
  (acceptance: under two minutes).
- `fx test //src/camellia`: **25/25** packages (24 before, plus this one).
- No WM change was needed. The puppet and the test are test-only.

### 7.2 Findings

1. **iced never sees a key released by a focus change.** B25's client half
   releases held keys on focus loss as winit **synthetic** `KeyboardInput`
   events (winit's own convention), and iced's winit conversion drops every
   synthetic key event (`forks/libcosmic/iced/winit/src/conversion.rs:340`,
   as upstream on every platform). What an iced app does see is the
   `ModifiersChanged` the runtime sends with it, which is how iced widgets
   read modifiers anyway, so B25 holds for modifiers. A held **non-modifier**
   key (an arrow held in a game) is never released to an iced app; that is
   upstream iced behaviour, recorded rather than changed. The first version
   of the case asserted a `-Shift` key release and failed for this reason.
   It now asserts the modifiers. B25 itself is now **verified end to end**
   (it had only unit tests, because FEMU's host keyboard cannot hold a key):
   `b` typed `A` with the Shift held in `a`, so the WM's lazy `CANCEL`/`SYNC`
   reached both clients.
2. **Cascade overlap.** A2 places the second window 30 px down-right of the
   first, which leaves no click target in the first window's body clear of
   the second window's ring and resize band. Cases separate them with
   `Mod+Right` rather than with test-side geometry.
3. **`fx test --no-build` runs the last published package**, not the last
   built one: `fx build <test>` does not publish (CLAUDE.md's
   `//build/images/updates` trap, in the test path). Run `fx test` without
   `--no-build` after a change.
4. **`fuchsia-component-test` here takes proxy types**:
   `connect_to_protocol::<FooProxy>()`, not `<FooMarker>`.

### 7.3 Not done (T5a)

The puppet takes no commands yet (B34's "open a second window, open a popup,
request a state, set a title"), so the popup-press case (E5 §3) is not
written. It needs a FIDL server on the puppet's iced side of the executor
boundary (G6's `run_on_worker`); the realm, the shim and the reporting stay
as they are.
