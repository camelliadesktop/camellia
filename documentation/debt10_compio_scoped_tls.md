# DEBT10: compio-runtime without scoped-tls

Status: done (2026-12-21); close-out in section 6. Tracking: `tech_debt.md` DEBT10.

## 1. Context

The tree marks `scoped-tls` as unreviewed for production. Every target that
depends on it gets `//build/validate:non_production_tag`
(`//third_party/rust_crates/Cargo.toml`, `[gn.package.scoped-tls."1.0.1"]`).
S3.1 added compio-runtime to that crate's visibility list, because
cosmic-files does its file operations on compio. So Camellia's
build carries the tag, which a product built for real users refuses.

### 1.1 Facts this design rests on (checked 2026-12-21)

- **The tag reaches the boot session, not just Files.** `fx gn path` from
  each target to `//build/validate:non_production_tag` gives:
  - `camellia_files:bin` → `camellia_files:cosmic_files` → `compio` →
    `compio-runtime-v0_11_0` → `scoped-tls-v1_0_1` → the tag;
  - `camellia_file_chooser:bin`, the same way;
  - `camellia_edit:bin`, through `cosmic_files_client`, cosmic-files'
    dialog build (S3.6);
  - `camellia_catalog:catalog`, which bundles the Text Editor's package;
  - `session:camellia_session` → `camellia_user_session` (a subpackage) →
    `camellia_file_chooser`.
  The file chooser is a static child of the user layer, so the boot
  session's own package is tagged.
- **`scoped-tls` is the only source.** `fx gn path --all` from
  `//src/camellia:camellia` to the tag reaches it only through
  `scoped-tls-v1_0_1`. Elsewhere in the image the tag comes from other
  packages that Camellia does not depend on (WebEngine's package, the
  developer tools); those belong to the platform, and the product
  configuration decides about them, not this item.
- **compio-runtime uses it for one slot.**
  `forks/compio-runtime-0.11.0/src/runtime/mod.rs:45` declares
  `scoped_thread_local!(static CURRENT_RUNTIME: Runtime)`, the runtime
  running on this thread. `Runtime::enter` sets it for the length of a
  closure (line 132). `try_with_current` and `with_current` read it (lines
  104 and 122). Nothing else in compio uses `scoped-tls`.
- **`scoped-tls` is small.** Its whole implementation
  (`vendor/scoped-tls-1.0.1/src/lib.rs`) is a `thread_local!` holding a
  `Cell<*const ()>`:
  - `set` stores the pointer and puts the previous one back through a
    drop guard, so a panic or a nested `set` restores it;
  - `with` asserts the pointer is not null and dereferences it;
  - `is_set` tests it for null.
- **Upstream has not dropped it.** compio-runtime 0.12 still declares
  `CURRENT_RUNTIME` with `scoped_tls`, so a compio update would not end
  this item.
- **compio-runtime is a fork Camellia already carries.** Its blessed copy is
  `third_party_patches/forks/compio-runtime-0.11.0` (S3.1:
  `impl AsRawFd for Runtime` is gated off on Fuchsia). It has no submodule
  or patch file, just the copy, so the change is an edit plus an rsync.

## 2. Goal and non-goals

**Goal:** no Camellia package depends on `non_production_tag`, and a GN
assertion fails the build if one ever does again.

**Non-goals:**
- A safety review of `scoped-tls` itself. It stays in the tree for its
  other users (loom, wayland-backend, the icu compat crate).
- Moving cosmic-files off compio.
- The rest of a production product configuration (P0d), including the
  platform packages that carry the tag.

## 3. Design

### 3.1 The slot (compio-runtime fork)

`Runtime` is already a reference-counted handle
(`#[derive(Clone)] pub struct Runtime(Rc<RuntimeInner>)`, `mod.rs:74`). The
slot can therefore hold a clone of it instead of a raw pointer, which needs
no `unsafe` at all (review, 2026-12-21):

