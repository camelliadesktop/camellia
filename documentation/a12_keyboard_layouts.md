# A12 -- Keyboard layouts: WM-side translation + compose

**Status:** DONE -- built, unit-tested and QA'd on FEMU 2026-09-13 (§10;
the typing pass is the operator's). Design revised 2026-09-13 (supersedes the
2026-07-26 draft, whose target-state decision record is kept as §2). Depends on A11 (done:
`key_meaning` survives the interposer hop and clients derive text from it),
E0 (`WindowManager`), G3/G6 (settings provider and application), E2 (the
panel). All done.

## 0. Facts (verified in source, 2026-09-13)

1. **The seam exists and has what it needs.** `keyboard.rs::process_key_event`
   matches WM chords on the *physical* `fuchsia.input.Key` + modifiers, then
   forwards the untouched `KeyEvent` to the focused window's `input3` listener
   (`keyboard.rs:386-410`). The event carries `modifiers` (`LEFT_SHIFT`,
   `RIGHT_SHIFT`, `LEFT_ALT`, `RIGHT_ALT`, `ALT_GRAPH`, `CTRL`, `META`, ...,
   `events.fidl:459-473`, `modifiers.fidl:20-60`) and `lock_state`
   (`CAPS_LOCK`, `events.fidl:495`). Everything a layout table is keyed on is
   already in the event.
2. **Clients honour `key_meaning`.** A11 proved it end to end and pinned it
   (`winit_fuchsia_runtime/src/input.rs`, `to_winit_key_event`): a
   `Codepoint` in `key_meaning` becomes winit's `logical_key` and `text`,
   and the US_QWERTY fallback is consulted only when the field is absent.
   The rewrite therefore changes one field and no client.
3. **The platform's own layout path is a dead end for this.** The input
   pipeline's `KeymapHandler` fills `key_meaning` from one of four keymaps
   (`fuchsia.input.KeymapId`: US_QWERTY, FR_AZERTY, US_DVORAK, US_COLEMAK --
   no Greek, `keymap.fidl:11-20`), globally. `AltGraph` is recognised there
   as a modifier (`modifier_handler.rs:200`), so the `ALT_GRAPH` bit arrives
   set when a keyboard reports it; `RIGHT_ALT` always arrives.
4. **The HID <-> `Key` mapping is in tree**: `keymaps::usages::
   input3_key_to_hid_usage` / `hid_usage_to_input3_key`
   (`src/lib/ui/keymaps/src/usages.rs:131-151`). A generated table can be
   keyed on the HID usage and converted at the seam, or emitted directly as
   `Key` values.
5. **CLDR is stale as a source.** The 2026-07 draft named "CLDR keyboard
   XML"; CLDR removed its per-platform keyboard files in v44 and the
   keyboard-3.0 set that replaced them ships a handful of sample layouts.
   The host has **libxkbcommon 1.13.2** and **xkeyboard-config**
   (`/usr/share/X11/xkb/symbols/{gr,de,fr,es,it,pt,nl,se,no,dk,fi,pl,cz,gb,
   us,ch,hu,ro,tr,...}` and the `Compose` file) -- the data every Linux
   desktop, cosmic-comp included, types with. MIT/X11 licensed.
6. **The panel already does the consumer half.** It watches E0's
   `WatchWorkspaces` through the E2a bridge (`camellia_panel/src/main.rs:354,
   380`) and renders a slot from it; `WindowManager` reaches `#shell` and
   nowhere else (`camellia_wm.cml`).
7. **Chords are physical.** `KeyCombo::matches` resolves on
   `fuchsia.input.Key`, and `Mod+Space` is the tiling toggle;
   `Mod+Shift+Space` is unbound.

## 1. Goals & Non-Goals

### Goals

- Type in **Greek and the common European layouts** in every Camellia
  application with **zero application changes**: the WM rewrites
  `KeyEvent.key_meaning` per the active layout before forwarding.
- **Dead keys** (French/Spanish/German accents, Greek tonos and dialytika)
  composed in the WM with libxkbcommon's own Compose data.
- **AltGr (level 3/4)** and **Caps Lock** behave as on Linux for each
  layout, because the tables are generated *by* libxkbcommon.
- **One active layout for the desktop** (operator decision: global, not
  per-window), switched with `Mod+Shift+Space` (editable), persisted across
  sessions, shown and switchable from the panel, configured in the Settings
  application.
