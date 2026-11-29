# A11 — IME / text_manager interposer spike

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic A remainder, **A11**. Timeboxed
**spike** (~2 days): the deliverable is a written verdict, not production code.
Gates cosmic-edit work in [LIBCOSMIC_APPS_PLAN.md](../LIBCOSMIC_APPS_PLAN.md).

## 1. Goals & Non-Goals

**Goals**

- Answer, with on-FEMU evidence, the SHELL_ARCHITECTURE.md §3d known unknown:
  **does text entry work correctly under the WM's input3 interposer +
  unconditional focus-recapture**, where child views never hold real Scenic
  focus?
- Specifically resolve, per §4's experiment matrix: plain typing, IME-mediated
  input, and `ViewRefFocused`-dependent behavior (cursor blink, focus
  styling), each under `camellia_session` vs. the stock workbench session.
- Produce the go/no-go + mitigation design that cosmic-edit work builds on.

**Non-Goals**

- No IME/virtual-keyboard *implementation* (explicit project non-goal,
  SHELL_ARCHITECTURE.md §8). No CJK composition UI. No production fixes —
  mitigations are designed here, scheduled separately.

## 2. Architecture & Topology (what is being probed — verified facts)

The platform text stack and where Camellia interposes:

```
             stock platform                     under camellia_session
┌─────────────────────────────────┐   ┌─────────────────────────────────────┐
│ text_manager (//src/ui/bin/text)│   │ text_manager (unchanged, platform)  │
│  implements:                    │   │        ▲ real Keyboard              │
│  - fuchsia.ui.input3.Keyboard   │   │        │ (WM is the only client)    │
│  - fuchsia.ui.input.ImeService  │   │ ┌──────┴───────────────────────┐    │
│  notifies the FOCUSED leaf view │   │ │ camellia_wm — interposer     │    │
└───────────────┬─────────────────┘   │ │ re-exposes input3.Keyboard;  │    │
                │ OnKeyEvent          │ │ holds Scenic focus ALWAYS    │    │
                ▼                     │ │ (unconditional recapture);   │    │
        app KeyboardListener          │ │ forwards non-hotkey keys to  │    │
        (registered with the real     │ │ the focused tile's listener  │    │
         service, view_ref-gated)     │ │ via on_key_event (verified   │    │
                                      │ │ keyboard.rs ~250-280)        │    │
                                      │ └──────┬───────────────────────┘    │
                                      │        ▼ on_key_event               │
                                      │  app listener (registered with the  │
                                      │  WM's re-export, session/meta/      │
                                      │  camellia_session.cml:87 routes the │
                                      │  WM's Keyboard to #elements)        │
                                      └─────────────────────────────────────┘
```

Verified routing facts (2026-07-25): `camellia_session.cml` offers the **WM's**
`fuchsia.ui.input3.Keyboard` to `#elements` (line ~87), but offers the
**platform's** `fuchsia.ui.input.ImeService` to `#elements` directly (line
~108) — so key events and IME transactions take **different paths**: keys go
through the WM, IME goes straight to `text_manager`. That split is the crux of
the risk: `text_manager`'s IME/keyboard state is keyed to the view it believes
is focused, and under the interposer the *WM root* holds Scenic focus, not the
app view. Additionally, our runtime populates `text_with_all_modifiers` itself
(LIBCOSMIC_FUCHSIA_PLAN.md §5), which is why plain typing worked in `cosmic_gallery_app` — but
that was verified **standalone in the workbench session**, not under
`camellia_session`.

## 3. Spike design

Probe app: `cosmic_gallery_app` (already has `text_input`; typing +
double-click selection verified standalone). Instrumentation: `ffx log`
filters on `text_manager`, `camellia_wm`, and the app; `ffx inspect` on
text_manager if it publishes state; temporary `eprintln!` in
`winit_fuchsia_runtime/src/input.rs` key/focus pumps if needed (removed after
the spike — no permanent debug code, per the A10/B10 precedent).

## 4. Experiment matrix

