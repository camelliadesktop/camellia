# U0 — Spike: per-user encrypted volumes from a session

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Platform services, Epic U, **U0**.
Timeboxed **spike**: the deliverable is answers plus a probe that proves them on
device, not a landed service. Feeds U1 (accounts design) and fixes the
**user-root contract** that Epic S (S0 onward) builds on. Runs alongside S0;
see §8 for what the two share.

Status: **done (2026-10-30)**.
- Phase 1 (FEMU): Q1, Q2, Q3 and Q5 are answered, and the full lifecycle is
  proven in both crypt modes (§7).
- Phase 2 (hermetic test): both CF questions are answered yes (§7.4).
- Q4 is **deferred** to U3: the initial release is password-only (§2.5).

## 1. Goals & Non-Goals

**Goals**

- Answer the roadmap's questions with evidence:
  - **Q1** Can a session component reach the data Fxfs's `fuchsia.fs.startup.Volumes`
    and `volumes` directory, and what does routing cost (blessed patches)?
  - **Q2** Does a sibling volume in the data container interfere with fshost?
  - **Q3** Crypt as a per-user child component or an in-process library?
  - **Q4** Does the NUC fTPM enumerate, and is there a TPM2 stack?
  - **Q5** Is FEMU's `data` on Fxfs?
- Prove on device: **create, write, lock, remount, read** an encrypted
  volume from the session; a **wrong key** refuses; contents **survive a
  reboot**; **remove** deletes.
- Fix the **user-root contract** (§5) so S0/S1 can start without U.
- Inventory what the deleted `src/identity` gives us (§4).

**Non-Goals**

- No password KDF (Argon2id is U1/U2), no account store, no FIDL
  (`camellia.accounts` is U1), no greeter, no session restructure (U4).
  The probe derives keys from a seed string with HKDF; it is not a login.
- No TPM sealing (U3). Q4 is answered by a survey of the tree only; the NUC
  observation moved to U3 with the password-only decision (§2.5).
- No production routing decision for `user` builds (§6.3 records the gap).

## 2. Findings from the tree (before device runs)

### 2.1 The platform pieces (all current, all in-tree)

| Piece | Where | Shape |
|---|---|---|
| `fuchsia.fs.startup.Volumes` | `src/storage/fidl/fuchsia.fs.startup/startup.fidl` | `Create(name, outgoing_directory, CreateOptions, MountOptions{crypt})`, `Remove(name)`, `GetInfo()` |
| `volumes` directory | exported by Fxfs | one entry per volume; each entry speaks `fuchsia.fs.startup.Volume`: `Mount(outgoing, MountOptions)`, `Check`, `SetLimit`/`GetLimit` (quota), `GetInfo` |
| Lock | `fuchsia.fs.Admin.Shutdown` on the mounted volume's exposed `svc` | per the `Volume.Mount` doc comment |
| Root of a mounted volume | `root` in its exposed directory | |
| `fuchsia.fxfs.Crypt` / `CryptManagement` | `src/storage/fxfs/fidl/fuchsia.fxfs/fxfs.fidl` (`@available(added=HEAD)`, fine in-tree) | wrapping keys are 16-byte ids + 32-byte AES-256 keys; separate **data** and **metadata** active keys |
| Crypt server | `src/storage/crypt/fxfs` | both a component (`fxfs-crypt.cm`, package `fxfs-crypt`) **and** a `rustc_library` (`fxfs_crypt::CryptService`: `new`, `add_wrapping_key(u128, Vec<u8>)`, `set_active_key`, `handle_request(Services)`), no visibility restriction |
| TPM | `src/devices/tpm/drivers/{tpm,tpm-lpc}`, `sdk/fidl/fuchsia.tpm`, `src/security/lib/tpm` (tpm2-tss bindings), `src/security/tools/tpm_tool` | see Q4 |

### 2.2 Q1 — routing, as far as the build shows

On `workbench_eng.x64` the assembled `root.cml` already offers
`fuchsia.fs.startup.Volumes` **and** the `volumes` directory from `#bootstrap`
(fshost, which takes them from its `#fxfs` child) **to `#core`**, both
`availability: optional`. They come from `src/sys/testing/meta/test_realm.root_shard.cml`,
an **eng-only** shard. `core` then offers them only to `#testing`.

