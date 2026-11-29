# F7: power and session actions in the system menu

Status: **done** (2026-11-24): `run_all.py` green with the three F7
scenarios, `system_menu` re-blessed, FEMU QA by the operator (§10); the store's
update restart from a UEFI boot (QA 6) deferred by the operator.
Decisions in §8, review in §9. Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) Epic F, F7. First of the applet sequence
(F7, F0, E6, F5, F4a, F4b, F3, F8, F6).

## 1. Goals and non-goals

The panel's system menu (E2) shows Sleep, Restart, Shut Down and Lock Screen,
and none of them does anything: they fall through to
`other => log::info!("E2: system menu action ...")` in
`camellia_panel/src/main.rs`. There is no Log Out row. On the NUC the only
way to power off is `ffx` or the button.

**Goals**

- **Lock Screen** locks (`Session.Lock`, U5), as `Mod+Escape` does.
- **Log Out** (new row) ends the session (`Session.Logout`, U4).
- **Restart** and **Shut Down** end the session the way Log Out does --
  every app is asked to close first, the user layer is destroyed, the volume
  is locked -- and then reboot or power off the device.
- **Restart** and **Shut Down** ask once ("Restart now?") before closing
  anything; Lock and Log Out act at once.
- An app that declines to close (unsaved work) stops the action, and the
  menu offers to go ahead anyway. As for U4's logout, the apps that agreed
  have already closed by then (`WindowManager.CloseApps`).
- **Sleep** is hidden.
- **The greeter** gets Restart and Shut Down while nobody is logged in, as
  on most login screens (not on the lock screen).
- **The store's "Restart to update"** (P0b) goes through the same path, so
  a system update no longer stops apps without asking them; the store
  gives up its own `statecontrol.Admin`.

**Non-goals**

- Sleep / suspend. `statecontrol.Admin.Shutdown` has no suspend action and
  `SuspendToRam` is deprecated; suspend on x64 Fuchsia is unverified. The row
  returns with a task that can prove it on the NUC (and locks on resume,
  U5 §7).
- Power buttons on the lock screen (§2.3).
- The physical power button (an input-pipeline / `fuchsia.ui.policy` matter;
  verified on the NUC, H0a, if at all).
- The About row (unchanged; its own small task).

## 2. Architecture and topology

### 2.1 Who does what

```
 camellia_panel (in #shell)                camellia_accounts (static child)
 ┌────────────────────────┐  Session.Lock  ┌──────────────────────────────┐
 │ menu row ─► shell::     │──────────────►│ lock()                        │
 │   Request::Session(..)  │  Session.Logout│ logout(force)                 │
 │ (fasync worker)         │──────────────►│   CloseApps ─► camellia_wm    │
 │                         │  Session.      │   destroy user:session        │
 │ ShellEvent::            │  Shutdown      │   lock the volume             │
 │   SessionRefused ◄──────│──────────────►│ shutdown(action, force)       │
 └────────────────────────┘                │   = logout(force), then       │
                                            │   statecontrol.Admin.Shutdown │
 camellia_greeter (in #greeter)             │                               │
   power buttons ─ Session.Shutdown ──────►│  (LOGGED_OUT: Admin at once)  │
                                            │                               │
 camellia_store (static child)              │                               │
   "Restart to update" ─ Session.Shutdown ─►│  (reason SYSTEM_UPDATE)       │
                                            └──────────────────────────────┘
 camellia_wm: WatchState → curtain (U5)
```

- **The accounts daemon is the one place that ends a session**, so it is the
  one place that ends a session *and then the machine*. Restart is Log Out
  followed by `Admin.Shutdown`; nothing else learns a new shutdown order.
- **The panel, the greeter and the store only ask.** None holds `Admin`;
  the store's P0b route to it is removed.
- **The WM changes nothing.** It already watches `Session.WatchState` and
  raises the curtain on `LOCKED` / `LOGGED_OUT`.

### 2.2 Why end the session before the platform does

On a reboot the component framework stops everything in order, and the
daemon's `on_stop` already locks the volume (U4 §7). That protects the
volume but not the user's work: apps are stopped, not *asked*. Going
through `logout` first gives every app the same close request as its close
button, so an editor can say "unsaved changes", and gives the WM its
`CloseApps` flush of `window_states.json`. It also puts power-off on the
path U8's logout audit already measures.

### 2.3 Session states

