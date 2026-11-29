# U1 — Design: accounts, keys, lifecycle, `camellia.accounts`

Status: **draft for review (2026-10-31)**. Epic U, ROADMAP_WM.md. Depends
on U0 (`u0_encrypted_volumes_spike.md`): per-user Fxfs volumes from the
session work, crypt runs as a child component, a wrong key is
indistinguishable from corruption. Implemented by U2 (the daemon), U4 (the
user layer), U5 (greeter, lock screen), U7 (Settings), U8 (logout audit).
Acceptance: this document reviewed; `fidl/camellia.accounts` compiles.

Decisions taken with the operator (2026-10-31):

| Question | Decision |
|---|---|
| Forgotten passphrase | A **recovery key** per account, shown once at creation |
| Roles | **Admin** and **standard**; the first account is an admin |
| Passphrase policy | **At least 12 characters** plus a blocklist; no composition rules |
| Greeter | Shows the **user list** (display names) |
| KDF cost | Argon2id **256 MiB**, configurable per build, with a floor in code |
| Idle auto-lock | **5 minutes** by default (Settings changes it; U5) |
| Auto-login | **Never** |

Standing decisions (ROADMAP_WM.md): one unlocked user at a time; per-user
Fxfs encrypted volumes; password-only on every device for the initial
release, with TPM binding (U3) added later by re-wrapping.

## 1. Goals and non-goals

Goals:
- A key hierarchy where the passphrase never encrypts data directly, so
  changing it, raising the KDF cost or adding a TPM factor re-wraps one key.
- An account store on the system volume that is safe to read: nothing in it
  helps an attacker except by guessing a passphrase at full Argon2id cost.
- A lifecycle (create, login, lock, unlock, logout, change passphrase,
  recover, remove) with a defined state machine and crash behaviour.
- `camellia.accounts`: the protocols and who gets each.
- A threat model that says plainly what is and is not defended.

Non-goals: the daemon (U2), the session split (U4), the greeter and lock
screen UI (U5), per-user state (U6), Settings pages (U7), the TPM (U3),
online accounts, guest accounts, fast user switching, quotas, avatars
(a follow-on field in `AccountInfo`).

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| On x64, fshost's `data` volume uses the **null** crypt policy: its keybag is not sealed to hardware | `src/storage/fshost/src/crypt/fxfs.rs` | Anyone with the disk reads the system volume. The account store must hold no usable secret |
| Fxfs `Crypt` takes 32-byte AES-256 wrapping keys, separate **data** and **metadata** keys, and calls `UnwrapKey` for as long as the volume is mounted | U0 §2.1, §2.4 | The crypt child holds the volume's keys while it is mounted, and nothing else needs to |
| A wrong wrapping key mounts as `INTERNAL`, like corruption | U0 §7.3 | The daemon checks the passphrase itself, before mounting |
| Fxfs logs volume names | U0 §7.3 | Volumes are named by opaque id |
| A `data` reformat removes every non-blob volume | U0 §2.3 | Factory reset crypto-shreds every account (wanted); losing the system volume loses all users (recorded in §8) |
| A volume whose last connection closes without unmount shuts itself down | U0 §7.3 | A crashed daemon locks the user's volume |
| Fxfs is copy-on-write | Fxfs | An overwritten file's old contents may survive in free blocks (§8) |
| In the tree: `aes-gcm-siv` 0.12, `hkdf`, `sha2`, `unicode-normalization`, `serde_json`. **Not** in the tree: `argon2` | `third_party/rust_crates` | U2 vendors `argon2` (one `update-rustc-third-party` run) |
| The tree's `zeroize` is a deliberate **no-op** fork (empty bodies), visible to `//vendor/*` only | `forks/zeroize/README.fuchsia`, `visibility.gni` | Camellia wipes its own secrets with volatile writes (`camellia_accounts/src/secret.rs`); "wiped" below means that |

## 3. Key hierarchy