Two hops are missing:

1. `core` → `#session-manager`: a core shard, added through the
   `//local:camellia_standalone` assembly override (`compiled_packages` →
   `core` → `shards`, as the `camellia_web_view` override already does).
2. `session-manager` → `#session`: `session_manager.cml` has a **fixed,
   hand-maintained offer list** and does not include either capability. This
   needs a blessed one-entry patch to
   `src/session/bin/session_manager/meta/session_manager.cml` (+ its `.golden`).

There is a tempting alternative that does **not** work for multi-user: the
`starnix-volume` dictionary already reaches `#session` with no patches,
carrying `fuchsia.fshost.StarnixVolumeProvider`. It is one **fixed-name**
volume, and fshost **recreates it on every mount** unless the product sets
`starnix_volume_name`. It does prove that a session client handing a `Crypt`
to an fshost-managed volume is a supported pattern, but not that per-user
volumes are possible.

**Privilege note.** `Volumes` + `volumes` let the holder create, remove and
attempt to mount **any** volume in the container, including `data`, `blob`
and `unencrypted`. `Remove` fails on a mounted volume and `data` is always
mounted, but this is still a TCB capability. It goes to **one** session child
(the U2 daemon; in the spike, the probe) and nothing else.

### 2.3 Q2 — sibling volumes and fshost (from the source)

`src/storage/fshost/src/environment/fxfs_container.rs::serve_data` builds a
set of **expected** volumes (`blob`, `data`, `unencrypted`) and reformats only
if one is **missing** or `data` fails to unlock. Extra volumes are ignored on
a normal boot. **But** `format_data` calls `remove_all_non_blob_volumes`, so
anything that reformats `data` destroys **every user volume**. That includes
factory reset, `fuchsia.fshost.Admin.ShredDataVolume`, a corrupt or missing
keybag, and a failed `data` unlock. U1's threat model has to record this:
system-volume loss is user-data loss. It is acceptable (crypto-shred on reset
is what we want), but must not be surprising.

Volumes share the container's space. `Volume.SetLimit` is the per-user quota
hook (a follow-on).

### 2.4 Q3 — crypt as child vs library

