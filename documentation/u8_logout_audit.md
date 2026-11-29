# U8 — Logout audit

Status: **done (2026-11-01)**; results in §4. Epic U, ROADMAP_WM.md. Builds on U2
(the volume is locked at logout), U4 (the user layer is destroyed first),
U6 (system components hold per-user state; `UserState`). Acceptance
(roadmap): no handle into the user volume survives logout; the volume
reports locked; in `run_all`.

Also closes DEBT8 (tech_debt.md): Settings' remove dialog gets a scenario.

## 1. What "nothing survives" means

Three places a person's data can outlive their logout:

1. **Connections into the volume** -- a directory or file handle opened
   through `user_root`, `UserState` or an app's storage. Fxfs closes every
   connection when the volume is shut down (`fuchsia.fs.Admin.Shutdown`), so
   the question is whether the shutdown happened and succeeded, and whether
   the volume is free to mount again (U4 found it once was not).
2. **The volume's binding** -- a volume left mounted keeps its keys in Fxfs.
   No Fxfs call reports "mounted"; the daemon knows (it holds the mount) and
   the proof is that the next login mounts it again.
3. **Memory in long-lived system components** (U6): the settings service's
   user layer, the WM's bound folder and window positions, the font server's
   installed set, the notification daemon's history. Each must drop it.

## 2. Design

- **The daemon publishes Inspect** (`root/session`): `volume_mounted` (0/1),
  `logouts_total`, `volume_shutdown_failures_total`. `Mounted::lock` reports
  whether `Admin.Shutdown` succeeded and the daemon counts failures.
- **Each U6 consumer publishes what it holds** (Inspect):
  `camellia_settings` `account/loaded` (0/1); `camellia_wm`
  `user_state/bound` (0/1); `camellia_font_server` `installed_files`
  (exists); `camellia_notifications` `store/active` and `store/history`.
- **The harness** reads any session child's Inspect (`value` gains
  `component = "<child>"`).

## 3. Tests

- Hermetic (accounts): `logout_closes_every_connection_into_the_volume` --
  log in; open the user root, two `UserState` directories and a file inside
  one (left open, mid-use); log out; every one of those connections is
  closed and nothing new opens; the same account logs in again (its volume
  mounts: nothing left it bound) and the file is there. Its contents are
  read back on the device (T3), not here (§4, DEBT9).
- T3 `logout_audit` (in `run_all`): as the harness's account, give every
  consumer something of the person's (a setting, a moved window, a
  notification showing); check each reports holding it; force a logout;
  check the daemon reports no volume mounted and no shutdown failure, and
  every consumer reports holding nothing (active and history alike); log in
  again, check the volume mounted and the setting is read back from it.
- T3 `remove_account` (DEBT8): add an account through `accounts-ctl`; in
  Settings > Accounts remove it through the dialog (a wrong admin
  passphrase first: refused, the dialog stays; then the right one); it is
  gone from the list and from `accounts-ctl list`.

## 4. Results

Shipped: the daemon's `root/session` (`volume_mounted`, `logouts_total`,
`volume_shutdown_failures_total`; `Mounted::lock` now reports whether the
shutdown succeeded, at all four lock sites); `account/loaded` (settings),
`user_state/bound` (WM), `store/active` and `store/history`
(notifications); `value` steps reading any session child (`component =`);
`accounts` steps `second-exists` / `second-absent`.

On FEMU, T3 `logout_audit` (21 steps): with a setting, a moved window and a
notification held, every gauge reports it; after a forced logout the daemon
reports no volume mounted and no failed shutdown, and settings, the WM, the
notification daemon and the font server report holding nothing; logging in
again mounts the volume, and the setting written before logout is read back
from it. T3 `remove_account` (DEBT8): a wrong admin passphrase in the
dialog removes nothing; the right one removes the account from the daemon.

Found: in the hermetic realm, reading a file's **contents** on a second
mount of the same volume fails -- Fxfs logs `Failed to load range
error=CANCELED` and the read returns `TIMED_OUT` -- even with the file
closed before logout and a 3 s pause before the login; listing works, and
reads within one mount work. On the device the same flow works (the audit
reads its setting back; U6's per-user settings did so throughout). It is
recorded as DEBT9 rather than worked around: the hermetic test asserts the
file is present, and the device test the contents.

**DEBT9 close-out (2026-11-28).** The cause was in Fxfs, not the test's
disk: `CANCELED` comes only from its key manager, a file key's unwrap
dropped because the object's keys were removed while it was in flight.
On F33 it no longer happens, and the hermetic test reads the contents back
again (`documentation/tech_debt.md`, DEBT9).