```
passphrase (NFC) ──Argon2id(salt, m, t, p)──► KEK_p ─┐
recovery key (160 bits) ──HKDF-SHA256(salt)──► KEK_r ─┤ each wraps, AES-256-GCM-SIV
                                                      ▼
                            volume master key (MVK, 256 random bits)
                                       │ HKDF-SHA256
                     ┌─────────────────┴──────────────────┐
         info "camellia.accounts/v1/fxfs-data"   info "camellia.accounts/v1/fxfs-metadata"
                     ▼                                    ▼
          Fxfs data wrapping key (id 1)       Fxfs metadata wrapping key (id 2)
```

- **MVK**: 32 bytes from `zx::cprng_draw`, made once at account creation,
  never stored unwrapped and never changed (rotating it would mean
  re-encrypting the volume, which Fxfs does not offer today).
- **Slots**: the MVK is stored wrapped once per credential, as LUKS
  keyslots. Two slots in the initial release: `passphrase` and `recovery`.
  U3 adds TPM binding by changing how `KEK_p` is made (a sealed secret
  combined with the Argon2id output) and re-wrapping, nothing more.
- **Wrap**: AES-256-GCM-SIV (nonce-misuse resistant), a random 96-bit nonce
  per wrap, and associated data binding the slot to its account and its own
  parameters: `"camellia.accounts/v1" || account id || slot kind ||
  canonical KDF parameters`. A slot copied to another account, or with its
  parameters edited, fails to open.
- **Verifier**: the AEAD tag is the passphrase check. Opening the slot
  succeeds or fails before any volume is touched, so "wrong passphrase"
  and "volume failed" are different answers (`WRONG_CREDENTIAL` vs
  `VOLUME_FAILED`). No separate hash of the passphrase is stored.
- **Fxfs keys**: HKDF from the MVK with one `info` per purpose, as U0's
  probe did from its seed (U0 §3) and the deleted `storage_manager` did.

### 3.1 Argon2id parameters

| | Default | Floor (in code) |
|---|---|---|
| Memory `m` | 256 MiB | 64 MiB |
| Iterations `t` | 3 | 3 |
| Lanes `p` | 4 | 1 |
| Salt | 32 random bytes per slot, new on every re-wrap | |
| Output | 32 bytes | |

The floor is RFC 9106's second recommended setting. The defaults are
`camellia_accounts`' **structured config** (`kdf_memory_kib`,
`kdf_iterations`, `kdf_parallelism`), so a product changes them in its
assembly; values below the floor are raised to it and logged. They are
not a Settings item: the cost is a property of the device, not a user
preference.

Each slot stores the parameters it was made with (`version` plus `m`, `t`,
`p`, salt). At every successful login, if the slot's parameters differ from
the configured ones, the daemon re-wraps the MVK with the new parameters
while it holds the passphrase. Raising the cost therefore reaches every
account at its next login, with no reformat. U2 measures the login time on
FEMU and the NUC and records it here; the budget is under one second on the
NUC (U0 measured the mount itself at under 10 ms).

One KDF runs at a time, on a dedicated thread: 256 MiB per attempt bounds
the memory an attacker at the greeter can make the daemon allocate, and the
greeter is serialized anyway. The KDF's working memory is the daemon's own and is wiped when freed.

### 3.2 Recovery key

160 random bits, shown as 32 Crockford base32 characters in eight groups of
four (`7K2M-...`). Input ignores case, spaces and dashes, and reads I, L and
O as 1, 1 and 0. A key with 160 bits of entropy needs no slow KDF: `KEK_r =
HKDF-SHA256(ikm = key, salt = 32 random bytes, info =
"camellia.accounts/v1/recovery")`, as BitLocker does for its recovery
password.

- Shown **once**, at account creation (and on regeneration). U7: for an
  account an admin adds, "creation" is its first login -- `Create` returns no
  key, and `Greeter.SetFirstPassphrase` makes and returns it when the person
  replaces the admin's temporary passphrase. It is never
  stored readable; the UI asks the user to write it down or print it.
- `Recover` unlocks with it, sets a new passphrase, and **replaces** the
  recovery key (it has just been typed, so it may have been seen) and
  returns the new one to show. It does **not** log in (U5 §3.2: the curtain
  would drop before the new key was shown); the greeter logs in with the
  new passphrase afterwards.