| | **Child** (`fxfs-crypt.cm` per user, in a `crypt` collection) | **Library** (`fxfs_crypt::CryptService` in the accounts daemon) |
|---|---|---|
| Key material | in a separate process; **destroying the child zeroes it by construction** | in the daemon's heap until we drop and zeroize it |
| Shutdown ordering | CF-managed (fxfs-crypt exposes `fuchsia.fxfs.CryptService` precisely so fshost's CF shutdown orders fxfs before crypt) | ours: must keep the crypt alive until `Admin.Shutdown` returns |
| Prior art | the deleted `storage_manager` did this (`cryptkeeper.rs`) | fshost does it for `data` |
| Cost | `Realm` + a collection + `fxfs-crypt` as a subpackage; one process per user | none |

Fxfs calls `Crypt.UnwrapKey` whenever it opens an object whose key is not
cached, so **the crypt must live as long as the mount**. Either way, the
owner of the crypt owns the volume's lifetime.

Leaning **child**: zeroize-on-logout falls out of component destruction
(SHELL_ARCHITECTURE.md §3i "keys zeroized"), and only one unlocked user at a
time means one extra process. The probe implements **both**
(`--crypt lib|child`), so the verdict is measured, not argued. The device
run settled it for **child** for a further reason: the library has a
deadlock trap (§7.2).

### 2.5 Q4 — TPM (survey; deferred with U3)

- The x64 board puts the generic `tpm` driver in bootfs. It binds to a
  `fuchsia.tpm` **IMPL** that someone else must provide.
- The only IMPL in-tree for x86 is `tpm-lpc` (ACPI `MSFT0101`, TIS/FIFO over
  LPC), documented for **swtpm under QEMU** and eng only.
- The NUC11's fTPM is **Intel PTT**. It also advertises `MSFT0101`, but PTT's
  interface is **CRB** (Command Response Buffer), not TIS FIFO. No CRB driver
  exists in the tree.
- A TSS exists: `//third_party/tpm2-tss` plus `src/security/lib/tpm`
  (`tpm-agent` over `fuchsia.tpm.Command`).

Hypothesis to check on the NUC: `/dev/class/tpm` is empty, or `tpm-lpc` binds
and fails its interface probe. If so, **U3 starts with a CRB IMPL driver**.
The TSS layer above it is reusable. FEMU can exercise the stack via swtpm +
`tpm-lpc` (`tpm_tool` README).

**Decision (2026-10-30): the initial release is password-only on every
device, the NUC included.** The NUC observation moves to U3.

- **What the fTPM would add:** anti-hammering, which makes even a short PIN
  safe, and binding to the machine, so a stolen disk is useless.
- **What we accept without it:** an attacker holding the disk can guess
  offline, and is slowed only by the Argon2id cost. The same model as LUKS
  with a passphrase.
- **Why that is adequate for a first release:** the TPM is not the weakest
  link today. Eng builds, SSH keys on the live USB image and no verified boot
  all matter more.
- **What makes it safe:**
  - a passphrase policy (no PINs);
  - an Argon2id cost calibrated on the NUC;
  - a random per-account salt;
  - a UI label saying the data has no hardware binding.
- **What keeps U3 cheap:** the KDF parameters are stored *versioned* beside a
  wrapped random volume key. Adding the TPM, raising the cost or changing the
  password re-wraps that one key, with no reformat.
- **Ordering:** U3 needs a recovery key first, or an fTPM clear or BIOS
  update destroys every account.

### 2.6 Q5 — FEMU

`products/workbench_eng.gni` sets `fxfs_blob = true`, so blob and data share
one Fxfs container (the `fxblob_fshost_base` shard), and `Volumes` is that
container's. The probe's `list` confirms on device (expect `blob`, `data`,
`unencrypted`).

**Gotcha:** `ffx emu stop/start` **wipes the disk** (README). The
persistence check must use an in-guest reboot (`ffx target reboot`).

## 3. Probe architecture

```
 core (eng)  ── offers Volumes + volumes from parent (root, test-realm shard)
   │  [//local core shard: offer → #session-manager]           (patch 1)
 session-manager
   │  [session_manager.cml: offer → #session, optional]        (patch 2, blessed)
 camellia_session
   │  offer Volumes + volumes → #camellia_volume_probe ONLY
 camellia_volume_probe  (namespace component, never eager, like settings-ctl)
   │  use: fuchsia.fs.startup.Volumes, directory volumes (rw), Realm (framework)
   │  collection: crypt (transient) ── fxfs-crypt.cm (subpackage)  [--crypt child]
   │  or in-process fxfs_crypt::CryptService                      [--crypt lib]
   └─ `volume-probe` run via `ffx component explore … --tools …`
```

`volume-probe` subcommands (one process each; a mount never outlives its
process because the crypt would die with it):

- `list`: readdir `/volumes` (Q5).
- `cycle <name> [--crypt lib|child]`: in one process:
  1. Create with key A and write `hello.txt`.
  2. `Admin.Shutdown`, then drop the crypt (lock).
  3. Mount with key A and read back (pass).
  4. Shutdown, then mount with key B (expect refusal, recording the exact
     error).
  5. Shutdown, then `Remove`.

  Prints one line per step with `PASS`/`FAIL`.
- `write <name> <text>` / `read <name>`: open-or-create, mount, write or read,
  shut down. Across `ffx target reboot` this is the persistence check.
- `remove <name>`.
- `--seed <s>` chooses the key (default `u0-spike`).

Key derivation (spike only): `ikm = SHA-256(seed)`, then HKDF-SHA256 expand
to two 32-byte wrapping keys, `info = "camellia-u0/data"` and
`"camellia-u0/metadata"`, at fixed wrapping-key ids 1 and 2. This mirrors
`storage_manager`'s split (one root key, an HKDF per purpose), so U1 replaces
only the root: Argon2id(password), optionally combined with a TPM secret.
Volume names are prefixed `camellia-u0-` so the probe can never name `data`,
`blob` or `unencrypted`.

## 4. Reuse from `src/identity` (deleted at `1daec1ea8e6`)

Read with `git show 1daec1ea8e6^:<path>`, never a checkout.

- `lib/storage_manager/src/fxfs.rs`: the provision / unlock / lock /
  destroy state machine over exactly these FIDLs. Its lifecycle is reusable
  for U2 as-is. The API is pre-`fio::Flags` (`OpenFlags`, `fuchsia_zircon`)
  and must be modernised.
- `lib/storage_manager/src/fxfs/cryptkeeper.rs`: crypt child in a `crypt`
  collection, HKDF data/metadata keys, `destroy` on lock.
- `lib/storage_manager/meta/fxfs.shard.cml`: the collection shard.
- `account_handler` (`pre_auth.rs`, `stored_account.rs`): reference for U1's
  account store and state machine only. The persona, OAuth and
  auth-provider model is out of scope.
- `credential_manager`: Pinweaver (Cr50) rate limiting. Its design is
  useful reading for U1's brute-force limits, but the hardware doesn't match
  the NUC.

## 5. The user-root contract (the U ↔ S seam)

What `camellia_accounts` (U2) hands the user layer, and what
`camellia_files_service` (S1) consumes:

- **One `fio::Directory` client end**, opened on the mounted volume's
  `root` with `fio::PERM_READABLE | fio::PERM_WRITABLE` (+ `MODIFY_DIRECTORY`).
  No other rights or paths are implied.
- **Layout on the volume** (owned by U; S may add only under `files/`):
  - `files/`: the user's documents tree. S0 defines `Documents`,
    `Pictures`, … beneath it.
  - `apps/`: per-app private storage. The user session's `data` storage
    is declared with `backing_dir: user_root, subdir: apps`, so CF lays it
    out as `apps/elements:<element name>:0/data/` (§7.4).
  - `state/`: per-user shell state (window geometry, settings overrides,
    notification history, favourites, installed list).
- **Lifetime**: valid between unlock and logout. At logout every handle
  derived from it dies with the volume's `Admin.Shutdown` (U8 audits
  this). Consumers must treat `PEER_CLOSED` as logout, not as an error.