| State | `Lock` | `Logout` | `Shutdown` |
|---|---|---|---|
| `ACTIVE` | locks | logs out | logs out, then `Admin.Shutdown` |
| `LOCKED` | no-op (idempotent, today) | logs out (today) | **`BAD_STATE`**: the lock screen must not power off the machine from a stale menu |
| `LOGGED_OUT` | `BAD_STATE` (today) | `BAD_STATE` (today) | `Admin.Shutdown` at once (no apps, no volume): the greeter's buttons |

Any account may restart or shut down, not only an admin: one seat, one
session, the person in front of the machine (the convention on every
single-user desktop; polkit's default for a local active session).

## 3. API and protocol design

`camellia.accounts` is off-axis (session lifecycle, not compositing); this
adds one method and one enum to its existing `Session`, which already holds
"the verbs every session offers".

```fidl
/// F7: what `Session.Shutdown` does once the session has ended.
type PowerAction = flexible enum : uint32 {
    RESTART = 1;
    POWER_OFF = 2;
};

/// F7: why, for the platform's shutdown record.
type PowerReason = flexible enum : uint32 {
    /// A person chose it (the menu, the greeter).
    USER_REQUEST = 1;
    /// The store, finishing a staged system update (P0b).
    SYSTEM_UPDATE = 2;
};

open protocol Session {
    // ... WatchState, Lock, Logout unchanged ...

    /// F7: ends the session as `Logout` does, then restarts or powers off
    /// the device. If an app declines to close and `force` is false, the
    /// reply is `APPS_STILL_OPEN` and the session continues (the apps that
    /// agreed have closed). `BAD_STATE` while `LOCKED`. With nobody logged
    /// in, goes straight to the device. Replies once the session has ended
    /// and the device has been asked; the reply may never arrive.
    /// `INTERNAL` if the device refused, by which time the session has
    /// already ended; also, before anything happens, for a caller's bug (an
    /// unknown value, `POWER_OFF` with `SYSTEM_UPDATE`).
    flexible Shutdown(struct {
        action PowerAction;
        reason PowerReason;
        force bool;
    }) -> () error AccountError;
};
```

- **One verb with an action**, mirroring `Admin.Shutdown(ShutdownOptions)`,
  rather than `Restart` and `PowerOff`: the two share every step but the
  last.
- `SessionObserver` does not get it (U6: it cannot lock or log out, and so
  cannot power off).
- The daemon calls `Admin.Shutdown` with `ShutdownOptions { action: REBOOT |
  POWEROFF, reasons: [USER_REQUEST | SYSTEM_UPDATE] }` (the reason mapped
  one to one) -- the current API (added at 29); `PerformReboot` and
  `Poweroff` are deprecated. `POWER_OFF` with `SYSTEM_UPDATE` is refused
  (`INTERNAL`, logged): an update finishes only by a reboot.
- The reason is the caller's word and only labels the platform's record;
  it grants nothing.

### 3.1 The panel

- `menu.rs`: Root page becomes About | Settings, Store, Launcher |
  Restart..., Shut Down... | Lock Screen, Log Out. `Action::Sleep` is
  removed; `Action::LogOut` is added (`system-log-out-symbolic`).
- **Confirmation** (operator, after review): Restart... and Shut Down... open
  `Page::Confirm(action)` in the same popup -- "Restart now?" / "Shut down
  now?", **Cancel** first, then the action -- and only that row sends the
  verb. The ellipsis is the platform convention for "a question follows".
  Lock and Log Out act at once (Lock closes nothing; Log Out is undone by
  logging in). The panel holds one pure answer for this, `menu::confirm_page`.
- `winit_fuchsia_runtime::shell::Request::Session(SessionVerb)` (`Lock`,
  `Logout`, `Restart`, `PowerOff`, each but `Lock` with `force`), served on
  the fasync worker like `OpenSettings`; a refusal comes back as
  `ShellEvent::SessionRefused { verb, why }`, `why` being `AppsStillOpen`
  or `Other`. A closed channel counts as success only for Restart and
  Power Off (the device going down); for Lock and Log Out it is the daemon
  gone, a refusal.
- **`APPS_STILL_OPEN`**: the panel reopens its menu on a new page,
  `Page::AppsStillOpen(action)`: "Some apps did not close." with **Cancel**
  and **Log Out / Restart / Shut Down Anyway** (the same request with
  `force = true`). The declining app's own "save changes?" dialog is on
  screen at the same time, so the user can save and choose the action again
  instead. The apps that agreed have already closed; Cancel keeps the
  session, not those windows. The error carries no app names; the daemon logs them, and the
  page does not need them.
- Other errors are logged; the menu does nothing visible (a `BAD_STATE`
  here means the session changed under the menu, and the curtain already
  shows why).

### 3.2 The greeter

- **Restart** and **Shut Down**, two text buttons with their icons, in the
  bottom-right corner of the logged-out screens (`Setup`, `Users`,
  `Passphrase`, `Recover`, `FirstPassphrase`) -- as GDM and the Windows
  sign-in screen place them. Never on `Unlock` (the lock screen belongs to
  a running session, §2.3) and never over a `RecoveryKey` not yet confirmed
  saved (a restart there would lose the only showing of the key). The rule
  is `flow::shows_power(&Screen)`, unit-tested per screen. An empty band of
  the same height above the card keeps the card centred.
- **Inline, not a popup** (a change from the first draft): the greeter has
  no popup of its own today, and the curtain's popup rule (only the
  greeter's) would be exercised for the first time by a power menu. Two
  always-visible buttons are less state and no new path behind the curtain.
- No confirmation: nothing is running to lose (as on GNOME's and macOS's
  login windows). They call `Session.Shutdown(action, USER_REQUEST, false)`
  through the greeter's existing `Session` connection; the buttons are
  disabled while a request is in flight. A refusal shows one line in the
  card ("The computer could not restart or shut down.").
- **The request never blocks a login** (review §9, finding 1): it runs in
  its own loop, outside the greeter's command queue, and disables only the
  two buttons (`powering`), never the form (`busy`). A `Shutdown` that
  never replies leaves the greeter usable.

### 3.3 The store

`system_update::restart()` (both callers: the "Restart now" action of the
P0b notification and `Installer.RestartForUpdate`) calls
`Session.Shutdown(RESTART, SYSTEM_UPDATE, force: false)` in place of
`Admin.PerformReboot`.

- **`APPS_STILL_OPEN`** from the notification: the store replaces it
  (`replaces_id`) with a second critical one, "Some apps did not close",
  actions **Restart anyway** (`force: true`) and **Later**. The update stays
  staged either way (as today when "Later" is chosen).
- **`APPS_STILL_OPEN`** from `RestartForUpdate` (`store-ctl restart`):
  `InstallError.APP_BUSY`, which already means "the app declined to close
  (unsaved work); nothing changed" (P3b). The first notification is still
  up for the user. (The first draft replied `Ok`; an honest error is
  better, and needs no new value.)
- **`BAD_STATE`** (locked: the notification cannot be clicked behind the
  curtain, but `RestartForUpdate` can be called by `store-ctl`): logged,
  `UPDATE_FAILED`, the update stays staged.
- With nobody logged in no store notification can be seen; the staged
  update waits for the next login, as today.

## 4. Routing

| Capability | From | To | Change |
|---|---|---|---|
| `fuchsia.hardware.power.statecontrol.Admin` | parent (session_manager offers it) | `#camellia_accounts` | **new** offer in `camellia_session.cml` (optional) |
| | | `camellia_accounts.cml` | **new** `use`, optional: a test realm without it answers `INTERNAL` |
| | parent | `#camellia_store` | **removed** (the store keeps `fuchsia.update.installer.Installer`) |
| `camellia.accounts.Session` | `#camellia_accounts` | `#camellia_wm` | exists (weak) |
| | `camellia_wm` | `#shell` | **new** offer (operator, 2026-11-24) |
| | | `camellia_panel.cml` | **new** `use` |
| | `camellia_wm` | `#greeter` | exists (U5) |
| | `#camellia_accounts` | `#camellia_store` | **new** offer; the store already uses the daemon's `SessionObserver` and `UserState.store`, so no cycle |

No change outside `//src/camellia`: session_manager already offers `Admin`
into the session.

## 5. Performance

None worth measuring: a few FIDL calls on a click. The panel's menu page is
arithmetic-sized like the others (`menu::height`).

## 6. Security threat model

- **Privilege moves, not grows:** the daemon gains `Admin` (reboot / power
  off) and the store loses it, so one component in the session holds it,
  the most trusted one (volume keys). The store's reboot now cannot skip
  the session's close step, and cannot power off or pick a boot slot.
- **Who can power off:** any holder of `Session`. Today that is the WM, the
  greeter and `accounts-ctl`; F7 adds `#shell`, i.e. every component on the
  trusted shell list (E6's model: admin-written, never an app), and the
  store (which could already reboot). A compromised shell surface could
  already lock, log out (through the WM's `CloseApps` it could close every
  app); power-off is the same class of denial, not a new kind. Apps reach
  none of it.
- **The greeter's buttons** act only with nobody logged in, where there is
  no work to lose and the person at the machine could press the power
  button anyway.
- **The lock screen cannot power off** (`BAD_STATE`), so a stale menu or a
  compromised shell surface cannot reboot past the lock to, say, a different
  boot slot -- there is no slot choice in `PowerAction` at all
  (`REBOOT_TO_RECOVERY` / `BOOTLOADER` are not exposed).
- **Forced actions** lose unsaved work, as forced logout already does; only
  an explicit second click asks for one.

## 7. Tests

**Unit**

- `menu.rs`: the root page's rows in order (Sleep gone, Log Out present);
  every acting row has an icon; each session row sends its verb unforced;
  Restart and Shut Down (only) ask first, on a `Confirm` page offering
  exactly Cancel and the action; `AppsStillOpen` pages are titled, sized by
  `menu::height` and offer exactly Cancel and Anyway; a forced verb or Lock
  never asks again.
- The daemon's state table (§2.3) as a pure function, one test per cell;
  the action/reason mapping to `ShutdownOptions`, `POWER_OFF` +
  `SYSTEM_UPDATE` refused.
- The greeter's `shows_power` for every `Screen` (never `Unlock` or
  `RecoveryKey`).
- The store's two notifications: the second replaces the first, says why,
  and its restart action is the same key labelled "Restart anyway".
- Manifests (`power.rs`, `routing`): `Admin` reaches `#camellia_accounts`
  alone and the store does not use it; `Session` reaches the WM, the store
  and `accounts-ctl` from the session and `#shell` and `#greeter` from the
  WM, and the panel never offers it to `#applets`.

**Hermetic (`camellia_accounts_tests`)** -- the realm gains a fake
`statecontrol.Admin` that records each `ShutdownOptions`:

1. `ACTIVE`, `Shutdown(RESTART, false)`: logged out (volume locked, the U8
   audit gauges at zero), then exactly one `Admin.Shutdown{REBOOT,
   [USER_REQUEST]}`.
2. `POWER_OFF` likewise, with `POWEROFF`.
3. An app declines (the realm's fake `WindowManager.CloseApps` returns one
   window): `APPS_STILL_OPEN`, still `ACTIVE`, no `Admin` call; then
   `force = true`: logged out and one call.
4. `LOCKED`: `BAD_STATE`, no call, still locked.
5. `LOGGED_OUT`: one call, no logout.
6. The fake `Admin` fails: `INTERNAL`, and the session is `LOGGED_OUT`.
7. `SYSTEM_UPDATE` reaches `Admin` as `[SYSTEM_UPDATE]`; with `POWER_OFF`
   it is refused before the logout.

**Store**: the notification loop is not unit-tested against a fake
`Session` (the store has no FIDL test realm); it is checked by hand
(FEMU QA 6).

**Scripted (T3, `testing/golden/scenarios.toml`)**

- `menu_lock`: open the menu, click Lock Screen; the lock screen shows;
  the passphrase unlocks.
- `menu_restart_cancel`: Restart... opens "Restart now?"; Cancel leaves
  the session and the app. If the confirmation regresses, this restarts
  the emulator -- loudly, on purpose.
- `menu_logout`: with the multi-window app open (it declines to close), Log
  Out is refused and the menu reopens on "Some apps did not close"; Log Out
  Anyway logs out; the harness logs its account back in.
- `system_menu`'s golden changes (Restart..., Shut Down..., Log Out in place
  of Sleep): re-blessed with this change.

