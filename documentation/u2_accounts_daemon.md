# U2 — `camellia_accounts`, the accounts daemon

Status: **done (2026-10-31)**. Epic U, ROADMAP_WM.md. Implements
`u1_accounts_design.md` §3-7 (keys, store, policy, lifecycle,
`camellia.accounts`) on U0's volume mechanics (`u0_encrypted_volumes_spike.md`
§3, §7). Acceptance (roadmap): two accounts, each sees only its files; a
wrong passphrase refuses to mount.

## 1. Goals and non-goals

Goals:
- `camellia_accounts`, a static session child serving `Greeter`, `Session`
  and `AccountManager`, and exposing the unlocked account's volume root as
  the `user_root` directory.
- Everything in U1 §3-6: the slots, Argon2id with its floor and re-wrap,
  the recovery key, the passphrase policy, throttling, create / login /
  lock / unlock / logout / change / recover / remove / roles, the start-up
  sweep.
- `accounts-ctl`, an eng developer tool (like `files-ctl`) that drives the
  three protocols and reads and writes files under `user_root`, so the
  daemon can be exercised on the device before the greeter (U5) and
  Settings pages (U7) exist.
- The `Volumes` capability moves from U0's probe to the daemon, which
  becomes its **only** holder.

Non-goals:
- **Switching the files service and `#elements` to the user volume.** It
  stays on `/data/users/default` until U4. Before U4 there is no user layer
  to start at login and stop at logout: apps and the files service run from
  boot, before anyone has logged in, and a user root that comes and goes
  under them would break them. U4 makes the per-user session that receives
  `user_root` at login (U0 §7.4). U1 §10's hand-off line moves to U4.
- The greeter, lock screen and idle timer (U5); Settings pages (U7); lock
  on suspend (U5).

## 2. Architecture

```
camellia_session
├── camellia_accounts (static)
│     uses   fuchsia.fs.startup.Volumes, directory volumes   (only holder)
│            storage data  (/data/accounts.json, attempts.json)
│            fuchsia.component.Realm (framework)
│     owns   collection crypt ── fxfs-crypt.cm (one, while an account is unlocked)
│     serves camellia.accounts.{Greeter, Session, AccountManager}
│     exposes directory user_root (the unlocked volume's root; empty otherwise)
└── camellia_accounts_ctl (static, namespace for `accounts-ctl`)
      uses Greeter, Session, AccountManager, directory user_root
```

Source map (`camellia_accounts/src/`), pure logic first:

| Module | Holds | Tested |
|---|---|---|
| `kdf.rs` | Argon2id parameters, the floor, derive | unit |
| `keys.rs` | MVK, slots (wrap / open with associated data), Fxfs key derivation | unit |
| `recovery.rs` | recovery key generation, encoding, parsing | unit |
| `policy.rs` | passphrase and display-name rules, blocklist | unit |
| `throttle.rs` | the wait table, attempts state | unit |
| `store.rs` | record types, load, atomic save | unit (temp dir) |
| `volume.rs` | crypt child, create / mount / lock / remove, sweep (U0 probe code, child mode only) | hermetic |
| `user_root.rs` | the `user_root` directory: forwards opens to the mounted root while one exists | hermetic |
| `accounts.rs` | the state machine and every operation | hermetic |
| `main.rs` | outgoing directory, FIDL request loops | hermetic |

Concurrency: one single-threaded executor. Operations that change state run
one at a time behind an async mutex (a second `Login` waits for the first);
watches and `GetAttempts` read without it. The KDF runs on a thread
(`fasync::unblock`) so the executor keeps answering watches during the
second it takes. The daemon never does I/O on a user volume from a thread
that serves its `Crypt`: crypt is a separate component (U0 §7.2).

## 3. Details settled here

- **Crates**: `argon2` 0.5 (vendored by this task, `default-features =
  false`, `alloc`; it brings `blake2`), `aes-gcm-siv`, `hkdf`, `sha2`,
  `unicode-normalization`, `serde_json`, `base64`, all already in the tree.
  Randomness: `zx::cprng_draw`.