| # | Experiment | Environment | Question answered |
|---|---|---|---|
| E1 | Type ASCII + shift/symbols into `text_input` | workbench (control) | baseline: the runtime's key path is healthy |
| E2 | Same as E1 | `camellia_session` | does WM-forwarded typing insert correctly (order, repeats, modifiers)? |
| E3 | Cursor-blink + focus styling of `text_input`; alt-tab between two tiles | `camellia_session` | does the widget's focus state track WM tile focus when the view never gets Scenic focus (`ViewRefFocused` never fires for it)? |
| E4 | Watch `text_manager` logs while E2 runs; check whether the app's listener registration reached the real service or only the WM | `camellia_session` | who does text_manager think is focused? does anything error/stall? |
| E5 | Exercise an `ImeService`-dependent path if reachable from the toolkit (cosmic/iced IME hooks); otherwise document that the toolkit never opens an IME transaction on Fuchsia today | `camellia_session` | is the split routing (§2) actually exercised, or dormant? |
| E6 | Dead-key / AltGr characters (the FEMU RightAlt caveat noted) | both | do composed characters survive the forwarding hop (`text_with_all_modifiers` fidelity)? |
| E7 | Inject/observe a key event whose `key_meaning` differs from the US_QWERTY meaning; confirm the app-side conversion consumes it | `camellia_session` | does `key_meaning` pass through the interposer→runtime path intact (and do `text`/`text_with_all_modifiers` derive from it, not from the runtime's US_QWERTY fallback)? **Feeds A12** ([a12_keyboard_layouts.md](a12_keyboard_layouts.md)) — its keymap-rewrite design assumes a yes; a no means fixing the runtime derivation first (small, in-repo). |

## 5. Verdict template & candidate mitigations (pre-designed)

The spike ends by filling in, per experiment, PASS / FAIL / NOT-EXERCISED plus
logs, and selecting from these pre-analyzed mitigations (design-only here):

- **M1 — Focus-delegation window (likely, if E3/E4 fail):** the WM stops
  recapturing focus while a text-editing tile is active, granting the child
  real Scenic focus, and re-interposes global hotkeys via a small always-match
  subset it forwards from… *not available* (`shortcut2` does not exist) — so
  M1 instead means: grant child focus, accept that hotkeys are lost while a
  text field is focused, and restore focus on a dedicated escape chord. Cost:
  UX compromise; benefit: platform-correct text path.
- **M2 — Interposer-aware IME bridging (if E5 shows live IME traffic):** route
  `ImeService` through the WM like `Keyboard`, so the WM can bind the IME
  transaction to the *logical* focused tile. Cost: new interposer surface;
  keeps the protocol budget (re-export, not a new FIDL).
- **M3 — Status quo (if E2/E3 pass and E5 is dormant):** document that the
  runtime-populated `text_with_all_modifiers` path is sufficient for
  cosmic-edit's needs; revisit only when IME/virtual-keyboard becomes a goal.

## 6. API / Protocol, Performance, Security

- **No FIDL changes in the spike.** M2, if chosen, re-exposes an existing
  platform protocol through the WM — same pattern as the Keyboard interposer;
  the four-shell-protocol budget is untouched.
- **Performance:** none (observation only; temporary logging removed).
- **Security:** the spike changes no routing. Note for the verdict: M2 would
  put IME transactions (i.e. *typed text*) through the WM — that is already
  true of raw keys today (the WM is the input authority, DEVELOPMENT_RECIPE
  security standard), so no new trust boundary is crossed; M1 would *narrow*
  the WM's key visibility while a text field is focused.

## 7. Automated testing instructions

A spike produces no product code, but it must leave a tripwire so the verdict
cannot silently rot:

1. **Runtime unit tests — landed.** The conversion was extracted out of the
   async listener closure into a pure `to_winit_key_event()`
   (`winit_fuchsia_runtime/src/input.rs`) so it is testable off-device, with
   five cases in `input::tests` (all passing via
   `fx test winit_fuchsia_runtime_tests`):
   `printable_key_populates_text_and_text_with_all_modifiers` (the
   LIBCOSMIC_FUCHSIA_PLAN.md §5 pitfall this whole path depends on),
   `shifted_key_inserts_uppercase_but_keeps_unmodified_key`,
   `key_meaning_wins_over_us_qwerty_fallback` (the E7 property A12 relies on),
   `absent_key_meaning_falls_back_to_us_qwerty`, and
   `named_keys_map_to_named_logical_keys`.
2. **Manual matrix is the spike's test plan** (§4) — each row's procedure and
   result recorded in this file's §8 (Results) with `ffx log` excerpts.
3. **Follow-on (done):** the selected mitigation **M4** (§8.7) rides E0's
   `WindowSelf` and is specified there rather than in a doc of its own — it is
   one FIDL method plus a client-side swap. The E2 typing procedure is now in
   the camellia_wm/README.md FEMU checklist so text entry is re-verified each
   release pass.

## 8. Results (2026-07-26, FEMU `workbench_eng.x64`)

### 8.0 Method notes (what was actually available)

Keys were **injected** for the recorded runs, so every result is reproducible;
E2 and E3 were then **re-run by hand at the emulator** with a real mouse and
keyboard and matched (§8.2). Injection detail: the
in-tree `input` tool (`//src/ui/tools/input`) drives
`fuchsia.input.injection.InputDeviceRegistry`, which enters at the
*input-pipeline* level — the same path a physical FEMU keystroke takes
(scene_manager → input pipeline → `text_manager` → focused view = the WM →
interposer → app). Two tooling facts worth recording:

- `fx shell input …` **fails** (`InputDeviceRegistry not available` — the
  shell's namespace has no route). It must be run inside a component that
  does have the route:
  `ffx component explore core/ui/input-helper -l namespace --tools
  fuchsia-pkg://fuchsia.com/input -c 'input text "…"'`.
  The `-l namespace` is required; the default `nested` layout puts the
  protocol at `/ns/svc` where the tool cannot reach it.
- **`input tap` / `input swipe` are unusable in this build**: both panic in
  clap argument validation before doing anything (`Short option names must be
  unique … '-h' is in use by both 'height' and 'help'`,
  `//src/ui/tools/input/src/main.rs:84`). This is a pre-existing upstream
  tool bug, unrelated to Camellia, but it means **pointer input cannot be
  injected** — every pointer-dependent step below had to be done by hand or
  worked around.

To drive WM actions without a modifier (AEMU eats host `Alt+…` unless
reconfigured), `/data/camellia.toml` was temporarily given modifier-free
bindings (`"Grave" = "resize_mode"`, etc.), exercised via `input keyevent 53`,
and **restored from a backup afterwards**. Client-side visibility came from
two temporary `log::info!("A11SPIKE …")` lines in
`winit_fuchsia_runtime/src/input.rs` (focus pump + key conversion), **since
removed** — their content is quoted below.

### 8.1 Per-experiment outcomes

| # | Verdict | Evidence |
|---|---|---|
| E1 | **NOT RUN** | Control run in the stock workbench session was skipped: it requires tearing down the live `camellia_session`, and E2/E7 passed outright, so the control had no diagnostic value left to add. The baseline it would have established (the runtime's key path is healthy) is instead covered permanently by the §7.1 unit tests. |
| E2 | **PASS** (injected **and** hand-typed) | `input text "Hello A11"` under `camellia_session` inserted `Hello A11` into `cosmic_gallery_app`'s `text_input` verbatim — correct order, correct shift/case (`H`, `A`), space, and digits (`11`). No dropped, doubled, or reordered characters. **Confirmed by hand at the emulator** (2026-07-26): clicking the field and typing on a real keyboard behaves identically, so the result is not an artifact of pipeline-level injection. |
| E3 | **FAIL (specific, and it is the spike's finding)** | Split result — see §8.2. Key *routing* is correct; window *focus* never reaches the app. **Both halves confirmed by hand** (2026-07-26). |
| E4 | **PASS (no breakage; `text_manager` is a non-participant)** | See §8.3. |
| E5 | **NOT-EXERCISED (dormant)** | See §8.4. |
| E6 | **NOT-EXERCISED** | `input text` only maps printable ASCII through a QWERTY keymap and cannot emit AltGr/dead-key sequences; `input tap` is broken (§8.0). Deferred to A12, which owns dead-key compose as a *feature* rather than a pass-through check — see §8.6. |
| E7 | **PASS** | See §8.5. This is the result A12 was waiting on. |

### 8.2 E3 — key routing follows WM focus; window focus never reaches the app

Two separable questions hid inside E3, and they answer differently.

**Routing: correct, no leakage.** With gallery #1 (its `text_input` widget
focused by an earlier real mouse click) and gallery #2 (freshly launched, WM
focus and stacking on top), `input text "BBB"` landed in **neither**. Gallery
#1 still read exactly `hiHello A11` — the WM did *not* keep feeding keys to a
window that had lost logical focus. Gallery #2 received the events (proven by
the client-side spike log) but did not insert them, because nothing inside it
had widget focus. Keys follow the WM's logical focus, and only that window.

**Confirmed by hand at the emulator (2026-07-26), independently of the
injection path.** Operator procedure and result, verbatim: click gallery #1's
`text_input` and type — *"first test box I was able to type ok"*; then click
gallery #2's **title bar** (a WM-owned chrome click, so the WM's logical focus
moves) and type again — *"nothing typed into first text box"*. This is the
whole of E3 in one gesture: the WM correctly stopped feeding the window that
lost focus, and the window that gained it stayed untypeable because nothing in
it had widget focus and it was never told it was active. A real mouse and a
real keyboard reproduce exactly what the injected runs measured.