```rust
thread_local! {
    // The runtime `enter`ed on this thread. Set only by `enter`, for the
    // length of its closure.
    static CURRENT_RUNTIME: RefCell<Option<Runtime>> = const { RefCell::new(None) };
}

pub fn enter<T, F: FnOnce() -> T>(&self, f: F) -> T {
    // Puts the previous runtime back when `enter` ends, also on a panic, so
    // a nested `enter` restores the outer one.
    struct Reset(Option<Runtime>);
    impl Drop for Reset {
        fn drop(&mut self) {
            let prev = self.0.take();
            // `replace` releases the borrow before `ours` is dropped: dropping
            // a `Runtime` can call `enter` (`impl Drop for Runtime`).
            if let Ok(ours) = CURRENT_RUNTIME.try_with(|c| c.replace(prev)) {
                drop(ours);
            }
        }
    }
    let prev = CURRENT_RUNTIME.with(|c| c.replace(Some(self.clone())));
    let _reset = Reset(prev);
    f()
}

pub fn try_with_current<T, F: FnOnce(&Self) -> T>(f: F) -> Result<T, F> {
    // Clone and release the borrow before calling `f`, so `f` may call
    // `with_current` or `enter` again.
    match CURRENT_RUNTIME.with(|c| c.borrow().clone()) {
        Some(rt) => Ok(f(&rt)),
        None => Err(f),
    }
}
```

`with_current` reads the slot in the same way and panics "not in a compio
runtime" when it is empty. The `scoped-tls` dependency comes out of the
fork's `Cargo.toml`, and `README.fuchsia` gains a paragraph on why.

**What changes, and why it is safe:**

- **No raw pointer, no `unsafe`.** The thing the tree's review flags is
  gone, not just moved.
- **The slot owns a reference.** While a runtime is entered, its count is
  one higher than before. Only `impl Drop for Runtime` (`mod.rs:389`) reads
  the count: it clears the scheduler, inside `enter`, only when it holds the
  last reference. The slot's clone can never be the last one, because
  `enter` borrows `&self` for as long as the clone is in the slot, and
  `Reset` takes it out before that borrow ends. When the last owner drops
  its `Runtime`, the slot is empty again, so `Drop` sees the same count as
  before and clears the scheduler as before. Its own `enter` pushes and
  pops one more clone, whose drop sees a count above one and returns early.
  The test in 3.3 drops a runtime with a task still queued and checks the
  task is dropped.
- **Re-entrancy.** No `RefCell` borrow is held while user code runs, or
  while a `Runtime` is dropped, so nested `enter`, `with_current` inside
  `with_current`, and `enter` inside `with_current` all work.
- **Thread teardown.** `Reset` uses `try_with`, so leaving a runtime while
  the thread's locals are being destroyed does not panic a second time.
  `scoped-tls` panicked there; neither path is reachable in Camellia.
- **Cost.** One non-atomic `Rc` clone and drop per `with_current`, on the
  same thread: nanoseconds, next to a file operation.

### 3.2 The build

- **`cargo-toml.patch`:** remove compio-runtime's five entries from
  `scoped-tls`'s visibility list, along with the S3.1 comment above them.
  That way nothing can quietly depend on it again.
