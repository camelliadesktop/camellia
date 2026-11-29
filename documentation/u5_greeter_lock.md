# U5 — Greeter and lock screen

Status: **done (2026-11-01)**; results in §8. Epic U, ROADMAP_WM.md. Builds on U1
(§5 policy, §6 lifecycle, user list, 5-minute idle lock), U2 (the daemon),
U4 (the user layer; the WM watches `Session`). Acceptance (roadmap): a
scripted key press reaches no app while locked; unlock restores windows in
place.

Decisions (operator, 2026-11-01):

| Question | Decision |
|---|---|
| First boot (no accounts) | **The greeter sets up the administrator account** and shows its recovery key once |
| The lock screen | **The user's name and the passphrase field only**; logging out needs unlocking first |
| Lock on sleep | **Recorded for later**: Camellia has no suspend path yet (§7) |
| The lock key | **`Mod+Escape`** (COSMIC's; `Mod+L` is already focus-right) |

## 1. Goals and non-goals

Goals:
- `camellia_greeter`, a libcosmic full-screen overlay shell surface, shown
  by the window manager whenever nobody is logged in or the session is
  locked:
  - **Setup** (no accounts): name, passphrase twice with live policy
    feedback, then the recovery key once ("I have saved it"), then logged
    in.
  - **Login** (logged out): the user list (U1); choose one, type the
    passphrase; wrong-passphrase and throttle messages (with the wait);
    "Forgot passphrase?" (recovery key, new passphrase twice, then the new
    recovery key once).
  - **Unlock** (locked): the user's name and the passphrase field.
- The **curtain**: while the greeter is up the window manager parks every
  window, dismisses popups and refuses new ones (toasts suppressed), sends
  every key to the greeter, runs no hotkey, and lets the pointer reach only
  the greeter.
- **Locking**: `Mod+Escape`, `Session.Lock`, and an idle timer in the window
  manager (it sees every input), default 5 minutes, `0` off, set in
  Settings > Display > Screen lock ("Lock after", 0-120 minutes, live).

Non-goals: Settings pages for accounts (U7), lock on
sleep (§7), switching user without logging out, avatars.

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| A toggleable overlay shell surface takes every forwarded key while shown (E4, the launcher) | `keyboard.rs`, `shell_visible` | The greeter is one, with a priority over the launcher and no Escape |
| Every child of `#shell` gets the same capabilities, `WindowManager` included | `camellia_wm.cml` | The greeter gets its own collection, `#greeter`, offered `Greeter` and `Session`; the shell gets neither |
| A window with no placement is detached from the scene (B12a) | `render/parking.rs` | The curtain removes every placement; lifting it re-attaches each window where the unchanged model puts it |
| The window manager follows `Session.WatchState` (U4) | `main.rs::watch_account` | The same feed carries the state that raises and lowers the curtain |
| The greeter talks to `camellia_accounts`, not the window manager | — | The H7 rule (`wm_link`) concerns only its `WindowSelf` |

## 3. Design

### 3.1 Window manager

- **The greeter surface** is synthesised like the dock and launcher, from
  a `greeter` config section whose only field is its URL (packaged; empty
  in a test realm without one): anchor `fill`, layer `overlay`, no strut,
  no WM background, toggleable, collection `greeter`, never relaunched by
  an account change (it is what the account changes through).
- **State**: `AccountChanged` carries the session state. The curtain is up
  for `LOGGED_OUT` and `LOCKED`, down for `ACTIVE`, unknown (down) until the
  first report.
- **Curtain up**: show the greeter; dismiss every popup; refuse
  `CreatePopup` from anyone but the greeter; lay out with no window
  placements (all parked); route every key to the greeter, before the
  hotkey table, so no chord runs (not even `Mod+Escape`); the pointer can only
  hit the greeter, which fills the display above everything else.
- **Curtain down**: hide the greeter, lay out again (windows return to their
  places), keys and hotkeys as before.
- **Locking**: a `lock` keybinding action (`Mod+Escape` in the packaged
  defaults) calls `Session.Lock`; the idle timer counts from the last key or
  pointer event and calls `Session.Lock` after `lock.idle_minutes`
  (packaged 5; `0` off) while `ACTIVE`.

### 3.2 `camellia_greeter`

States, from `Greeter.WatchAccounts` and `Session.WatchState`:

```
LOGGED_OUT, no accounts  -> Setup -> RecoveryKey -> (logged in)
LOGGED_OUT, accounts     -> Users -> Passphrase -> (logged in)
                                  -> Recover -> RecoveryKey -> (logged in)
LOCKED                   -> Unlock -> (unlocked)
ACTIVE                   -> nothing (the window manager hides the greeter)
```

- Passphrases live in the text fields only as long as the screen does and
  travel as bytes; the greeter never logs them.
- Setup and recovery check the passphrase with `CheckPassphrase` as it is
  typed and enable "Continue" only when both fields match and it passes.
- After a wrong passphrase: "Wrong passphrase", and `GetAttempts`' wait as a
  countdown while throttled.
- The recovery key screen is the only place a key is ever shown: monospace,
  in its groups, with "I have saved it" before continuing.
- **`Recover` does not log in** (changed from U1/U2): the daemon mounts the
  volume to prove the key, locks it again, saves the new slots and returns
  the new key. Had it logged in, the curtain would drop on `ACTIVE` with the
  new key never shown. The greeter logs in with the new passphrase once the
  key is confirmed saved, as after Setup.
- A form whose request is in flight stays on screen: creating the first
  account changes the account list (Setup would become Passphrase) before
  the reply with the key arrives. The passphrase to log in with is kept at
  submit, not read back from the fields after the reply.
- `Escape` empties the passphrase on the login and unlock screens and keeps
  the focus (a text input drops it on `Escape`, and what is typed next would
  go nowhere).

### 3.3 Routing

`camellia.accounts.Greeter` and `Session` from `#camellia_accounts` to
`#camellia_wm` (weak, as `Session` already is), and the window manager
offers them to `#greeter` only, with what any shell surface needs (fonts,
theme, icons, Flatland, sysmem, keyboard, `WindowSelf`).

## 4. Performance

The curtain is a layout and a few `SetVisible`-style edges; windows parked
release their buffers as hidden windows always have (B12b). The idle timer
is one timer, re-armed on input at most once a second.

## 5. Security

- Only the greeter holds `Greeter` (Login, CreateFirstAccount, Recover);
  shell surfaces and apps cannot try passphrases.
- While locked nothing of the session is on screen (every window detached,
  popups gone, the greeter opaque over the shell), no key reaches an app,
  and no hotkey runs.
- The greeter cannot be disabled by a settings override: its URL is not a
  user setting, and a missing greeter leaves a curtain with nothing to type
  into, which fails closed.
- Passphrases are not logged anywhere; the daemon's throttling (U1 §6.5)
  applies to the greeter as to every caller.

## 6. Tests

- Unit (greeter, `camellia_greeter_tests`): the state machine (which screen
  for which state and account list, a form in progress kept, a recovery key
  never dropped before it is confirmed), the passphrase gate, the wait text.
- Unit (WM): the idle decision (`curtain::idle_due`).
- Hermetic (`camellia_accounts_tests`): `Recover` leaves the session logged
  out and the new passphrase logs in.
- Evidence of delivery: the runtime counts every key a process's windows are
  sent, `root/input/keys_received_total`; the greeter publishes its screen,
  `root/greeter/screen`, for a test to wait on before it types.
- T3 `lock`: Hello open and focused; three keys reach it (6 events);
  `Mod+Escape`; the session is `locked`, the greeter on `unlock`, Hello
  invisible; keys and `Mod+Q` (close) typed behind the curtain; `Escape`,
  the passphrase and `Enter` unlock; Hello visible and focused; one more key
  and the count is 8 -- nothing typed while locked arrived.
- T3 `greeter_login`: logout; the greeter on `passphrase`; the passphrase
  typed logs in; the greeter `hidden`; `Mod+H` launches Hello, focused.
- Golden `lock_screen`: the lock screen over an open window -- the curtain
  where the window was, the name and message, the focused field's end and
  the card's corner (crops clear of the blinking caret).

## 7. Lock on sleep (recorded)

Neither FEMU nor the NUC build suspends today. When Camellia drives suspend
(the H series on the NUC), the hook is the window manager: before it lets
the system suspend it calls `Session.Lock` and waits for `LOCKED`, so the
first frame after resume is the curtain.

## 8. Results

Shipped: `camellia_greeter` (libcosmic, the `#greeter` collection); the
curtain in the window manager (`curtain.rs`; the greeter surface in
`config.rs` / `shell.rs`; key, pointer, popup and placement gates);
`Mod+Escape` and the idle lock (`lock.idle_minutes`, packaged 5); `Recover`
without login.

On FEMU (1.35 scale, camellia-dark): first boot shows Setup; the account is
created, its key shown once, and "I have saved it" logs in. `Mod+Escape`
locks; a wrong passphrase says so; the right one unlocks with the windows
back where they were. After `idle_minutes: 1` the session locked 49 s after
the setting went live (a 15 s tick). Six wrong passphrases in a row show
"Try again in 26 seconds", counting down. With two accounts logout shows the
list; "Forgot passphrase?" took Bob's recovery key and a new passphrase,
showed the new key with the session still `logged-out`, and logged in on
confirmation. Each attempt costs one Argon2id at 256 MiB, 618 ms here.

Key isolation, measured: Hello's `keys_received_total` read 6 after "abc",
still 6 after typing and `Mod+Q`, `Mod+Up` behind the lock (the window kept,
`visible` 0), and 10 after unlocking and typing two more.

Found and fixed on the device:

1. **The greeter was never placed.** A toggleable shell surface of size 0
   waits for its client to report a size; a `fill` surface's size is the
   display's. Fill surfaces are exempt.
2. **The session showed through.** Toggle surfaces get the popup opacity
   (C17, 0.92) on their content, and the theme's background is translucent.
   The greeter's content is at 1.0 and it paints the theme's background
   opaque.
3. **The pointer went to the panel.** The shell hit list skips `fill`
   surfaces (they are wallpapers), so a click on the greeter reached the
   panel under it. While the curtain is up the greeter is the only target.
4. **The greeter panicked when its screen changed** (`Downcast widget
   state` in a `text_input`'s layout). libcosmic's iced fork carries widget
   state across views **by widget `Id`**: the plain name input and the
   secure passphrase input shared one focus id, so the secure input got
   state with no icon child. One id per screen. Lesson: an `Id` is an
   identity, not a focus handle -- never give it to two differently built
   widgets.
5. **A crashed greeter never came back** -- nor, since E3/E4, a crashed
   dock or launcher: the relaunch looked the surface up in
   `[[shell_surface]]` only, not among the synthesised surfaces. It reads
   `configured_shell_specs` now.
6. **`Escape` dropped the field's focus**, so the passphrase typed next went
   nowhere and `Enter` submitted the old text (§3.2).
7. **Setup lost the new account's key and login**: the account list arrives
   before `CreateFirstAccount` replies (§3.2).
8. **`Recover` logged in before the key was shown** (§3.2).
9. **The mouse did not count as activity.** Mouse samples reach the window
   manager as `MouseSample`, not the `PointerMove`/`PointerButton` the idle
   timer listened to, so a session used only with the mouse locked after
   `idle_minutes` regardless. Measured after the fix, at 1 minute: 100 s of
   mouse movement every 20 s kept the session active; left alone, it
   locked about 72 s after the last movement (one 15 s tick past the
   minute).

The idle timeout is a row in Settings > Display, "Screen lock": set to 1
there with the `-` button, the session locked on its own (the WM reads the
value on every tick, so a change applies without a restart).

The golden harness: the idle lock is off (`config/golden.ron`); each
scenario logs in or unlocks the harness's own account first (never another
account's: a wrong guess counts against its throttle); an `accounts` step
waits for `locked` / `active` / `logged-out`; `value` reads the greeter
with `shell = "greeter:greeter"`.

Follow-ups: the account list's buttons are content-sized, not full width
(`width(Fill)` on libcosmic's text buttons and their column had no effect;
cosmetic); a held key behind the lock and the feel of
the curtain need the NUC (H0); lock on sleep (§7); the idle timeout's
Settings page (U7). `greeter_login` assumes the harness's account is the
only one.

## 9. Hardening: crashes behind the lock (2026-11-01)

A review of "what if the lock screen crashes" found the design sound -- the
lock is the window manager's curtain, decided by the accounts daemon's state,
not the greeter -- and two gaps:

1. **A window manager restart failed open.** `curtain::is_up` treated "no
   state reported yet" as unlocked (so test realms without an accounts
   daemon worked). A WM crash behind the lock (H7 restarts it and relaunches
   the apps) could place windows and deliver keys until the daemon's first
   report. Now it **fails closed**: only `ACTIVE` lowers the curtain; the one
   exception is a realm where the daemon cannot be reached at all before its
   first report (`MessageInternal::AccountsAbsent`). A daemon that dies after
   reporting leaves the last state standing.
2. **A greeter crash showed the shell.** The curtain detached windows but
   left shell surfaces, which the opaque greeter covered; with the greeter
   dead the wallpaper, panel (clock, notification indicator) and dock (the
   running apps) showed until its relaunch -- untouchable, but visible. Now
   the WM attaches its own opaque fill under the curtain (`curtain::FILL`,
   `#121212`, nobody's theme) immediately below the greeter, or over
   everything when there is no greeter (`curtain::fill_slot`), with its own
   infinite hit region so nothing under it can be touched either (touch is
   not interposed). This is what Wayland's `ext-session-lock-v1` asks of a
   compositor whose lock client dies.

Evidence: unit tests (`the_curtain_fails_closed_until_the_daemon_reports`,
`the_fill_goes_just_below_the_greeter_or_on_top`); WM Inspect
`curtain/{up, fill_attached, fill_on_top_total}`; T3 `lock_crashes` -- the
greeter killed behind the lock (the fill goes over everything; keys and
`Mod+Q` reach no app; the greeter returns and unlocks) and the window manager
killed behind the lock (it returns with the curtain up and Hello's relaunched
window invisible; keys typed before unlocking never reach Hello). By hand on
FEMU: a screenshot taken straight after killing the greeter is plain
`#121212` from edge to edge; the greeter was relaunched 1 s later.