- **WM chords are layout-independent** and so are application shortcuts:
  a `Ctrl`/`Meta`-held press is forwarded with its Latin meaning (§3.4).
- Twenty-five layouts shipped, generated on the host, checked in as static
  tables, each a few KB.

### Non-Goals

- No IME (CJK candidates, prediction, virtual keyboard): the deferred layer
  4 of §2. No `fuchsia.settings.Keyboard` integration (§2, rejected).
- No per-window layout memory (operator decision 2026-09-13; the state is
  one value and the protocol carries no window id, so adding it later is
  additive).
- No Compose-key sequences beyond dead keys (`Compose`+`o`+`c` -> `©` is a
  separate feature; the table format allows it, the generator does not emit
  it).
- No physical-key remapping (swap Caps/Ctrl and the like), no layout
  *variants* beyond xkeyboard-config's default for each (`gr` not
  `gr(polytonic)`), no keyboard-geometry awareness beyond the ISO extra key.
- No key repeat changes: the platform repeats the physical key; the WM
  translates each repeat like any press.

## 2. Target-state architecture (decision record, 2026-07-26; unchanged)

Four layers, owned as follows -- the Wayland-compositor model (sway /
Hyprland / cosmic-comp all put layout in the compositor), which Camellia's
interposer position makes natural:

| Layer | Owner | Status |
|---|---|---|
| 1. Physical key delivery (HID, repeat, default-US meaning) | platform input pipeline | unchanged, forever |
| 2. Layout translation (key -> character, per active layout) | **WM interposer** | **this task** |
| 3. Composition (dead keys) | **WM interposer** | **this task** |
| 4. Full IME (CJK candidates, prediction, virtual keyboard) | `text_manager`'s ImeService protocol interposed through the WM (A11-M2 shape; dormant today); candidate window and virtual keyboard as shell surfaces | deferred |

Rationale pinned so it is not relitigated: the platform path caps at four
keymaps (no Greek), is global-only *and* upstream of the WM, and couples
desktop UX to platform plumbing; the WM seam keeps `key_meaning` as the
single app-facing contract. Contributing keymaps upstream is optional good
citizenship, never on the critical path.

**What other desktops do, for the record.** Windows: per-window layout,
`Alt+Shift`/`Win+Space`, indicator in the tray. macOS: global input source,
`Ctrl+Space`, menu-bar flag, persisted. GNOME/KDE/COSMIC: global (KDE and
GNOME offer per-window as an option), `Super+Space`, panel indicator, xkb
data. Camellia takes the global model with a panel indicator and xkb data
-- the Linux desktop's shape, because the data and the users' expectations
come from there -- and keeps the switch on the `Mod` chord family the WM
already owns.

## 3. Architecture

```
HOST, OFFLINE (third_party_patches/gen_camellia_layouts.py)
  libxkbcommon (ctypes) + xkeyboard-config + Compose
    for each layout L in LAYOUTS:
      keymap = xkb_keymap_new_from_names(rules="evdev", layout=L)
      for each evdev keycode k with a HID usage:
        for each (shift, altgr, caps) in {0,1}^3:
          state <- mods; sym = xkb_state_key_get_one_sym(k)
          entry = Char(utf32) | Dead(sym) | None
    for each dead keysym D used by any layout, each base char B emitted by
    any layout:  compose(D, B) -> C            (xkb_compose_state)
  -> camellia_wm/src/layout_data/generated.rs   (checked in, reviewed,
     golden-tested; ~25 layouts x ~64 keys x 8 = a few KB each)

DEVICE, camellia_wm (keyboard.rs seam, after chord matching, before forward)
  KeyboardLayouts { active: LayoutId, order: Vec<LayoutId>, compose: Compose }
  translate(&event, active, &mut compose) -> Forward(event') | Consume
  cycle() / set(name)  <- Mod+Shift+Space, WindowManager.SetLayout,
                          Settings (input.layouts order)
  persisted: /data/keyboard_layout.ron   (the active name)
  published: WindowManager.WatchLayout   -> panel slot ("EL")
             Inspect root/input/layout
```

### 3.1 The generated tables (`camellia_wm/src/layout_data/`)

`generated.rs` (never edited by hand; header says so) plus `mod.rs` with
the types:

```rust
pub enum Output { None, Char(char), Dead(DeadKey) }
pub struct Layout { pub name: &'static str, pub label: &'static str,
                    pub keys: &'static [(u16 /* HID usage */, [Output; 8])] }
pub static LAYOUTS: &[Layout];
pub static COMPOSE: &[(DeadKey, char, char)];      // (dead, base, composed)
pub static DEAD_ALONE: &[(DeadKey, char)];         // dead then space/other
```

The eight slots are indexed by `shift | altgr << 1 | caps << 2`, which is
the effective modifier state as libxkbcommon resolved it -- so the key
*types* (why Caps uppercases `a` but not `1`, why Greek `Caps+Shift+s` is
what it is) are baked in, never re-derived on device. `DeadKey` is a small
enum over the dead keysyms the shipped set actually uses (acute, grave,
circumflex, diaeresis, tilde, caron, cedilla, ring, ogonek, Greek
tonos/dialytika/both, ...); the generator fails loudly on one it does not
know rather than emitting `None`.

Only keys with a printable or dead result are emitted; every other usage
(function keys, navigation, modifiers, keypad) is absent and forwards
untouched with the platform's meaning. The ISO extra key (HID 0x64, `<LSGT>`)
is included: that is `<`/`>` on a German or Nordic keyboard and it is the
one key that differs by geometry.

**Layouts shipped (25):** `us gb ie gr de at ch fr be es it pt nl se no dk
fi pl cz sk hu ro hr sl tr` -- each xkeyboard-config's default variant
(`ch` is Swiss German, `be` Belgian AZERTY). The generator takes the list
from one array; adding a layout is a re-run and a review of the golden diff.

**Overrides.** The generator applies a short list of deliberate divergences
from xkb after generation (`OVERRIDES` / `SYNTHETIC_DEAD`), each recorded
with its reason. The first: Greek `Shift+W` is the **dialytika-tonos** dead
key (`ΐ`, `ΰ`; standalone `΅`), the Windows Greek layout's convention --
xkb has a second capital sigma there and reaches `ΐ` only by dialytika
*then* tonos, a three-key sequence the one-slot composer does not do.
Operator request, 2026-09-13.

**Labels** are the layout's own name upper-cased (`GR`). They were a mix,
`EL` and `SL` beside 23 country codes, until A12b
([g8_n0_intl_design.md](g8_n0_intl_design.md) §26).

### 3.2 Translation at the seam

```rust
fn translate(ev: &KeyEvent, layout: &Layout, compose: &mut Compose) -> Step
enum Step { Forward(KeyEvent), Consume }
```

1. **Releases and repeats of consumed keys**: a `RELEASED` for a key whose
   press was consumed (a dead key) is consumed too, so the client never sees
   an orphan release. Any other `RELEASED` forwards untouched (its
   `key_meaning` is never read by a client for text).
2. **Modifier-held presses are not translated** (§3.4): if `CTRL` or `META`
   is in `modifiers`, or the press is part of a WM chord that fell through,
   forward untouched.