- **Before U lands**, S1 runs on `/data/users/default/`, a plain
  directory under the session's `data` storage with the same three
  subdirectories. Swapping the source is the only change when U2 arrives.

## 6. Open questions this spike also records

1. **Q1 cost.** Patch 2 touches a platform manifest with a golden. It is
   small, but it is the first Camellia patch to `src/session`. Alternative to
   evaluate in U1: run the accounts daemon **in core** via the `//local`
   core shard. That avoids patch 2 for `Volumes`, but then `camellia.accounts`
   needs the same session-manager hop. No net win, so patch 2 stands unless
   U1 finds otherwise.
2. **CF questions for S0/U6** (answered by a hermetic RealmBuilder test, not
   this probe, so no device routing is needed):
   - (a) do `Realm.CreateChild` dynamic offers carry a **directory**
     capability to a collection child (S0, P7)?
   - (b) does CF accept a `storage` capability whose backing directory
     comes from a **dynamic** child, i.e. can `#elements`' storage live on
     the user volume (U6, the biggest U4 unknown)?

   **Answered yes, both: §7.4** (`u0_volume_probe/cf_probe/`).
3. **`user` builds.** The root → core offer exists only through the eng
   test-realm shard. Shipping needs a product root shard (assembly) or
   upstream platform support. Record for H-ship. Not blocking.

## 7. Results

All on FEMU, `workbench_eng.x64` + `//local:camellia_standalone`, 2026-10-30.
Commands run inside the probe's namespace:

```sh
M=core/session-manager/session:session/camellia_volume_probe
T=fuchsia-pkg://fuchsia.com/camellia_volume_probe
ffx component resolve $M        # first use after boot: explore needs it resolved
ffx component explore $M -l namespace --tools $T -c 'volume-probe cycle u-child --crypt child'
```