**The resulting screen state is the symptom users will report.** After that
manual run, the two galleries disagreed about who was focused: the
WM-focused window drew the bright (opaque) title bar, while the *other*
window still drew the teal `text_input` focus ring and caret. Two windows
visibly claiming focus, keys going to the one that looks inactive and being
dropped there. Nothing is wrong with either indicator in isolation — the WM
renders chrome from its own focus model, and iced renders the ring from
widget state it has no reason to drop — but with no focus signal linking
them, they simply drift apart. M4 fixes the indicator divergence and the
dropped keys with the same signal.

**Focus: never delivered.** The decisive measurement — over the whole session,
across three `cosmic_gallery_app` launches, WM focus changes, and window
close/raise, the client-side focus pump logged **zero** events:

```
$ grep -c "A11SPIKE focus" <session log>
0
```

`winit_fuchsia_runtime`'s `spawn_focus_pump` (`src/input.rs:431`) awaits
`ViewRefFocused.watch()` and injects `winit` `Focused(true/false)`. It never
fired once — not even the initial state. Scenic's own log says why:

```
[core/ui/scenic] INFO: [view_ref_focused_registry.cc(56)]
    Client gained focus, but cannot be notified. View ref koid:56050
[core/ui/scenic] INFO: [view_ref_focused_registry.cc(50)]
    Client lost focus, but cannot be notified. View ref koid: 56050
```