- **Regenerate the tree's Rust crates:** run `fx update-rustc-third-party`
  to regenerate `BUILD.gn` and `Cargo.lock`. The edge
  `compio-runtime → scoped-tls` disappears. Those files are regenerated,
  not blessed (`check-blessed.sh`'s `REGENERATED`), but the lock is
  archived: copy `third_party/rust_crates/Cargo.lock` to
  `third_party_patches/rust-crates-Cargo.lock` (README 4.3).
- **The guard:** add `assert_no_deps = [ "//build/validate:non_production_tag" ]`
  to `//src/camellia:camellia`, the group the product build takes. GN then
  fails the build, naming the path, if anything Camellia ships pulls the
  tag back in. The `tests` group is not guarded: test-only crates are
  allowed the tag.
- **Blessing:**
  - rsync the fork to `third_party_patches/forks/compio-runtime-0.11.0`;
  - regenerate `cargo-toml.patch`;
  - update the README rows for both;
  - confirm with `check-blessed.sh`.

### 3.3 Tests

| Test | Holds | Where |
|---|---|---|
| `enter` makes the runtime current, and leaving clears it | `try_with_current` is `Err` before and after, `Ok` inside | `camellia_polling_tests` (already depends on compio), through compio's public API |
| A nested `enter` restores the outer runtime | Two runtimes, inner inside outer: inner is current inside, outer again after | same |
| A panic inside `enter` restores the slot | `catch_unwind` around a panicking `enter`; afterwards the slot is the outer runtime (or empty) | same |
| Dropping the last `Runtime` still clears its scheduler | A spawned task that never runs owns a value whose `Drop` sets a flag; dropping the runtime sets it | same |
| `with_current` outside a runtime panics with compio's message | `catch_unwind`, message contains "not in a compio runtime" | same |
| No Camellia package carries the tag | The `assert_no_deps` guard; the build fails otherwise | `//src/camellia:camellia` |
| Files still works | `files_*` scenarios, `files_idle_cpu`, the picker and editor scenarios | `run_all` |

The tests go through the public API, so they hold for any implementation of
the slot, the old one included. They are written and run first against
today's `scoped-tls` build, then again after the change.

**Sensitivity check for the guard:** temporarily put `scoped-tls` back as a
dep, confirm the build fails at the guard naming the path, then remove it.

## 4. Outcomes and acceptance

- `fx gn path` from `//src/camellia:camellia` to `non_production_tag` finds
  nothing.
- The new `camellia_polling_tests` cases pass before and after.
- `check-blessed.sh` passes, as does `format.py --check`.
- The full `run_all` is GREEN on a fresh build and a restarted emulator.
- `tech_debt.md`: DEBT10 moves to Done. CLAUDE.md is unchanged; it has no
  rule about this.

## 5. Decisions (review, 2026-12-21)

1. **The slot holds an `Rc` clone, not a raw pointer** (3.1): no `unsafe`.
2. **Upstream:** offer the change to compio after it lands, as a follow-up,
   not a blocker.
3. **The guard covers `//src/camellia:camellia` only.** It already reaches
   the session and every package Camellia ships.

## 6. Close-out (2026-12-21)

### 6.1 What landed

- **The slot:** `forks/compio-runtime-0.11.0/src/runtime/mod.rs`, as in
  3.1: a `thread_local!` `RefCell<Option<Runtime>>`, and `enter`,
  `try_with_current` and `with_current` over it. No `unsafe`. The
  `scoped-tls` dependency is gone from `Cargo.toml` (and `Cargo.toml.orig`);
  `README.fuchsia` says why.
- **The build:**
  - compio-runtime's five entries are gone from `scoped-tls`'s visibility
    list (`cargo-toml.patch`);
  - `sync-submodules.sh` re-vendored. The tree's `Cargo.lock` differs from
    the blessed archive by one line, compio-runtime's `"scoped-tls"`, and
    is archived again as `rust-crates-Cargo.lock`;
  - `BUILD.gn`'s `compio-runtime-v0_11_0` no longer depends on
    `scoped-tls-v1_0_1`.
- **The guard:** `assert_no_deps = [ "//build/validate:non_production_tag" ]`
  on `//src/camellia:camellia`.

### 6.2 Evidence

- `fx gn path //src/camellia:camellia //build/validate:non_production_tag`
  finds no path, with or without `--with-data`.
- **The guard fires.** With `//src/diagnostics/iquery:iquery` (which carries
  the tag) added to the group for the check, `gn gen` fails: "assert_no_deps
  failed ... //src/camellia:camellia -> //src/diagnostics/iquery:iquery ->
  //build/validate:non_production_tag". The edit was then reverted.
- **The slot cases** (`camellia_polling_tests/src/current_runtime.rs`): 4/4
  on the `scoped-tls` build before the change, and 4/4 after. The package
  is 22/22.
- The full `run_all` gate (section 4) is recorded in the commit.

### 6.3 Departures from the design

- **No panic case.** Fuchsia builds Rust with `-Cpanic=abort`
  (`//build/config/rust:panic_abort`, with `-Zpanic_abort_tests`), so a
  panic inside `enter` ends the process, and `catch_unwind` never returns.
  Restore on unwind cannot be observed on Fuchsia, and on Fuchsia it is
  moot; `Reset` keeps it for upstream and for unwinding targets. The
  "outside a runtime" case uses `#[should_panic(expected = ...)]`, which
  the panic-abort harness supports.
- **Upstream:** not offered yet; a follow-up (section 5).