| Q | Answer | Evidence |
|---|---|---|
| Q1 | **Yes**, with one blessed platform patch (`session_manager.cml`) and a `//local` core shard. Nothing else outside `//src/camellia` | `ffx component capability fuchsia.fs.startup.Volumes` shows the full chain `bootstrap/fshost/fxfs` → root → `core` → `session-manager` → `session` → `camellia_volume_probe`; scrutiny's route checks pass |
| Q2 | **No interference** on a normal boot: fshost mounts fxblob and leaves foreign volumes alone. A `data` reformat still removes them (§2.3, from source; not exercised) | after `ffx target reboot` with two `camellia-u0-*` volumes: no reformat or "expected but not found" in fshost's log, both volumes listed and readable |
| Q3 | **Child component**. Both work; the library has a deadlock trap (§7.2) and keeps keys in the daemon's heap | `cycle` all-PASS in both modes; key formats are identical (a child-created volume reads back under `--crypt lib`) |
| Q4 | **Deferred to U3**: the initial release is password-only (§2.5). The survey expects no CRB driver | decision 2026-10-30 |
| Q5 | **Yes**: one Fxfs container holding `blob`, `data`, `unencrypted` | `volume-probe list` |
| lifecycle | create → write → lock → remount → read → wrong key → remove: **all PASS**, both modes | §7.1 |
| persistence | **PASS**: written, `ffx target reboot` (uptime 43 s afterwards), read back with the right key; the wrong key is still refused | `write persist …` / `read persist` |
| CF (a) | **Yes**: a `Realm.CreateChild` dynamic offer carries a directory (rw, or an r* `subdir`) to a collection child | `camellia_cf_probe_tests`, §7.4 |
| CF (b) | **Yes**: a dynamic child can declare `storage` backed by a dynamically offered directory; `#elements` apps use it, and it survives destroy and recreate of the session | `camellia_cf_probe_tests`, §7.4 |

### 7.1 The cycle

```
cycle camellia-u0-u-child (crypt=Child)
PASS  create (key A)                    7.3 ms
PASS  write                             0.6 ms  "U0 probe, crypt=Child"
PASS  lock (shutdown + drop keys)       3.7 ms
PASS  remount (key A)                   7.6 ms
PASS  read back                         0.5 ms  "U0 probe, crypt=Child"
PASS  lock                              3.0 ms
PASS  wrong key refused                 4.3 ms  Volume.Mount(camellia-u0-u-child): INTERNAL
PASS  remove                            0.4 ms
PASS  gone from /volumes                0.0 ms
```

`--crypt lib` gives the same result. Its times are 3.0 ms to remount and
4.3 ms to create; the child mode's extra ~4 ms is `CreateChild`. Even on
FEMU, a mount is noise next to Argon2id, so the login-latency budget belongs
to the KDF (U1).

### 7.2 Finding: an in-process crypt deadlocks on its own volume's I/O

The first `--crypt lib` run hung at `read back` for minutes. Fxfs logged
`Read I/O request blocked for N seconds`, and only gave up when the probe
was killed (`fuchsia.fxfs.Crypt ... PEER_CLOSED`, `Failed to unwrap keys`).

The cycle is:

1. `fuchsia_fs` reads through the file's `zx::Stream`, **synchronously**.
2. The read page-faults into Fxfs's pager.
3. After a remount, the file's key isn't cached, so Fxfs calls
   `Crypt.UnwrapKey`.
4. That request goes to the very thread blocked in step 1.

Moving `CryptService` onto its own thread was **not enough** on its own.
A request stream created on the main thread stays registered with the main
executor's port, so its wake-ups still went to the blocked thread. It works
only once the raw `ServerEnd` crosses to the crypt thread and is bound
there.

Rule for U2: **whoever serves `Crypt` for a volume must never do I/O on that
volume from the same executor.** That includes handing user-volume handles to
code on that executor. A separate component makes the rule structural, which
is the main reason Q3 answers "child".

### 7.3 Other findings for U1/U2

- **A wrong key is indistinguishable from corruption.** `Volume.Mount`
  returns `INTERNAL` for both. U1 needs its own verifier before mounting
  (e.g. an authenticated key-check blob in the account store), so the
  greeter can say "wrong password" without guessing.
- **Volume names are logged.** Fxfs logs `Create encrypted volume name=…`
  and the name on every mount failure. U2 should name volumes by an opaque
  account id, never the user name.
- **An abandoned mount shuts itself down.** When the probe was killed
  mid-mount, Fxfs logged `Last connection to volume closed without unmount,
  shutting down`. A crashed daemon therefore locks the volume (good for U8),
  but anything still holding a handle inside it loses it, which matches the
  §5 "`PEER_CLOSED` means logout" rule.
- `ffx component explore` refuses an unresolved instance. Run
  `ffx component resolve` first on every boot.

### 7.4 Phase 2: the user layer as CF sees it