3. **Lookup** `(usage, slot)`; absent -> forward untouched.
   - `Char(c)`: if `compose` is `Pending(d)`: look up `(d, c)`; found ->
     rewrite `key_meaning = Codepoint(composed)`, forward, compose idle; not
     found -> the Linux behaviour: forward the dead key's standalone char
     (`DEAD_ALONE`) as one synthesised press-release pair and then `c` --
     two characters, nothing swallowed. If idle: rewrite `key_meaning =
     Codepoint(c)`, forward.
   - `Dead(d)`: `compose = Pending(d)`; **consume** (answer `Handled`,
     forward nothing). A second dead key: replace, and emit the first's
     standalone char first (xkb's behaviour for `´´` is `´`).
   - `None` (a key the layout defines as nothing at that level): forward
     untouched.
4. **Reset**: `Escape` while pending consumes and clears (no char);
   focus change, layout switch and a modifier-held press clear without
   emitting. A pending dead key never crosses a window.

Synthesising an extra press-release pair (3, the fallback) is the one place
the WM emits an event the platform did not send. It carries the same
`device_id`, a fresh timestamp, `key` = the dead key's physical key and
`key_meaning` = its standalone char; the client sees exactly what it would
on Linux. The A5/B23 machinery is untouched because it is one forward like
any other.

### 3.3 State, switching, persistence

`KeyboardLayouts` is WM state (`wm.rs`), owned like `mod_pressed`:

- `order`: the configured `input.layouts` (§4) filtered to names the
  binary knows, warning on each unknown; empty or absent -> `["us"]`.
- `active`: the persisted name if it is in `order`, else `order[0]`.
  Persisted to `/data/keyboard_layout.ron` on every change (the
  `window_states.json` pattern: WM-owned runtime state, not a setting --
  it is what the user last chose, not what they configured).
- `cycle()` steps `order`; `set(name)` selects; both publish (§3.5), clear
  `compose`, bump Inspect and log one line.
- A config change that drops the active layout from `order` moves to
  `order[0]`.

The switch chord is an ordinary keybinding action, `cycle_layout`, bound to
`Mod+Shift+Space` in `defaults.ron` and listed in the Settings Keyboard
catalogue (`keybindings.rs`'s `ActionSpec`), so it is editable like every
other and matched physically like every other.

### 3.4 Shortcuts stay Latin (decision)

xkb hands an application `Ctrl+ψ` for `Ctrl+C` in Greek, and GTK/Qt then
fall back to the Latin key for shortcut matching. Camellia's clients are
iced applications matching on winit's `logical_key`, which comes from
`key_meaning`, and there is no such fallback in them. Rather than teach two
runtimes a fallback, the WM does it at the seam: **a press with `CTRL` or
`META` held is forwarded with the platform's (Latin) meaning**. So
`Ctrl+C` copies in every layout, `Ctrl+A` selects all, and `Mod` chords are
unaffected because they never reach the client. AltGr and Shift are not in
that set -- they select levels. The cost is that a Greek `Ctrl+ψ` shortcut
cannot exist, which no application has.

### 3.5 Protocol: the panel's indicator

Two additive methods on E0's **privileged** `WindowManager` (shell only):

```fidl
type LayoutSnapshot = struct {
    generation uint64;
    /// The active layout's name (`"gr"`) and label (`"EL"`).
    active_name string:16;
    active_label string:8;
    /// The configured cycle order, names.
    order vector<string:16>:32;
};
/// Hanging get, `camellia.window`'s contract.
strict WatchLayout() -> (LayoutSnapshot);
strict SetLayout(struct { name string:16; }) -> () error SetLayoutError;
strict CycleLayout() -> ();
```

The panel gains a **layout slot** beside the clock (E2's fourth slot,
"Applets", keeps its place): a text button showing `active_label`, fed by
`WatchLayout` through the E2a bridge exactly as the workspace indicator is
fed by `WatchWorkspaces`; a click calls `CycleLayout`. It is a **panel slot,
not an applet** on purpose: `WindowManager` is offered to `#shell` only, and
a standalone applet would need the panel to offer that privilege onward into
`#applets` for a two-letter label. It becomes an applet the day an applet
needs its own popup (a layout *menu*), which is when the privilege question
is worth answering.

**Since A12b** a click opens the list of installed layouts in a popup of the
panel's own, so that question never arose, and `CycleLayout`, left with no
caller, is gone from the protocol: `Mod+Shift+Space` cycles inside the window
manager.

### 3.6 Settings

`camellia.settings.Config` gains, under `input`:

```ron
input: (
    ...
    // A12: the layouts to cycle through, first is the start-up default
    // until the user switches. Names from camellia_wm/src/layout_data.
    layouts: ["us", "gr"],
),
```

and `keybindings` gains `"Mod+Shift+Space": "cycle_layout"`. The Settings
application's Keyboard page gains a **Layouts** section in the shape of
every desktop's input-source list (operator decision 2026-09-13): the
**installed** layouts as an ordered list -- each row its label and name with
*move up* / *move down* / *remove* -- and an **Add layout** dropdown over the
shipped set not yet installed. The list *is* `input.layouts`, order and all:
the first is the start-up default until the user switches, and the cycle
walks it top to bottom. The last remaining layout cannot be removed. The
chord is the existing slot editor. `input.layouts` is a sequence, so it is a
`STRUCTURED` key with its own editor, like `background.wallpaper`.

## 4. Performance

Per press: one binary search over a ~64-entry static slice, one match, at
most one compose lookup -- no allocation, no I/O, no IPC beyond the forward
that already happens. The synthesised fallback pair (§3.2.3) is the only
extra forward and only on a mistyped dead key. Binary: ~25 x 64 x 8 x 4 B ~
50 KB of static data, plus the compose table (~1-2 K entries, ~12 KB).
Nothing runs when no key is pressed.

## 5. Security

No new capability, no routing change: the WM already receives and forwards
every key event. Translation is table lookup over checked-in static data;
no runtime parsing. The compose buffer is one pending dead key; no text is
buffered, so the keylogging surface is unchanged. `SetLayout`/`CycleLayout`
are on the privileged surface (`#shell` only); a client cannot change the
desktop's layout. `/data/keyboard_layout.ron` is one short string,
validated against the shipped set on read.

## 6. Files

- `third_party_patches/gen_camellia_layouts.py` -- host generator (ctypes
  over `libxkbcommon.so.0`; needs xkeyboard-config); writes
  `camellia_wm/src/layout_data/generated.rs`. NOTICE: xkeyboard-config
  (MIT/X11) as the data source, in the icons/wallpapers shape.
- `camellia_wm/src/layout_data/{mod.rs, generated.rs}` -- types, tables.
- `camellia_wm/src/render/keyboard_layout.rs` -- pure: `translate`,
  `Compose`, `KeyboardLayouts` (order/active/cycle/set), the persistence
  document; unit-tested off device.
- `camellia_wm/src/keyboard.rs` -- the seam call; `Action::CycleLayout`.
- `camellia_wm/src/window_service.rs`, `snapshot.rs`, `hanging_get.rs` --
  `WatchLayout`/`SetLayout`/`CycleLayout` in E0's shapes.
- `fidl/camellia.window/window.fidl` -- the three methods.
- `camellia_panel/src/main.rs` (+ `winit_fuchsia_runtime::shell::Request`)
  -- the layout slot.
- `camellia_settings/data/defaults.ron`, `camellia_settings_app/src/
  {schema,pages,keybindings}.rs` -- `input.layouts`, the Layouts section, the
  `cycle_layout` slot.

## 7. Phases

1. **Generator + tables + pure translation** (host + unit tests only): the
   generator, the 25 tables, `translate`/`Compose`, goldens (§8.1-8.3).
2. **The seam + switching + persistence**: wire `translate` into
   `process_key_event`, `cycle_layout` binding, `/data` persistence,
   Inspect. On-device: type Greek in the gallery. This is the first
   user-visible increment and is QA'd on its own (§9).
3. **Protocol + panel slot + Settings page**: `WatchLayout` and friends,
   the indicator, the Layouts section.

## 8. Tests

1. **Generator golden** (pure, in `layout_data`): pinned `(usage, slot) ->
   Output` for a representative set per family -- `gr`: `A`->`α`,
   `Shift+A`->`Α`, `Caps+A`->`Α`, `Caps+Shift+A`->`α`, `;`->`Dead(Tonos)`,
   `Shift+;`->`Dead(Dialytika)`, `W`->`ς`, `Shift+W`->`΢`? (whatever xkb
   says -- the test pins the generator, the generator pins xkb); `de`:
   `Y`<->`Z` swap, `AltGr+Q`->`@`, `AltGr+8`->`[`, `<LSGT>`->`<`;
   `fr`: `A`->`q`, `Shift+2`->`2`, `2`->`é`, `AltGr+0`->`@`; `us`: identity
   on ASCII. A CLDR-style drift fails here, loudly.
2. **Compose**: tonos+alpha -> ά, dialytika+iota -> ϊ, acute+e -> é,
   acute+space -> ´, acute+x -> `´x` (two forwards), two dead keys ->
   first's standalone then pending second, Escape clears without emitting,
   a focus change clears; property: `Compose` never holds more than one
   pending key and never consumes two presses without emitting or resetting.
3. **Translate**: releases untouched; `CTRL`/`META`-held presses untouched
   (§3.4) in every layout; absent usages untouched; consumed press's
   release consumed; every `KeyCombo` in the packaged bindings still
   matches with `gr` active (compose with the A4 binding tests -- the
   "`Mod+Q` still works in Greek" pin).
4. **State**: `order` filtering with unknown names; persisted name outside
   `order` falls back; cycle wraps; config drop moves to `order[0]`; the
   persistence document round-trips.
5. **Protocol**: `WatchLayout` park/unpark in `hanging_get`'s shape;
   `SetLayout` of an unknown name is refused; `CycleLayout` publishes.
6. **Runtime tripwire** (A11's, extended): a `key_meaning` of `ω` produces
   `text = "ω"` whatever the physical key.
7. **Settings**: `input.layouts` in the bijection test as `STRUCTURED`;
   the Keyboard page reset restores `["us", "gr"]`; the catalogue names
   `cycle_layout`.

## 9. FEMU QA

AEMU forwards the host keyboard as HID usages, so a US host keyboard is
exactly the input a layout is defined over. In `cosmic_gallery_app`'s text
field: `Mod+Shift+Space` -> the panel reads `EL`; type `γειά σου` on the
Latin keys `geia sou` -> Greek renders (Roboto covers Greek);
`;` then `a` -> `ά`; `Shift+;` then `i` -> `ϊ`; `Caps` -> `ΓΕΙΑ`; `Ctrl+A`
still selects all, `Ctrl+C`/`Ctrl+V` still copy and paste, `Mod+Q`,
`Mod+Up`, `Mod+1` still work; switch to `de`: `y`/`z` swapped, `AltGr+q`
-> `@` (AEMU: right Alt); switch back to `us`: ASCII. Restart the session:
the last layout is active again and the panel shows it. Settings > Keyboard
> Layouts: disable `de`, the cycle skips it; change the chord, the old one
stops working. B8: a Greek-text golden is not added (no input can be
synthesised on this FEMU), so §8's unit tests and this hand pass are the
acceptance.

## 10. Close-out (2026-09-13)

Three phases, three commits, one day.

**Phase 1** -- the generator, 25 tables, the pure translator, 21 tests.
**Phase 2** -- the seam, `cycle_layout`, `input.layouts`, persistence,
Inspect. **Phase 3** -- `WatchLayout` / `SetLayout` / `CycleLayout` on
`WindowManager`, the panel's slot, the Settings Layouts editor (ordered
list: move up / move down / remove, "Add layout" over the rest of the
shipped set), `layout_names.rs` (now `camellia_layouts`) written by the same generator run so the
two sides cannot disagree (pinned by a Settings-app test that reads the
WM's tables).

### 10.1 Verified

- **Operator's typing pass (phase 2, on FEMU):** `Mod+Shift+Space` switches
  to Greek; Latin keys type Greek; `w` -> `ς`, `Shift+W` -> the
  dialytika-tonos dead key (override, §3.1); tonos and dialytika compose;
  `Mod+Space` and `Mod+Q` still work in Greek; the switch back to `us`
  restores ASCII; after a session restart the desktop comes up in Greek.
  Caps Lock and the clipboard were not exercised (FEMU has no Caps Lock;
  `camellia.clipboard` does not exist yet).
- **Scripted (phase 2/3):** the Inspect gauge follows every change; a
  reorder via `settings-ctl` keeps the active layout; removing the active
  layout moves it to the first and the panel's indicator follows within a
  millisecond (`A12: active layout is now gr` -> panel `keyboard layout gr
  (EL)`); an unknown name warns and is dropped; the panel shows `US` at rest.
- **Operator's phase 3 pass (FEMU, 2026-09-13):** the panel indicator
  shows the active label and cycles on click; from the Settings Keyboard
  page, German and French were added -- the panel walked `US` -> `EL` ->
  `DE` -> `FR`, the keyboard changed with each -- and the ordering and
  removal controls behaved; everything else on the pass list held.
- All four unit suites green (WM, Settings app, panel, runtime).

### 10.2 Things worth remembering

1. **xkb's Compose is not the accent you expect.** Tonos + space gives the
   ASCII apostrophe; the real `´` only for tonos + tonos. The goldens pin
   xkb, not intuition -- which is the point of generating rather than
   authoring.
2. **The generator sorts by HID usage, not by evdev keycode.** The first run
   sorted by keycode and every binary search missed; the golden caught it
   before it reached a device.
3. **Overrides belong in the generator**, recorded with their reason, so a
   regeneration keeps them and a reader of the table knows they are not xkb.
4. **A panel slot, not an applet,** for anything that needs `WindowManager`:
   the privilege is the design, not the widget.