Focus oscillates only between the WM root and (briefly) whichever view
`focus_tile_by_id` → `request_scenic_focus` hands it to, before
`MessageInternal::FocusChanged` (`camellia_wm/src/wm.rs:1343-1362`) yanks it
straight back **unconditionally**. The app's view is never the resting leaf,
so `ViewRefFocused` never resolves for it.

**Consequence.** A libcosmic app under Camellia has no way to learn it is the
active window. Concretely:

- A newly launched or newly focused window is **not typeable** until the user
  physically clicks a widget inside it. (Scenic routes pointer events straight
  to the child view, past the WM — which is why gallery #1 was typeable at
  all, and why the WM cannot substitute a click of its own.)
- Focus-on-activate, focus rings, cursor blink gating, and "stop blinking when
  the window is inactive" are all inert: iced sees the window as permanently
  neither-focused-nor-unfocused.
- A11's original phrasing ("does the widget's focus state track WM tile
  focus?") gets a flat **no** — but not for the reason §2 predicted. Nothing
  is *broken* by `text_manager`; the signal simply does not exist.

This is a real blocker for cosmic-edit, whose editor pane expects focus on
activation, and it is not fixed by anything already on the roadmap.

### 8.3 E4 — who does `text_manager` think is focused?

Routing verified **live on the device**, not just from the `.cml`:

```
$ ffx component capability fuchsia.ui.input3.Keyboard
  `…/camellia_wm` declared capability `fuchsia.ui.input3.Keyboard`
  `core/ui/text_manager` declared capability `fuchsia.ui.input3.Keyboard`
  `…session:session` offered … from child `#camellia_wm` to collection `#elements`
  `…session:session` offered … from parent to child `#camellia_wm`
  `…/elements:i4kyiqg8p1izs34q` used `fuchsia.ui.input3.Keyboard` from parent