A confirmed Restart and Shut Down are not scripted on FEMU (they end the
run); the hermetic cases cover their logic.

**FEMU QA (by hand)**

1. Lock Screen locks; Log Out reaches the greeter.
2. Restart... asks "Restart now?"; Cancel does nothing. With the Text
   Editor holding unsaved text and Hello open, Restart: Hello closes, the
   editor asks to save, the menu shows "Some apps did not close"; Cancel
   keeps the session and the editor; Restart Anyway restarts.
3. Shut Down powers the emulator off; on the next boot the window states
   restore (the `CloseApps` flush ran).
4. `ffx log` shows `F7:` lines for each action and the reason
   `USER_REQUEST` in the platform's shutdown log.
5. Log out; the greeter shows Restart and Shut Down in the bottom-right
   corner; each works. Lock; the lock screen shows neither.
6. The P0b update (UEFI boot, P0 §11.5) with the Text Editor holding
   unsaved text: "Restart now" brings the editor's save dialog and the
   "Some apps did not close" notification; Restart Anyway reboots into the
   new slot, and the platform logs `SYSTEM_UPDATE`.

## 8. Decisions (operator, 2026-11-24)

1. **`Session` is offered to every `#shell` member**, not to the panel
   alone: the shell list is trusted (E6) and the WM already gives every
   member `CloseApps`. Not a `WindowManager` verb: session lifecycle stays
   off the compositor axis.
