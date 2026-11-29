# SEC1: what the window manager launches is the machine's setting

Status: **done** (2026-11-24). Found while designing F0
(`documentation/f0_applet_groundwork.md`); landed first, on its own.

## 1. The gap

Two settings name components the window manager launches with privilege:

| Key | Launched into | What it holds there |
|---|---|---|
| `shell_surface` (a list of URLs) | `#shell` | `camellia.window.WindowManager` (every window), `camellia.accounts.Session` (lock, log out, restart, power off; F7) |
| `greeter.url` | `#greeter` | `camellia.accounts.Greeter` (log in, recover, set passphrases), and every key typed behind the curtain |

U6 made settings three layers, `defaults < machine < user`, and only the
three display keys (`MACHINE_KEYS`) were the machine's alone. These two
were ordinary keys: **an account's own layer could replace them.** An
account that wrote `shell_surface` chose what ran with shell privilege; one
that wrote `greeter.url` chose what showed the login screen -- and the
greeter is never relaunched by an account change (U5), so a replacement
launched while that account was logged in would still be the login screen
after logout, reading the next account's passphrase.

**Reach.** Writing a setting takes `camellia.settings.ConfigManager`, held
by the Settings application (whose pages exclude both keys) and
`settings-ctl` (an eng tool, reached with `ffx component explore`). No app
holds it, so this was not exploitable from an app; it was a standard
account with `settings-ctl`, or a compromised Settings application, away.
It also made two documented guarantees false: E6's "only the trusted shell
list, admin-written" and F7's threat model, which relied on it.

## 2. The fix

`camellia_settings/src/machine_keys.rs` splits its list in two and adds the
second:

- `DISPLAY_KEYS` -- `scale.factor`, `scale.content_mode`,
  `display.corner_radius`: shown in Settings, read-only to a standard
  account (U6, unchanged);
- `PRIVILEGED_KEYS` -- `shell_surface`, `greeter`: never shown in Settings.

`MACHINE_KEYS`, their union, is what the store enforces, with U6's existing
rules and no new code path:

- a standard account's write naming either is refused whole (`NOT_ADMIN`);
- an admin's goes to the machine's layer, which every account sees;
- an account layer saved before this change is stripped of them as it
  loads (`Store::load_user` already drops machine keys), so nothing on an
  existing volume survives the upgrade;
- with nobody logged in, writes go to the machine's layer, as before.

## 3. Tests

- `camellia_settings` (`main.rs`, `privileged_keys`): with the shipped
  defaults and the real key list, a saved user layer naming another URL is
  stripped; a standard account's write is refused and changes nothing; an
  admin's lands in the machine's layer.
- `machine_keys.rs`: `MACHINE_KEYS` is exactly `DISPLAY_KEYS` then
  `PRIVILEGED_KEYS`.
- `camellia_settings_app` (`schema.rs`): every display key is a Settings
  row; no privileged key is.
- The golden harness is unaffected: its account is the first, so an admin,
  and its scenarios' `shell_surface` fragments now land in the machine's
  layer, which its teardown restores from `config/golden.ron` as before.
  `run_all.py` green.

## 4. Not covered

- A compromised **admin** account, or the machine's own tools, can still
  name any package: that is what an admin is. F0 narrows the panel's own
  applets further (static children: a setting names an applet, never a
  URL).
- Keybindings' `launch:<app id>` launches only by app id through the app
  host, as any launcher does: no privilege, not a machine key.