```

The gallery's `use` resolves to the **WM's** re-export — the only offer
reaching `#elements` — confirming §2's claim empirically. `text_manager` has
exactly one client, the WM, and correctly believes the WM's root view is
focused, because it is. `text_manager` logged **nothing at all** during the
runs (no errors, no stalls, no warnings), and its `Keyboard` service behaved
normally throughout. There is no confusion to resolve: from `text_manager`'s
point of view Camellia is a single well-behaved focused client.

### 8.4 E5 — is the split `ImeService` routing exercised?

**No — it is dormant.** On the live device, with three libcosmic apps running:

```
$ ffx component capability fuchsia.ui.input.ImeService
Offers:
  `…session:session` offered … from parent to collection `#elements`
Uses:
  `core/ui/scene_manager` used … from parent
  `core` used … from child `#ui`
```

**No element uses it.** The libcosmic/winit stack never opens an IME
transaction on Fuchsia; `winit_fuchsia_runtime` and `iced_fuchsia` contain no
`ImeService` reference at all. The split routing flagged in §2 as "the crux of
the risk" is therefore an unexercised code path, not a live hazard. It stays
harmless for exactly as long as IME remains a project non-goal
(SHELL_ARCHITECTURE.md §8).

### 8.5 E7 — `key_meaning` fidelity through the interposer

**Structurally**, `camellia_wm/src/keyboard.rs:262-275` forwards the
**unmodified** `input3::KeyEvent` to the focused tile's listener
(`listener.on_key_event(&event)`) — `key`, `key_meaning`, `modifiers` and
`type_` all pass through byte-for-byte. **Empirically**, injecting `Az9`
produced, in the client:

```
A11SPIKE key key=Some(LeftShift) type=Some(Pressed)  meaning=Some(NonPrintableKey(Shift))
              mods=Some(Modifiers(LEFT_SHIFT | SHIFT)) hid=225 cp=None    text=None
A11SPIKE key key=Some(A)         type=Some(Pressed)  meaning=Some(Codepoint(65))
              mods=Some(Modifiers(LEFT_SHIFT | SHIFT)) hid=4   cp=Some(65) text=Some("A")
A11SPIKE key key=Some(Z)         type=Some(Pressed)  meaning=Some(Codepoint(122))
              mods=Some(Modifiers(0x0))                hid=29  cp=Some(122) text=Some("z")
A11SPIKE key key=Some(Key9)      type=Some(Pressed)  meaning=Some(Codepoint(57))
              mods=Some(Modifiers(0x0))                hid=38  cp=Some(57)  text=Some("9")
