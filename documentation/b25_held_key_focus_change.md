# B25 — Held-key state across a focus change

Status: **done 2026-09-25 -- verified by unit tests** (see §6). Roadmap:
[ROADMAP.md](../ROADMAP.md) (Epic B, completed) B25. Small change; one doc.

## 1. The defect

A key held while keyboard focus moves stays *held* in the window that lost
focus.

- **Client.** `winit_fuchsia_runtime/src/input.rs` `spawn_keyboard_listener`
  kept a `pressed` set driven by `Pressed`/`Released` only, dropped
  `Sync`/`Cancel` (`_ => continue`), and never cleared it on
  `Focused(false)`. The set is what `ModifiersChanged` is computed from.
- **WM.** The input3 interposer (`camellia_wm/src/keyboard.rs`) forwards each
  key to whichever listener is the target *now* (the focused window, or E4's
  shown launcher). A key pressed while A was the target and released after B
  became it is delivered `Pressed -> A`, `Released -> B`. Nothing ever tells A.

Repro: hold Shift in window A, click window B (G4 makes that a focus change
with the key still down), release Shift, click back into A and type — A still
believes Shift is down until Shift is next released *in A*. Ctrl is worse (a
text field reads every letter as a shortcut). `Mod` chords do not trigger it on
the packaged config, because `mod_key = "LEFTALT"` is a custom modifier the WM
consumes and never forwards.

This is C6a §14's stuck-modifier bug one layer down: the WM fixed its own
`mod_latch` by honouring `Sync`/`Cancel`, and never extended the same contract
to the clients it forwards to.

## 2. The contract we are implementing

`fuchsia.ui.input3/events.fidl` (`KeyEventType`): a recipient that tracks
keyboard state reads `SYNC` as "this key is actuated, you just gained focus"
and `CANCEL` as "this key is no longer actuated for you, you lost focus". No
`RELEASED` follows a `CANCEL`. Scenic's own keyboard service sends exactly these
on a focus change; the interposer, which replaces that service for our clients,
must do the same.

winit's matching convention (`KeyEvent` docs, `is_synthetic`): on focus loss a
backend emits a **synthetic release** for every held key and an empty
`ModifiersChanged`; on focus gain, synthetic presses for held keys.

## 3. Design

Two halves, either of which fixes the symptom on its own; together they make
both sides honest.

### 3.1 WM: a forwarding ledger (`render/key_forward.rs`, pure)

`ForwardLedger { target: Option<u64>, held: Vec<KeyEvent> }` — the koid the
last forwarded key went to, and every key forwarded as actuated and not yet
de-actuated.

`route(target, event) -> Vec<Routed { koid, event }>`:

1. If `target` differs from the ledger's, then for every held key emit
   `CANCEL` to the old target (if any) and `SYNC` to the new one (if any),
   stamped with the incoming event's timestamp. Adopt the new target.
2. Update `held` from the incoming event: `Pressed`/`Sync` insert (replace if
   present), `Released`/`Cancel` remove.
3. Emit the event itself to the target (nothing if there is none).

Keys the WM consumes (hotkeys, the custom mod key, dead keys) never reach
`route`, so they are never held and never cancelled — the same keys the client
never saw pressed. An orphan `Released` (a hotkey whose modifier was let go
first) passes through unchanged, as it does today.

The ledger is lazy: the old target is told at the **next key event** after the
target changes, which is normally the release of the held key itself. That is
enough because (a) the old window is unfocused in between, so its belief is
harmless until focus returns, and (b) the client half below resets on focus
loss immediately. It keeps the WM from needing a focus-change hook at all —
focus changes from at least eight places (D4 §11), and the forwarding target
also changes on a launcher toggle, which is not a focus change.

`keyboard.rs` groups the routed events by koid, sends each group in order on
one task (so a `SYNC` prefix precedes the event it prefixes), and answers the
interposer's responder with the status of the **target's** group, which is
the existing semantics.

### 3.2 Client: a held-key tracker (`winit_fuchsia_runtime/src/keys.rs`, pure)

`KeyTracker` owns the held set that used to be a local in the listener, and
decides what each input3 event means to winit:

| input3 | held before | effect | winit event |
|---|---|---|---|
| `Pressed` | any | insert | `Pressed` |
| `Released` | any | remove | `Released` (orphans kept, as today) |
| `Sync` | no | insert | synthetic `Pressed` |
| `Sync` | yes | none | none (dedup) |
| `Cancel` | yes | remove | synthetic `Released` |
| `Cancel` | no | none | none (dedup) |

`focus_lost()` drains the set and returns the keys to release synthetically.
The tracker is shared (`Rc<RefCell<_>>`, one executor) between the keyboard
listener and the focus pump, so `WatchFocused(false)` releases every held key
and emits `ModifiersChanged(empty)` *before* `Focused(false)` is injected. The
dedup rows are what make the two halves compose: the WM's later `CANCEL` for a
key the focus loss already released is a no-op.

Shell surfaces have no focus pump; they get the WM half only. Popups have no
keyboard listener.

### 3.3 `iced_fuchsia`

Its listener already honours `Cancel`; it now also treats `Sync` as actuated.
Its focus source (`ViewRefFocused`) never fires under the WM (A11), which is
B32 item 4 — so on that path the WM half is what fixes the symptom.

## 4. Tests

- `render/key_forward.rs`: target change cancels to the old and syncs to the
  new; no target change emits only the event; a released key is no longer
  cancelled; no target means nothing emitted but state kept; `None -> Some`
  syncs only; orphan release passes through; order within a batch.
- `keys.rs`: the table above row by row; `focus_lost` drains and is idempotent;
  modifiers recomputed from the tracker.

## 5. FEMU acceptance

Hand test (no input can be synthesised here): hold Shift in a libcosmic text
field, click another window, release, click back, type — lowercase. Same with
Ctrl (typing inserts text rather than firing shortcuts). Log lines
`B25: cancel N held key(s) to koid ...` and the client's
`B25: focus lost with N held key(s)` show which half acted.

## 6. Close-out (2026-09-25)

- **Build:** `fx build //src/camellia //src/camellia:tests //build/images/updates`
  clean. Changes are confined to `//src/camellia`: no fork, no patch, nothing
  to bless.
- **Unit tests:** 8 in `camellia_wm` (`render::key_forward`), 5 in
  `winit_fuchsia_runtime` (`keys`), all passing; `fx test //src/camellia`
  21/21 packages.
- **FEMU hand pass: not reproducible, and that is the finding.** The running
  WM was confirmed to be this build (the `camellia_wm` merkle root reported by
  `ffx component show` matched the local package manifest). Holding Shift
  across a click into another window, and separately holding `j`, produced
  **no** `B25:` line from either half. The same log shows every `LeftAlt` as a
  `Pressed`/`Released` pair 0.2-2 ms apart -- C6a §12's finding that FEMU
  brackets a key around the event it belongs to rather than reporting it held.
  With nothing held at the moment focus moves, there is nothing to cancel, so
  lowercase `abc` after the Shift test is what the unfixed build would also
  have shown. The test cannot distinguish fixed from unfixed here.
- **Carried forward:** re-run §5 (Shift, Ctrl, a held letter, the launcher
  toggle) on the NUC during H0, where keys are held for real. Expected there:
  the client's `B25: focus lost with N held key(s)` on the click, and the WM's
  `B25: cancel N held key(s) to koid ...` on the release.