2. **The greeter gets Restart / Shut Down in F7** (§3.2; inline buttons,
   not a popup).
3. **The store's restart is folded into F7** (§3.3); the store loses
   `Admin`.

## 9. Review (2026-11-24, before the first test run)

A re-read of the whole change for security, elegance and maintainability.
Fixed:

1. **A greeter power request could block login.** It shared `busy` with
   the forms, and ran in the greeter's one-at-a-time command queue; a
   `Shutdown` that was accepted but never took the device down, or never
   replied, left nobody able to log in. Now its own flag (`powering`,
   buttons only) and its own loop (§3.2).
2. **"Nothing happens" was false.** `CloseApps` closes every app that
   agrees and returns only those that refused; the FIDL, runtime and store
   docs said otherwise. Corrected everywhere: the session continues, the
   agreeing apps have closed. (U4's `Logout` doc had the same error.)
3. **The store's second notification named a button it no longer had**
   ("choose Restart now again"). Now: "Save your work in them, then choose
   Restart anyway. Anything still unsaved is lost."
4. **A refused restart logs the user out with no word of why.** The order
   stays (an optional route cannot be cheaply proved served beforehand);
   the daemon now counts `session/power_requests_total` and
   `session/power_failures_total`. A message on the greeter after such a
   failure is a follow-up: the panel that asked has been relaunched by
   then, so only the daemon could carry it (a `SessionStatus` field).
5. **`plan` and `options` were computed twice**, with an unreachable
   `INTERNAL`; `plan` now returns the platform's options with the decision.
6. **The runtime took a closed channel as success for every verb.** Only
   for Restart and Power Off (the device going down); for Lock and Log Out
   it is the daemon gone, now a refusal.

Answered in comments: `SessionVerb::forced` on `Lock` is an identity (the
menu never offers it); `INTERNAL` for a caller's bad arguments (no
invalid-argument value in `AccountError`); the scenarios' click positions
(the formula, beside each).