```

`key_meaning` arrives intact, and the client's codepoint **equals the
meaning's** codepoint — i.e. `text` / `text_with_all_modifiers` are derived
from `key_meaning`, with US_QWERTY only as the fallback branch
(`input.rs`, `to_winit_key_event`). Modifier flags survive the hop too.

**A12 is unblocked**: its keymap-rewrite design assumes the WM can rewrite
`key_meaning` and have clients honor it, and both halves of that assumption
now have on-device evidence. The §7.1 tests pin it (`key_meaning_wins_over_us_qwerty_fallback`).

### 8.6 E6 — dead keys / AltGr

Not exercisable with the available tooling (§8.0), and **deliberately not
escalated**: dead-key composition is A12's job, not a pass-through property
this spike can usefully certify. E7 already proves the only mechanism a
composed character would travel by — `key_meaning` as a `Codepoint` — is
lossless through the interposer. A12's acceptance criteria ("Greek + one other
layout … incl. dead-key accents") is the right place to verify composition
end-to-end, and it now inherits that as a first-class test rather than a
leftover checkbox here.

### 8.7 Verdict and selected mitigation

**Go — with one gating fix.** Text entry under the interposer is *correct*:
characters, modifiers, layout meaning, and routing all survive
(E2/E4/E5/E7 pass). The interposer does **not** corrupt or intercept text, and
`text_manager` is not confused by it. The single defect is that the WM never
tells an app it is focused (E3). Both the working half and the defect were
**reproduced by hand at the emulator**, not only through injected input
(§8.2), so the verdict does not rest on the injection harness.

Against the §5 menu:

- **M1 (focus-delegation window) — rejected.** It trades away global hotkeys
  whenever a text field is focused, which for an editor means "always". It
  also reintroduces exactly the failure the unconditional-recapture comment in
  `wm.rs:1334-1342` documents (child holds focus → WM *and* child go
  keyboard-dead). Paying that to obtain a boolean is the wrong trade.
- **M2 (IME bridging) — rejected as premature.** E5 shows zero IME traffic; it
  would be new interposer surface for a dormant path. Revisit only if IME
  stops being a non-goal.
- **M3 (status quo) — necessary but not sufficient.** Correct that the
  runtime-populated `text_with_all_modifiers` path works (now permanently
  pinned by tests, §7.1), but it leaves E3 unaddressed.
- **M4 (new) — WM-synthesized focus, selected.** The WM already knows exactly
  which tile is logically focused; the missing piece is only that it never
  says so. Add a hanging-get to the **existing** `camellia.window`
  `WindowSelf` protocol (E0) —

  ```fidl
  // WindowSelf, alongside ActivateSelf/RequestState:
  strict WatchFocused(struct { view_ref_koid uint64; })
      -> (struct { focused bool; });
  ```

  — and have `winit_fuchsia_runtime` feed it into the same
  `winit_fuchsia::inject_focus(koid, focused)` call `spawn_focus_pump`
  already makes, in place of (or ahead of) `ViewRefFocused`, which is proven
  dead under Camellia. Cost: one method on a protocol already being designed;
  **the four-shell-protocol budget is untouched**. Benefit: focus-follows-
  window for every Camellia-runtime app, and the WM stays the sole input
  authority (no narrowing of its key visibility, unlike M1).

**Scheduling.** M4 is an **E0 deliverable**, not a separate epic: it is one
method plus a client-side swap, and it should land with E0's `WindowSelf`
rather than ahead of it. It is a **hard gate on cosmic-edit** (see
LIBCOSMIC_APPS_PLAN.md step 5) and a soft gate on any app expecting
focus-on-activate. Until it lands, libcosmic apps under Camellia are usable
but require a click into a widget before typing — acceptable for
`cosmic_gallery_app`, not for an editor.

**Not blocked by M4:** A12 (E7 passed), clipboard work, and everything on the
WM chrome/motion tracks.

### 8.8 Incidental findings (not part of the matrix)

*All three are now tracked somewhere that drives work — a finding recorded only
in a completed spike's appendix is a finding nobody will action.*

1. **`input tap` / `input swipe` are broken tree-wide** (§8.0) — worth an
   upstream fix; it currently makes pointer behavior untestable without a
   human at the emulator, which will bite G4/C7 QA.
2. **A focused `text_input` prevents present-idle.** With one gallery's text
   field focused, `ffx inspect` showed `presents_total = 7871` and climbing
   (`redraws_injected_total = 7922`) on an otherwise idle window — the cursor
   blink defeats the B10.x "idle settles to 0 presents/s" property. Not a
   regression of B10.x (the blink is a genuine animation), but the idle-power
   claim needs the qualifier **"with no focused text field"**.
   **Tracked:** the qualifier is now recorded in ROADMAP.md's A10/B10 entries
   and CLAUDE.md; **B12b** (client parking) now names a blinking focused field
   as its acceptance case for the *parked* window, and **B17** (damage
   plumbing) now names it as its clearest win for the *visible* one — with
   damage plumbed, a blink costs a caret-sized rect instead of a full-surface
   copy, which matters at the 4K target.
3. **Directional focus is a no-op when every window is floating** — i.e. in
   Camellia's *default* mode, while `Mod+H/J/K/L` is documented with no
   caveat. Root-caused after the spike: `Workspace::move_focus`
   (`layout/workspace.rs:281`) delegates straight to
   `self.tiling.move_focus(dir)`, so with an empty tiling tree
   `tiling.focused()` is `None` and `self.focused` never changes. The
   restriction is deliberate and commented, and a7's design doc flags it as a
   known gap — but nothing scheduled a fix, so the shipped keybinding silently
   lies in the mode users are actually in.
   **Tracked:** ROADMAP_WM.md **A13** (geometric directional focus over the
   floating layer; pure layout logic, unit-testable off-device).
