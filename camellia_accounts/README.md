# camellia_accounts

The accounts daemon: local user accounts, each on its own encrypted Fxfs
volume, and the session state (logged out, active, locked). A static child
of the session; it is the session's only holder of
`fuchsia.fs.startup.Volumes`.

## What it does

- **Accounts.** Creates, logs in, locks, unlocks, recovers and removes
  accounts.
  - The first account is an administrator, and its recovery key is shown
    once.
  - An account an administrator creates starts with a temporary passphrase
    the user replaces at first login.
- **Encryption.**
  - Each account has a volume master key, wrapped by a key derived from the
    passphrase with Argon2id, and again by the recovery key.
  - A mounted volume's keys live only in its own `fxfs-crypt` child, never
    in the daemon. The daemon keeps no key between operations.
  - Secrets are wiped when dropped (`secret.rs`; the tree's `zeroize` is a
    deliberate no-op, so it is not used).
- **Rules.** The passphrase and name rules are checked here, wherever a
  passphrase is set, never only in a UI. Passphrases on a list of common
  ones are refused (`data/blocklist.txt`, from SecLists; its source and
  licence are in `data/BLOCKLIST_SOURCE.txt`). Failed attempts wait
  progressively longer.
- **The user layer.** At login it creates `user:session`
  (`camellia_user_session`) with the unlocked volume's root as a dynamic
  offer, and exposes that root as `user_root`. At logout it asks every app to
  close (`WindowManager.CloseApps`), destroys the user layer, then shuts the
  volume down.
- **Per-component user state.** Each system component that keeps something
  per user gets its own directory on the volume (`state/system/<name>/`),
  served as `camellia.accounts.UserState.<name>` and routed to that
  component alone. The names are listed in `src/volume.rs` (`SYSTEM_STATE`).
- **Power.** It is the session's only holder of
  `fuchsia.hardware.power.statecontrol.Admin` (`Session.Shutdown`: restart or
  power off, ending the session first) and of the power button, which it
  publishes with the session state.

## How it gets `Volumes`

The data container's `fuchsia.fs.startup.Volumes` and `volumes` directory
reach `core` only on eng builds. `meta/camellia_volumes.core_shard.cml`, which
Camellia's assembly override (`//local:camellia_standalone`) injects into
`core`, carries them to `session-manager`; a blessed patch to
`session_manager.cml` (`session-manager-volumes.patch`) offers them into the
session, and the session to this daemon alone. Without the shard no account
can be created or mounted.

## Protocols served

| Protocol | To |
|---|---|
| `Greeter` | the greeter (and `accounts-ctl`) |
| `Session` | the shell, the window manager, the greeter, the store |
| `AccountManager` | Settings (through the window manager) and `accounts-ctl` |
| `SessionObserver` | the window manager, settings, fonts, notifications, the clipboard, the store, the app host, Settings |
| `UserState.<name>` | one component each |

Apps get none of them. Operate it from the host with `accounts-ctl`
([camellia_accounts_ctl/README.md](../camellia_accounts_ctl/README.md)).

## Logout audit

Inspect publishes whether a user volume is mounted and how many volume
shutdowns failed (`session/volume_mounted`,
`volume_shutdown_failures_total`). The golden scenario `logout_audit`
checks that nothing of a user remains after logout.

## Tests

- `fx test camellia_accounts_unittests`.
- `fx test camellia_accounts_tests`: hermetic tests with real Fxfs volumes.
- The golden scenarios `greeter_login`, `lock_screen`, `accounts_page`,
  `remove_account` and `logout_audit`, on the device.

## Design

[documentation/u1_accounts_design.md](../documentation/u1_accounts_design.md)
(keys, store, passphrase rules, the state machine),
[u2_accounts_daemon.md](../documentation/u2_accounts_daemon.md),
[u4_user_layer.md](../documentation/u4_user_layer.md),
[u6_per_user_state.md](../documentation/u6_per_user_state.md),
[u8_logout_audit.md](../documentation/u8_logout_audit.md).