- **Secrets in memory: `secret.rs`, not `zeroize`.** The tree's `zeroize`
  is a deliberate no-op fork (signatures only, empty bodies;
  `forks/zeroize/README.fuchsia`) and its group is visible to `//vendor/*`
  only, so code using it would compile and wipe nothing. `Secret<T>` wipes
  on drop with `ptr::write_volatile` and a compiler fence (what `zeroize`
  does upstream), for passphrases (the FIDL vectors are wrapped as they
  arrive), KEKs, the MVK, Fxfs keys and recovery keys. Argon2id gets memory
  the daemon owns (`hash_password_into_with_memory`), wiped after each
  derivation; argon2's own `zeroize` feature would be the no-op. This is
  defence in depth for the second a secret spends here: the long-lived
  volume keys live only in the crypt child, and its destruction is what
  drops them. Not wiped: copies inside the FIDL library's message buffers
  and the kernel's channel buffers, which the daemon cannot reach. The MVK
  lives only for the duration of an operation (U1 §6.2 step 7).
- **Structured config**: `kdf_memory_kib` (262144), `kdf_iterations` (3),
  `kdf_parallelism` (4). The hermetic test sets the floor (64 MiB, 3, 1)
  to keep its runtime down; it never goes below it, since the floor is code.
- **Blocklist**: compiled in (`include_str!`) from `data/blocklist.txt`:
  30,391 entries (434 KB), the entries of at least 12 characters (shorter
  ones are refused by length anyway) of SecLists' NCSC 100k and top-1M
  lists (MIT), NFC, lower-cased, sorted by code point and binary-searched.
  Source, filter and licence: `data/BLOCKLIST_SOURCE.txt`. Patterns (one
  unit of up to four characters repeated; runs along the alphabet, digits
  or a keyboard row, either way, wrapping) and the display name or any word
  of it (3+ characters) are rules in `policy.rs`.
- **Volume layout on create**: `files/`, `apps/`, `state/` (U0 §5), so U4
  can hand the root to the files service unchanged.
- **`user_root`**: a vfs directory node in the outgoing directory. While an
  account is `ACTIVE` or `LOCKED`, an open is forwarded to the volume's root
  on the client's channel; otherwise it fails with `UNAVAILABLE`. Logout
  shuts the volume down, which closes every connection made through it
  (U0 §5: `PEER_CLOSED` means logout).
- **The U0 probe** leaves the session (child, subpackage, base package):
  the daemon is the only holder of `Volumes`. Its source and hermetic CF
  test stay (the CF test does not use `Volumes`); the `//local` core shard
  that carries `Volumes` into session-manager stays where it is
  (`u0_volume_probe/meta/`), so `//local/BUILD.gn` is unchanged.
- **Attempts file damaged**: every account starts at the first wait (six
  failures) rather than at zero, so damaging the file cannot reset the
  counts, and no one is locked out for good.
- **Store damaged or of an unknown version**: the daemon serves nothing
  (`INTERNAL`) and never rewrites it, so a damaged store cannot become an
  empty one that `CreateFirstAccount` would accept.

## 4. `accounts-ctl`

Run with `ffx component explore <moniker> -l namespace --tools
fuchsia-pkg://fuchsia.com/camellia_accounts_ctl -c 'accounts-ctl ...'`
(`camellia_accounts_ctl/README.md`).

```
accounts-ctl list | state | attempts <account>
accounts-ctl create-first <name> <passphrase>
accounts-ctl create <name> admin|standard <passphrase> <admin passphrase>
accounts-ctl login <account> <passphrase> | unlock <passphrase> | lock | logout
accounts-ctl passwd <old> <new> | recover <account> <recovery key> <new>
accounts-ctl regen-recovery <passphrase> | rename <name>
accounts-ctl role <account> admin|standard <admin passphrase>
accounts-ctl remove <account> <admin passphrase> | check <name> <passphrase>
accounts-ctl ls [path] | put <path> <text> | cat <path>     (under user_root)
```

`<account>` is an id or a unique display name. Passphrases on the command
line are acceptable only because this is an eng tool reached through
`ffx component explore`; the greeter never has this path.

## 5. Performance

Login cost is the KDF: 256 MiB, measured in §7 on FEMU (the NUC figure
comes with H0a). Memory: one 256 MiB allocation per attempt, one at a time,
freed and zeroized after. No hot path is touched; the daemon is idle between
operations.

## 6. Security

- `Volumes` / `volumes`: daemon only. `Greeter`, `Session`,
  `AccountManager` and `user_root`: `accounts-ctl` only, until U4/U5/U7
  route them to their real holders. `#elements`, `#shell` and `#privileged`
  get nothing.
- Logs: account ids and statuses; never names, passphrases, recovery keys
  or keys.
- The daemon refuses volume names without the `camellia-user-` prefix.
- Everything in U1 §8 applies.

## 7. Tests

- Unit: per §2's table, plus the U1 §9 list (slots bound to their account
  and parameters, floor and re-wrap, recovery parsing, every policy rule,
  the throttle table, store round trip and unknown version refused).