`u0_volume_probe/cf_probe/` (`fx test camellia_cf_probe_tests`, hermetic)
models U4's shape exactly:

```
test root (= camellia_session)            collection #user: static_and_dynamic offers
├── volume (= camellia_accounts, static)  exposes directory user_root
└── #user/user-1 (= camellia_user_session, DYNAMIC)
      dynamic offers from #volume: user_root (rw*), user_root subdir files as user_files_ro (r*)
      capabilities: storage data { from: parent, backing_dir: user_root, subdir: apps }
      offer storage data -> #elements (persistent_storage: true, as in camellia_session)
      └── #elements/app  uses storage data at /data
```

Result (2026-10-30, FEMU), all PASS:

```
PASS dynamic_rw_write Ok(())
PASS ro_write_refused Err(Os { code: 13, kind: PermissionDenied, ... })
PASS dotdot_refused Err(OpenError(Status(INVALID_ARGS)))
PASS app_ran Ok(Some(0))
app storage landed at /user_root/apps/elements:app:0/data/hello.txt
user-1 (login 2) exit=Some(0)      # the app found its login-1 file
```

What this establishes:

- **(a) Dynamic offers carry directories**, with rights attenuation and
  `subdir`, into a collection child.
  - A write through the r* offer is refused (`PermissionDenied`).
  - `..` is refused by the **server** (`INVALID_ARGS`). The test opens it
    through `fuchsia.io`, because fdio would canonicalise the path on the
    client side first.
  
  This is S1's acceptance mechanism and P7's grant mechanism, shown to work.
- **(b) The user volume can back app storage across a dynamic boundary.**
  The per-login session is a dynamic child. It gets the volume only by
  dynamic offer, declares `storage` from it, and its `#elements` apps write
  to `/data` unchanged: an app cannot tell it is on a user volume. U4/U6's
  biggest unknown is closed.
- **Logout keeps state.** Destroying the session and recreating it with the
  same name gives the app the same storage directory, because the path is the
  moniker **relative to the storage declaration** (`elements:app:0`). Neither
  the session's name nor the user's appears in the path, so every user
  volume has the same layout.

### 7.5 Finding: today's launches get a fresh `/data` every time

The storage path is keyed by the element's child name. `element_manager`
uses the `name` annotation if the proposer gives one, and otherwise a
**random** 16-character name (`element_manager.rs`, "Generate a random
name"). Camellia's launcher (`winit_fuchsia_runtime/src/shell.rs::launch`)
sends no name.

So **today, independent of U**:
- every launch of an app starts with an empty `/data`;
- because `#elements` is `persistent_storage: true`, every launch's directory
  is left behind and never deleted.

For P1a (ROADMAP_WM.md; U6 depends on it, and the first step can land now):
- Propose elements with a **stable name per app**: the `apps.ron` id, with
  an instance suffix only for a second concurrent instance.
- Decide whether instances share state.
- Garbage-collect the orphaned directories once.

## 8. Relationship to S0

S0 is a design task and does not need U0's device answers. It needs only §5.
CF question (a) is shared, and its answer goes into both docs.

## 9. Performance

Not on any hot path. One mount per login; Fxfs caches unwrapped keys, so
`Crypt.UnwrapKey` traffic is per-object-open, not per-I/O. The probe records
the wall time of create and mount for U1's login-latency budget.

## 10. Security & sandboxing

- `Volumes`/`volumes` are routed to `camellia_volume_probe` **only**, never
  to `#elements`, `#shell` or `#privileged`. The probe is non-eager and
  reached only through `ffx component explore` on eng builds.
- Spike keys are derived from a seed in plain sight. **No real data goes
  into a probe volume.** Before close-out, `remove` every
  `camellia-u0-*` volume.
- The `camellia-u0-` prefix guard makes the system volumes unaddressable
  from the probe's CLI.

## 11. Testing

- Unit: key derivation (deterministic, purpose separation), name guard.
- Device (manual, scripted in §7): `list`; `cycle` × {lib, child};
  `write` → `ffx target reboot` → `read`; `remove`.
- Phase 2: `fx test camellia_cf_probe_tests` (hermetic, part of
  `//src/camellia:tests`, so `run_all.py` runs it).
- The device probe does not join `run_all.py`. Its regression test is U8.