- `RegenerateRecoveryKey` needs the current passphrase.
- An admin cannot recover another user's account. Without that user's
  passphrase or recovery key, an admin can only **remove** it. The UI says
  this at account creation. (Admin escrow was considered and rejected:
  admins could then read every user's data.)

## 4. The account store

`camellia_accounts`' own `data` storage on the system volume:

```
/data/accounts.json     the records (below), written atomically
/data/attempts.json     failure counters, written atomically, separately
```

Atomic write: write `<name>.tmp`, `sync`, rename over the name. A separate
attempts file keeps the frequent counter writes away from the key records.

Record (format version 1):

```json
{
  "version": 1,
  "accounts": [{
    "id": "3f1c...e9",
    "display_name": "Pavlos",
    "role": "admin",
    "slots": [
      { "kind": "passphrase",
        "kdf": { "alg": "argon2id", "v": 19, "m_kib": 262144, "t": 3, "p": 4, "salt": "<b64>" },
        "nonce": "<b64>", "wrapped": "<b64>" },
      { "kind": "recovery",
        "kdf": { "alg": "hkdf-sha256", "salt": "<b64>" },
        "nonce": "<b64>", "wrapped": "<b64>" }
    ]
  }]
}
```

- **Readable by design**: ids, display names, roles, salts and
  parameters; creation order is the list order. The greeter's user list needs the names; the rest is
  public in every disk-encryption scheme.
- **Not integrity-protected** against someone who can write the disk: they
  could change a role. That attacker can also replace the system image
  (no verified boot yet), so a MAC here would buy nothing; §8 records it.
- An unknown `version` refuses to load (the daemon logs it and the greeter
  shows an error) rather than guessing. A parse failure never rewrites the
  file.
- Volume names: `camellia-user-<id>`. The daemon only ever creates, mounts
  or removes names with that prefix (U0's guard), so it can never address
  `data`, `blob` or `unencrypted`.

## 5. Passphrase policy

Checked by the daemon wherever a passphrase is set (create, change,
recover), and offered to the UI for live feedback (`CheckPassphrase`).

- NFC-normalized, then: at least **12 Unicode scalar values**
  (`PASSPHRASE_TOO_SHORT`); at most 1024 UTF-8 bytes and valid UTF-8
  (`PASSPHRASE_INVALID`). Spaces and any script are allowed; no rules about
  character classes (NIST SP 800-63B).
- **Guessable** (`PASSPHRASE_GUESSABLE`), compared case-insensitively:
  in a bundled blocklist of common and breached passwords (U2 picks the
  list and checks its licence; a 100k-entry list is about 1 MB); one
  repeated character; a run of a keyboard or alphabet sequence; contains the
  display name (when it is 3 or more characters).
- The passphrase is not checked against the old one, and never expires
  (NIST: forced rotation lowers strength).
- Display names: NFC, 1 to 128 bytes, no control characters
  (`INVALID_NAME`). Not unique; the id is.

## 6. Lifecycle

### 6.1 States

```
            CreateFirstAccount / Login / Recover
 LOGGED_OUT ────────────────────────────────────► ACTIVE ◄──── Unlock ────┐
     ▲                                              │                     │
     │            Logout (from ACTIVE or LOCKED)    │ Lock, idle, suspend │
     └──────────────────────────────────────────────┴─────────► LOCKED ───┘
```

One account is unlocked at a time; the daemon's **current account** is that
one, and `AccountManager` acts as it.

### 6.2 Login (and Unlock, Recover)

1. `LOGGED_OUT` (Login, Recover) or `LOCKED` (Unlock), else `BAD_STATE`.
2. Throttle check (§6.5): `THROTTLED` if the delay has not passed.
3. **Increment and persist the failure counter before trying.** A
   power cut during the attempt then cannot buy a free guess.
4. NFC; KDF on the KDF thread; open the slot. Failure: `WRONG_CREDENTIAL`
   (the counter stays incremented). Success: reset the counter.
5. Re-wrap if the slot's parameters are not the configured ones (§3.1).
6. Unlock only: wipe and return to `ACTIVE`; the volume is already
   mounted.
7. Derive the two Fxfs keys, start a crypt child in the `crypt` collection
   and give them to it, then **wipe the MVK, KEK and passphrase**. The
   daemon holds no key material while a session runs; only the crypt child
   does (U0 §2.4).
8. `Volume.Mount(camellia-user-<id>)` with the crypt. Failure:
   `VOLUME_FAILED` (logged with the id and the status), crypt child
   destroyed.
9. Hand the volume's root to the user layer (U0 §5 contract; U4), go
   `ACTIVE`.

`Unlock`, `ChangePassphrase` and `RegenerateRecoveryKey` re-derive the MVK
from the passphrase each time, because the daemon keeps none.

### 6.3 Lock

`Session.Lock`, the idle timer (5 minutes by default, U5) and suspend all go
to `LOCKED`. The lock screen (U5) takes the keyboard grab and parks every
window. The volume stays mounted and the crypt child keeps its keys: the
standard desktop trade-off (§8).

### 6.4 Logout

From `ACTIVE` or `LOCKED`: destroy the user layer (U4: every app component,
then the per-user session); `fuchsia.fs.Admin.Shutdown` on the volume;
destroy the crypt child (its keys die with its process); `LOGGED_OUT`.
`Logout` replies when the volume is locked. U8 audits that no handle into
the volume survives.

If the daemon crashes, the volume shuts itself down when its last
connection closes (U0 §7.3) and the user layer sees `PEER_CLOSED`; the
session treats that as a logout and shows the greeter when the daemon
restarts in `LOGGED_OUT`.

### 6.5 Throttling

Per account, one counter shared by passphrase and recovery-key attempts,
persisted in `attempts.json`:

| Failures since the last success | Wait before the next attempt |
|---|---|
| 1 to 5 | none |
| 6 | 30 s |
| each further failure | doubled, at most 1 hour |

The wait runs on the monotonic clock from the last failure. After a reboot
the full wait for the current count starts again, so rebooting never
shortens it, and no wall clock (unknown at boot on a device with no network)
is trusted. Accounts are never wiped or disabled for failures. Admin
re-confirmations (`admin_passphrase`) count against the admin's own
counter. This defends the greeter; an attacker with the disk is slowed only
by Argon2id (§8).

### 6.6 Create, remove, roles

- **First boot**: with no accounts, the greeter offers
  `CreateFirstAccount`, which makes an **admin** and returns its recovery
  key. It fails with `BAD_STATE` once any account exists, so it is not a
  back door. Until U5's greeter exists, `accounts-ctl` (an eng developer
  tool, like `files-ctl`) drives it.
- **Create** (admin): the new account's MVK, slots and volume; the record
  is written **after** the volume is created, so a crash leaves at most an
  orphan volume, which the start-up sweep removes.
- **Remove** (admin; not the current account, not the last admin): delete
  the record first (the wrapped keys are gone, so the volume is ciphertext
  to everyone, a crypto-shred), then `Volumes.Remove`. A crash between the
  two leaves an orphan volume for the sweep.
- **Start-up sweep**: `camellia-user-*` volumes with no record are removed
  (logged by id). A record whose volume is missing is kept and answers
  `VOLUME_FAILED`; it is never deleted automatically.
- **SetRole** (admin): never leaves zero admins.
- Every admin operation re-confirms with the admin's passphrase, as
  `sudo` does; a running session alone is not enough.

## 7. `camellia.accounts`

`fidl/camellia.accounts/accounts.fidl`. Secrets are `vector<uint8>`, not
`string`, so each end can wipe its buffer.

| Protocol | Holder (routing) | Methods |
|---|---|---|
| `Greeter` | the greeter / lock screen (U5), `accounts-ctl` (eng) | `WatchAccounts`, `CreateFirstAccount`, `Login`, `Unlock`, `Recover`, `GetAttempts`, `CheckPassphrase` |
| `Session` | the shell (panel user menu, the WM's lock hotkey and idle timer), the greeter | `WatchState`, `Lock`, `Logout` |
| `AccountManager` | Settings (`#privileged`) only | `Create`, `Remove`, `SetRole`, `SetDisplayName`, `ChangePassphrase`, `RegenerateRecoveryKey`, `CheckPassphrase` |

Apps get **none**. The roadmap's unprivileged `Account` protocol is left
out until an app needs something from it (a capability no client needs is
not routed); the display name in the panel comes from `Session`.

`camellia_accounts` (U2) is a static session child. It uses
`fuchsia.fs.startup.Volumes` and the `volumes` directory (the U0 routing,
now for the daemon and **nothing else**: it is a TCB capability, U0 §2.2),
its own `data` storage, and `fuchsia.component.Realm` for the `crypt`
collection (`fxfs-crypt` as a subpackage).

## 8. Threat model

| Adversary | Defended | How, or why not |
|---|---|---|
| An app | Yes | Routing: no `camellia.accounts`, no `Volumes`, no other user's volume; its storage is on the current user's volume only (U6) |
| Another local user, at the UI | Yes | Cryptographic isolation: only one volume is unlocked, and theirs is locked; an admin can remove an account but not read it |
| A guesser at the greeter | Yes | §6.5 throttling, persisted, counted before the attempt |
| A thief with the **powered-off** disk | By the passphrase | Offline guessing at 256 MiB Argon2id per guess, of a 12+ character, blocklisted passphrase. No hardware binding until U3; the UI says so. Display names and roles are readable |
| A thief with the **locked, running** machine | Partly | The lock screen stops input; keys are in the crypt child's memory, so cold-boot and DMA attacks are out of scope (standard for desktops) |
| An old passphrase after a change | No | Fxfs is copy-on-write and the system volume is unencrypted on x64: the old slot may survive in free blocks, and the old passphrase may still open it from a disk image. The MVK cannot be rotated without re-encrypting. After a known leak, the remedy is a new account and moving the files |
| Someone who can **write** the disk (evil maid) | No | No verified boot yet: they can replace the system and capture the next passphrase. Record integrity (roles) is out of scope for the same reason |
| Eng builds | No | `ffx`, SSH and `explore` reach everything; eng builds are developer devices |
| Factory reset / `data` reformat | (wanted) | Every user volume is removed: a crypto-shred. Losing the system volume loses every account, and the UI's reset warning says so |

Logging: account ids only; never display names, passphrases, recovery keys,
KDF outputs or keys. Fxfs logs volume names, which are ids.

Open for production (`user` builds): the `Volumes` route exists only through
the eng test-realm root shard (U0 §6.3); recorded for H-ship.

## 9. Testing (U2 onward)

- Unit: slot wrap/open, and failure when the slot is moved to another id,
  or its parameters or nonce are edited; KDF parameter floor and re-wrap on
  change; recovery key encode/decode (groups, case, I/L/O); every policy
  rule; the throttle table, and that a reboot never shortens a wait; store
  parse, unknown version refused, atomic write.
- Hermetic: the daemon against a real Fxfs in a test realm (U2 decides how):
  create, login, wrong passphrase (`WRONG_CREDENTIAL`, volume untouched),
  change passphrase then the old one fails, recover, remove (record first),
  orphan sweep, two accounts each see only their own files.
- Device: `accounts-ctl` by hand (U2 §8). A golden scenario cannot be
  repeated (accounts persist across runs and the last admin cannot be
  removed), so the device regression test is U8's logout audit in
  `run_all`.

## 10. Hand-offs

- **U2**: vendor `argon2`; implement §3-6; `accounts-ctl`. Done:
  `u2_accounts_daemon.md`.
- **U4** (moved from U2): replace S1's
  `/data/users/default` with the unlocked account's volume (no devices hold
  data there, so no migration).
- **U4**: the user layer receives the root by dynamic offer (U0 §7.4);
  logout ordering §6.4.
- **U5**: greeter (user list, `CreateFirstAccount`, recovery flow, the
  throttle countdown), lock screen, idle timer (5 min), lock on suspend.
- **U7**: Settings pages over `AccountManager`; showing a recovery key.
- **U3**: a TPM factor in `KEK_p`; re-wrap at next login.