- Hermetic (`camellia_accounts_tests`): the test serves a real Fxfs on a
  VMO-backed block device (`vmo_backed_block_server` + `fs_management`)
  and gives its `Volumes` and `volumes` to the daemon in a RealmBuilder
  realm, with `fxfs-crypt` in the package:
  - first account: create, its recovery key parses; `CreateFirstAccount`
    again is `BAD_STATE`;
  - login, write a file through `user_root`, logout: `user_root` refuses,
    the volume is locked;
  - wrong passphrase: `WRONG_CREDENTIAL`, the volume is never mounted, the
    failure count rises;
  - a second account (admin creates it): logs in and sees none of the
    first account's files, then the first logs in again and sees its file
    (the roadmap acceptance);
  - change passphrase: the old one fails, the new one works;
  - recover: the recovery key unlocks, the new passphrase works, the old
    recovery key no longer does;
  - remove: the record goes, the volume goes;
  - restart the daemon: accounts persist, the state is `LOGGED_OUT`, an
    orphan volume is swept.
- Device: `accounts-ctl` on FEMU through the session routing (§8), by
  hand. No golden scenario: it could not be repeated (accounts persist and
  the last admin cannot be removed); the device regression test is U8's.

## 8. Results (2026-10-31, FEMU)

- `camellia_accounts_unittests`: 29 cases. Argon2id (the floor, refusal
  of implausible parameters before any work, determinism and salting),
  slots (open with their key only; bound to account, kind, parameters and
  nonce; a new nonce per wrap; JSON round trip), Fxfs key separation,
  recovery keys (display, forgiving parse, refusals, the KEK), every
  passphrase rule (length after NFC, invalid input, the blocklist sorted
  and used, patterns, the display name), display names, the throttle table
  and "a reboot never shortens the wait", the store (round trip, unknown
  version and damage refused and left alone) and `secret.rs` (arrays,
  vectors with their truncated tail, strings, argon2 memory).
- `camellia_accounts_tests` (hermetic, real Fxfs on a 256 MiB VMO block
  device, the daemon at the KDF floor): 7 cases: as §7, plus "a failed
  volume is not a wrong passphrase and replaces nothing" (the volume
  removed behind the daemon's back: the right passphrase answers
  `VOLUME_FAILED`, a wrong one `WRONG_CREDENTIAL`, and a recovery that
  cannot mount replaces neither credential). Fxfs's own log shows the
  daemon creating `camellia-user-<id>` encrypted volumes and mounting them
  with its crypt child.
- Device (`accounts-ctl`, production config 256 MiB / 3 / 4): create the
  first account; a wrong passphrase is refused and counted; login, the
  layout is `apps files state`, write `files/anna.txt`; Anna creates Bob
  (standard); logout, and `user_root` refuses; Bob sees an empty
  `files/`, writes `bob.txt`; Anna logs in again and sees only `anna.txt`
  with its contents. After `ffx target reboot` both accounts are listed,
  the failure count is as left, and Anna's file reads back.
- **Login cost on FEMU**: Argon2id at 256 MiB, t = 3, p = 4 takes
  552-570 ms (four logins), and the mount adds 13-22 ms. Under U1's
  one-second budget on FEMU; the NUC figure comes with H0a.
- `run_all.py`: GREEN: build check, 37/37 unit and e2e packages (both
  accounts packages included), 35 golden scenarios. The accounts packages
  were rerun after the `Recover` reordering below: 7/7 and 29/29.

Findings:
- **The tree's `zeroize` wipes nothing** (§3), and its visibility list
  would have refused the dependency anyway. Camellia has its own
  `secret.rs`; any future crate's `zeroize` feature must be treated as
  absent.
- **`fx update-rustc-third-party` needs `--no-min-publish-age`** on this
  checkout, because of an existing dependency (`p256` → yanked
  `crypto-bigint`), not the new one (third_party_patches/README.md).
- **A static child with an unoffered `storage` use starts and never
  serves**: before the session offered `data`, the daemon blocked on
  `/data` and clients saw `NOT_FOUND`, while `ffx component route` of the
  protocol said success. The log names it ("cannot use storage data from
  parent ... because parent does not offer the capability").
- **`ffx component explore --tools` needs `-l namespace`** for the tool to
  see the component's `/svc`; `files-ctl`'s README had the same omission
  (fixed).
- A self-review found `Recover` saving the new credentials before
  mounting, so a failed mount would have replaced the recovery key without
  showing the new one; it now mounts first (and the hermetic case above
  pins it).
