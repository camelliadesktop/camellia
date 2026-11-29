# U6 — Per-user state

Status: **done (2026-11-01)**; results in §7. Epic U, ROADMAP_WM.md. Builds on U2
(the daemon exposes the unlocked volume as `user_root`; the volume's
shutdown closes every connection into it), U4 (the user layer; the shell
relaunches on an account change), U5 (the curtain; the greeter), S1 (the
volume's layout, `state/`). Acceptance (roadmap): two users, same app,
separate state, nothing personal left on the system volume.

Decisions (operator, 2026-11-01):

| Question | Decision |
|---|---|
| Which settings are machine-wide | **Display only**: `scale.factor`, `scale.content_mode`, `display.corner_radius`. Everything else is per-user |
| Who changes machine-wide settings | **Admins only**; a standard user sees those rows read-only |
| The greeter's look | **The machine theme**, logged out and locked alike: nothing of a user's preferences shows before login |
| Fonts a user installs | **Per-user**: on their volume, seen only by them |
| Today's `config.ron`, `theme.ron`, `library.ron` | **The machine baseline** every account starts from; no migration |

## 1. Goals and non-goals

Goals:
- Every piece of state the system layer keeps on behalf of a person moves
  to that person's volume: settings edits, theme, dock favourites and the
  app list's overrides, window positions, the active keyboard layout, the
  clock's preferences, installed fonts.
- The notification history is cleared when the account changes (today it
  is in memory and outlives a logout: the next user can read it).
- Settings have three layers: packaged defaults, the machine's overrides,
  the user's overrides. Display keys live only in the machine layer and
  only an admin changes them.

Non-goals: account management in Settings (U7); the logout audit test
(U8; U6 makes it pass, U8 proves it); per-user wallpapers beyond what the
theme already carries; roaming or syncing state.

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| App data and documents are already on the user's volume | U4, S1 (`user_app_data`, `user_documents`) | U6 is about system components only |
| `user_root` is the unlocked volume's root, `UNAVAILABLE` while logged out; opens are forwarded on the client's channel, so the volume's shutdown at logout closes them | `camellia_accounts/src/user_root.rs` | No connection into a volume outlives its session |
| **A routed directory is opened once per client and cached** (found in this task, §7) | device | A long-lived component cannot take a static directory route into whichever volume is unlocked: after the first logout its connection is dead. It asks for a fresh one at each login (`UserState`) |
| `Session` carries `Lock` and `Logout` | `accounts.fidl` | Components that only follow the account must not get it: a read-only `SessionObserver` |
| The settings store is two layers, deep-merged | `camellia_settings/src/store.rs` | It becomes three; the merge rule is unchanged |
| The shell relaunches on an account change (U4) | `shell.rs::relaunch_shell_fleet` | The panel, its applets, the dock and the launcher re-read on their own |
| The logout path calls `WindowManager.CloseApps` first (U4) | `accounts.rs::logout` | The WM saves window state before it replies: the last write lands before the volume locks |

## 3. Design

### 3.1 Where state lives

The volume (S1 layout) gains `state/system/<component>/`, one directory
per system consumer, created by the accounts daemon at every login before
the session is announced:

| Directory | Consumer | Contents |
|---|---|---|
| `state/system/settings/` | `camellia_settings` | `config.ron`, `theme.ron`, `library.ron` (the user's overrides) |
| `state/system/wm/` | `camellia_wm` | `window_states.json`, `keyboard_layout.ron` |
| `state/system/fonts/` | `camellia_font_server` | installed font files |
| `state/system/clock/` | the clock applet (through the WM and the panel) | `clock.prefs` |

Each consumer opens its directory through `camellia.accounts.UserState`
(`Open(server_end:fuchsia.io.Directory)`, `BAD_STATE` while nobody is logged
in). The daemon serves it once per consumer, under
`camellia.accounts.UserState.<name>`, and the session routes each name to its
consumer alone, renamed to the protocol's own: routing decides who reaches
which directory, as a `subdir` route would have. The consumer binds the
directory into its namespace at `/user_state` (`fdio::Namespace::bind`) at
each login and unbinds it at logout, so its file code is plain `std::fs`.
The call is synchronous with a deadline, because the reads that follow are
synchronous I/O on the same single thread. The system volume keeps the
machine layer (`/data/config.ron`, `theme.ron`, `library.ron` of
`camellia_settings`), the accounts records, and nothing else written on a
person's behalf.

### 3.2 Following the account

`camellia.accounts.SessionObserver` (new, read-only): `WatchState() ->
SessionStatus`, the same hanging get as `Session.WatchState`. Routed to
`camellia_settings`, `camellia_font_server`, `camellia_notifications` and
the Settings app. The WM keeps `Session` (it locks).

On every change of account (login, logout, a different account) each
consumer drops what it loaded and reloads from its directory, or from
nothing while logged out. A consumer never holds a file open between
operations; a write is the existing write-to-temporary-then-rename.

### 3.3 Settings: three layers

```
effective = defaults (packaged)  <  machine (/data)  <  user (state/system/settings)
```

- **Machine keys** (`scale.factor`, `scale.content_mode`,
  `display.corner_radius`) are taken from the machine layer only; a user
  document never supplies them (stripped on load and refused on `Set`).
- `ConfigManager.Set` splits the fragment: machine keys go to the machine
  layer and need an admin (`SetError.NOT_ADMIN` otherwise); the rest go to
  the user layer and need an active session (`SetError.NOT_LOGGED_IN`).
  `Reset` resets the user layer. New `ConfigManager.SetMachine` writes any
  key to the machine layer (admin, or nobody logged in: `settings-ctl
  --machine`, the operator's tool).
- **Theme**: the user's `theme.ron` replaces the machine's whole when it
  exists (a theme state is one choice, not a mergeable map); a user with
  none starts from the machine's. **Library**: three layers like the config.
- **The greeter's view**: the service also serves `Theme` under the
  capability name `camellia.settings.MachineTheme`, computed from the
  machine layer only, and the WM offers it to `#greeter` as
  `camellia.settings.Theme`. The greeter never sees a user's theme.
- **Read-only rows**: the Settings app reads the role from
  `SessionObserver` and shows the machine keys disabled, with "Only an
  administrator can change this", for a standard user. The service's
  check is the authority; the app's is a courtesy.

### 3.4 The window manager

`window_states.json` and `keyboard_layout.ron` move to `state/system/wm`.
On `AccountChanged` the WM saves the outgoing account's state, then loads
the incoming one's (or starts empty while logged out). `CloseApps`
flushes the store synchronously before it replies, so logout's last write
reaches the volume before it locks.

### 3.5 Fonts, notifications, clock

- **Font server**: the curated collection as today; the *user set* is read
  from `state/system/fonts` and replaced on an account change.
  `camellia.fonts.Manager` installs into it (`NOT_LOGGED_IN` while nobody
  is). Clients started afterwards see the new set; the shell relaunches on
  the change (U4), and apps do not survive a logout.
- **Notifications**: the store (active and history) is emptied on an
  account change.
- **Clock applet**: `clock.prefs` from `state/system/clock`, offered
  through the WM and the panel (the applet relaunches with the shell).

### 3.6 Routing

```
#camellia_accounts --UserState.settings--> #camellia_settings      (as UserState)
                   --UserState.fonts-----> #camellia_font_server   (as UserState)
                   --UserState.wm--------> #camellia_wm            (as UserState)
                   --UserState.clock-----> #camellia_wm -> #shell -> panel -> #applets (as UserState)
                   --SessionObserver--> settings, font server, notifications, #camellia_wm -> #privileged
#camellia_settings --camellia.settings.MachineTheme--> #camellia_wm -> #greeter (as Theme)
```

Every offer from the daemon to the system layer is **weak**: the daemon
reaches the WM (`CloseApps`), which reads settings, so a strong offer is a
dependency cycle. Every `use` of them is optional: a test realm without
accounts serves the machine's settings and keeps one notification history,
as before U6. The WM and the font server no longer use `data` storage; the
clock's `data` chain through the WM and the panel is gone.

## 4. Performance

A login adds a few small reads per consumer and four `mkdir`s; a logout a
flush in the WM. Nothing on a frame path changes.

## 5. Security

- A person's preferences, window positions, fonts and clock settings are
  encrypted with their volume and unreadable without their passphrase.
- No consumer can reach another's directory or the user's files: each gets
  its own `subdir`.
- `SessionObserver` cannot lock, log out or try a passphrase.
- Display settings change only with an admin logged in; the service
  enforces it.
- The notification history no longer survives a logout.

## 6. Tests

- Unit (settings store): the three-layer merge; machine keys stripped from
  a user document; fragment splitting; `NOT_ADMIN` / `NOT_LOGGED_IN`.
- Hermetic (accounts): the `state/system/*` directories exist after login;
  `SessionObserver` follows login and logout.
- T3 `per_user_state`: as the harness's account set the dock to the left
  and move a window; log in a second account: dock at the default, the
  window's position not remembered; set its theme to light; back in the
  first account: dock left, the window where it was, theme dark.
- T3 `machine_settings`: a standard account's attempt to change the scale
  is refused; the harness's admin account's succeeds.
- The system volume: after the scenarios, `camellia_settings`' and the
  WM's system `data` hold no file written during them (checked with
  `ffx component storage list`).

## 7. Results

Shipped: `SessionObserver` and `UserState` (`camellia.accounts`); the daemon
makes `state/system/{settings,wm,fonts,clock}` at every login; the settings
store's three layers (`store.rs`: `load_user`, `write`, `reset_scoped`,
machine keys split off a fragment and stripped from a user document) and the
service's per-account documents, scoped writes and `MachineTheme`; the
shared machine-key list (`camellia_settings/src/machine_keys.rs`, included by
the Settings application); `SetError.NOT_ADMIN`; the WM's per-account window
store and keyboard layout (`user_state.rs`, `switch_user_state`,
`flush_window_store`); the font server's per-account installed set
(`switch_user`); the notification store's `forget_account`; the clock's
preferences; read-only display rows in Settings for a standard account;
`accounts-ctl rm`.

On FEMU, two accounts (the harness's admin and a standard one):

- A layout gap set by the admin stays the admin's: logged out and in the
  standard account the default shows; the admin's comes back on each of
  three later logins, the standard account's own on each of its. The
  standard account's scale change is refused (`NOT_ADMIN`).
- Hello moved by the admin to (325, 283) reopens there for the admin and at
  the default (50, 99) for the other account.
- A font installed as the admin (`state/system/fonts/Lobster-Regular.ttf` on
  the admin's volume) is listed for the admin only.
- A notification posted as the admin is in the admin's history and not in
  the other account's.
- The clock's format, cycled, is written to `state/system/clock/clock.prefs`.
- Settings > Display shows the display rows read-only, with "Only an
  administrator can change this.", to the standard account.
- After all of it, the session's system storage holds only the accounts
  daemon's `accounts.json` and `attempts.json`: nothing written on a
  person's behalf.

Found and fixed:

1. **A routed directory is cached for the client's lifetime.** The first
   design routed `user_root` with a `subdir` to each consumer. The first
   login worked; after the first logout every read and write failed
   ("Broken pipe"): the component's namespace kept the connection opened at
   first use, into a volume that had since shut down. One-shot tools
   (`accounts-ctl`) never saw it -- each run is a new component. Hence
   `UserState`: a fresh open per login, under one capability name per
   consumer so routing still isolates them.
2. **A pipelined open deadlocked the settings service.** The first
   `bind_user_state` sent `UserState.Open` from a spawned task and then read
   the files synchronously on the same (only) thread: the task never ran, so
   the open was never sent. The call is synchronous now, with a deadline.
3. **`()` is not an empty RON struct.** It parses as unit, so an account's
   empty document -- and the emitter's own output for one -- failed to load.
   The parser treats unit as the empty document (a test round-trips it).
4. **The daemon's offers to settings closed a cycle** (daemon -> settings ->
   WM -> daemon); they are weak, as U5's offer to the WM was.
5. **A write pending at an account change could land in the next account's
   directory.** Settings' writes carry the account epoch and are dropped if
   it has moved; the WM joins its window-store writer before it rebinds,
   and `CloseApps` (logout's first step) flushes it so the last positions
   reach the volume before it locks.

6. **The U4 `logout` scenario expected the wallpaper after logout.** Its
   `config` (the wallpaper surface) is now the harness account's own; logged
   out, the machine's configuration (which has none) applies, so the WM
   correctly stops it. The check moved to after logging in again.

7. **The user layer was never started at login** (a U4 gap). It was
   created `Lazy` and stayed unresolved until the first app launch, so after
   a login that launched nothing its children (the files service,
   `files-ctl`) did not exist as instances. `open_with` passed only because
   an earlier scenario always happened to launch an app; U6's new scenario
   order exposed it. The daemon now starts the layer right after creating it
   (`Controller.Start`); its children stay lazy.

The golden harness: at borrow time (and before each scale-matrix variant)
it removes its account's per-user files and logs it in again, so every run
starts from the machine's settings (its pins) and no remembered position;
window positions are cleared through `accounts-ctl rm`; new steps `launch`,
`settings` (`set`, `refused`, `show`) and `accounts` = `second` /
`harness` / `remove-second`, and the window key `placed = [mark, dx, dy]`.
T3 `per_user_state` and `machine_settings` (a second account created and
removed by each); a fake accounts daemon in the font server's integration
realm.

Tests: settings store unit tests (three layers, machine keys stripped and
split, refused writes change nothing, scoped reset, corrupt and empty user
documents), scoped write-behind, the window store's `close` flush, the
notification store's `forget_account`, every machine key a Settings row.
run_all GREEN on a fresh emulator: 40 packages, 42 scenarios.

Follow-ups: U8 proves no handle into the volume survives logout (U6 makes
it so for the system layer by construction); a per-user wallpaper beyond the
theme; the Settings app's accounts pages (U7).