Added after review, by the operator's choice: **Restart and Shut Down ask
first** (§3.1), with a scenario (`menu_restart_cancel`).

Not F7's: the runtime's `Task::local(...).detach()` per request, as every
neighbour in `shell.rs` does (`documentation/tech_debt.md`, "Detached
tasks").

## 10. FEMU QA (operator, 2026-11-24)

- A confirmed Restart and Shut Down work; so does forcing either past
  apps that refused to close (QA 1-3).
- The greeter shows Restart and Shut Down on the logged-out screens and
  not on the lock screen (QA 5).
- Deferred (operator): the store's update restart from a UEFI boot (QA 6),
  to be run with the next system-update work. Its logic is the hermetic
  `SYSTEM_UPDATE` cases and the store's notification test.

**Found, and fixed with it: the greeter's Continue was always enabled**
(a U5/U7 bug, not F7's). On the setup screen -- and equally on recovery
and an added account's first passphrase -- Continue looked enabled with a
passphrase the policy refused or two that differed; only `submit` checked.
Now one rule, `flow::can_continue` (a name or recovery key where the form
has one, and a passphrase the policy accepted, typed the same twice),
decides both whether Continue is enabled and whether Enter submits;
unit-tested per form. The greeter scenarios (`greeter_login`, `lock`,
`lock_crashes`, `logout`, `menu_lock`, `menu_logout`) pass.
