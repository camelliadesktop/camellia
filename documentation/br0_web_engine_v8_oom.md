# BR0 — The web view's renderer V8 OOM: investigation

The web view's renderer (`web_engine_exe`, Chromium `158.0.8112.0` on F33)
aborts during V8 start-up:

```
V8 process OOM (SegmentedTableBase::Initialize (r/o segments allocation))
```

`context_provider`, `web_instance`, `LoadUrl` and the Flatland view all
succeed; only the renderer dies. This document is the plan for finding why,
and the log of what each step found. It began as `web_view_app/INVESTIGATION.md`;
the web view became Camellia Browser (BR1, `br1_camellia_browser.md`), which
carries the fix to every build type. Paths below are as they were then.

## 1. What the message means

- **V8's memory is not the client's to give.** The renderer is a process
  `web_instance` starts in its own job; a client only sends
  `CreateContextParams` and a service directory. Fuchsia has no per-component
  memory budget in CML.
- **"Process OOM" is V8's name for any failed reservation**, not a lack of
  RAM. `SegmentedTableBase::Initialize` reserves the sandbox's pointer tables
  (large virtual reservations through `zx_vmar_allocate` / `zx_vmar_map`) and
  reports any error as OOM. A real physical OOM shows as memory pressure, the
  OOM killer or a reboot, not as this message.
- **The prebuilt is Chromium's official build and runs on emulators in
  Chromium's CI.** An unconditional crash during V8 set-up is far more likely
  to come from our environment (realm, routes, policy, emulator) than from
  upstream. Until a control run (step 2) says otherwise, treat the cause as
  ours.

## 2. What the client controls

`web_instance_with_svc_directory.cm` (used because the app passes
`service_directory`) takes **every** service from the client's directory,
including `fuchsia.kernel.VmexResource`, `fuchsia.process.Launcher` and
`fuchsia.memorypressure.Provider`. So the renderer's capabilities are the
app's, and the capability policy is checked against the app's moniker
(`.../user:session/elements:<name>`). The client also chooses the
`ContextFeatureFlags`.

Suspects, most likely first:

1. **VmexResource refused by policy.** The base shard uses it, and
   `workbench.patch` and `camellia_user_session.cml` route it to `#elements`,
   but `src/security/policy/component_manager_policy_eng.json5`'s
   VmexResource allowlist names only test realms, toolbox and debug-dash. The
   route exists; the open fails. **Confirmed as the cause (log, section 4).**
2. **`DISABLE_DYNAMIC_CODE_GENERATION`.** Changes how V8 sets up its code
   space. Nobody recalls why it was added; removed (step 3a) so the client
   asks for what upstream clients ask for.
3. **The hand-written `/svc` proxy** (`src/main.rs`) implements part of a
   directory (`Clone` is forwarded as a service connect; anything else is
   logged and dropped). The crash it once fixed is not recorded.

## 3. Plan

One variable per run. Every run records the image (the WM's and
`web_engine`'s merkle), the device (FEMU `camellia_emu_large` under KVM, or
the NUC) and the full log from `LoadUrl` to the abort.

### Step 0. The prebuilt is the stock one (offline: done)

Recipe, from `$FUCHSIA_DIR` (re-run after every `jiri update`):

```
# 1. What F33 pins.
grep -A2 '"chromium/fuchsia/web_engine/amd64/web_engine"' manifests/jiri.lock
# 2. What is installed: _current must name that instance id, and be the only
#    instance directory beside it.
P=$(dirname $(grep -l '"chromium/fuchsia/web_engine/amd64/web_engine"' \
    .jiri_root/packages/.cipd/pkgs/*/description.json))
readlink $P/_current; ls $P
cat prebuilt/third_party/web_engine_latest/arch/x64/VERSION
# 3. The bytes equal CIPD's (pkg-fetch verifies the instance hash).
cipd pkg-fetch chromium/fuchsia/web_engine/amd64/web_engine \
    -version <instance_id> -out /tmp/web_engine.pkg
unzip -p /tmp/web_engine.pkg web_engine.far | sha256sum
sha256sum prebuilt/third_party/web_engine_latest/arch/x64/web_engine.far
# 4. The build packages those bytes: the merkle of meta.far inside the
#    archive equals the built package's.
OUT=$(cat .fx-build-dir); H=$OUT/host_x64
$H/far extract-file --archive=prebuilt/third_party/web_engine_latest/arch/x64/web_engine.far \
    --file=meta.far --output=/tmp/meta.far && $H/merkleroot /tmp/meta.far
jq -r '.blobs[] | select(.path=="meta/") | .merkle' \
    $OUT/obj/src/chromium/web_engine_pkg/package_manifest.json
# 5. On device (step 1): the running context_provider's package hash.
ffx component show core/context_provider     # "Merkle root"
```

### Step 1. Reproduce and read everything

- Fresh image (bare `fx build`, FEMU restarted), Golden login, launch
  "Demo: Web View" through the launcher (a bare `ffx session add` grants no
  network).
- `ffx log --since now --filter web_engine --filter context_provider
  --filter component_manager --filter web_view_app`: look for
  capability-policy denials (VmexResource first), routing errors, and the
  `custom_directory:` lines (what the renderer opened just before it died).
- `ffx target snapshot`: the crash report, if crashpad wrote one.

### Step 2. Control: Chromium's own clients on the same image

- **`web_runner_tests` first**, then `fx test web_runner_tests`. The image
  for steps 1 and 2 (`web_engine` must stay a *discoverable* package: `--with
  //src/chromium:web_engine` lands in `target_labels`, which its visibility
  refuses):

  ```
  fx set workbench_eng.x64 --balanced \
    --with //src/camellia --with //src/camellia:tests \
    --with-test //src/chromium/web_runner_tests:tests \
    --assembly-override=//local:camellia_standalone \
    --args=rust_cap_lints='"warn"' \
    --args='discoverable_package_labels=["//src/chromium:web_engine"]' \
    --cargo-toml-gen
  ```

  It is the closest control there is: it uses the system's
  `core/context_provider`, passes its own `/svc` (with VmexResource) as the
  service directory exactly as the app does, and loads a page with the
  default features, `HEADLESS` and `VULKAN`. The one difference is the
  client's moniker: it runs in `/core/testing/chromium-tests`, which the eng
  policy allowlists for VmexResource.
- `web_engine_integration_tests` (Chromium's own suite, prebuilt in
  `web_engine_tests_latest`; reachable only through `//src:tests`, so it is
  the second choice).
- `web_engine_shell` (`//src/chromium:web_engine_shell`) from
  `ffx component run`.

If they pass, the engine, kernel and emulator are fine and the cause is our
realm or client. If they crash the same way, it is the engine or the
emulator: go to steps 4 and 5.

### Step 3. Isolate in our realm (only if step 2 passes)

a. `DISABLE_DYNAMIC_CODE_GENERATION` removed (done in `src/main.rs`).
b. Eng only: add the app's moniker to the VmexResource allowlist (an
   experiment, blessed as a patch if kept). If this fixes it, the real fix is
   a product decision: who may hold VmexResource, and should Camellia
   route a renderer's executable memory through an app at all.
c. Replace the `/svc` proxy with a clone of the namespace's `/svc`.

Pass Chromium/V8 switches through the `command-line-config` directory that
`web_instance` reads at `/config/command-line`, not by editing the FAR.

### Step 4. The failing call (zxdb)

- Symbols: the optional CIPD package
  `chromium/fuchsia/web_engine/amd64/debug-symbols` (same version), fetched
  into a scratch directory and registered with `ffx debug symbol-index add`,
  rather than changing the tree's jiri attributes.
- `ffx debug connect`; `attach web_engine_exe` (catches future renderers);
  `break v8::internal::V8::FatalProcessOutOfMemory`; `bt`; step up to the
  `zx_vmar_*` call and read its `zx_status_t`. `ACCESS_DENIED`,
  `NO_RESOURCES`, `NO_MEMORY` and `INVALID_ARGS` each point elsewhere.
- `vmaps <koid>` of the renderer at the breakpoint: what is already reserved.

### Step 5. Hardware

The same image on the NUC (H0a). A difference between FEMU and the NUC
points at the emulator (address width, CPU model).

### Step 6. Close-out

The fix, a T3 scenario (launch, wait, the page is drawn), the README's
status, the app's `app.ron` text and `CLAUDE.md`'s "Blocked" line.

## 4. Log

- **2026-12-04, step 0 (offline): the prebuilt is stock.** `jiri.lock` pins
  `chromium/fuchsia/web_engine/amd64/web_engine` `version:158.0.8112.0`,
  instance `gOho8vlDil3_R8xh2PLGIVfQS5dm5aboOzw7DkvPGKUC` (registered
  2026-10-19 by `chrome-official-builder`). It is the only instance installed
  and `VERSION` reads `158.0.8112.0`. The file's sha256
  (`4445f4bd...04f8e3`) equals a fresh `cipd pkg-fetch` of that instance. The
  merkle of its `meta.far` equals the built `web_engine` package's
  (`554fbe55...186543`). No other `web_engine*.far` exists on the host and
  `args.gn` sets no `chromium_build_dir`, so the FAR patching and the CIPD
  107/111 swap the README used to mention are not in this tree. Left: the
  on-device merkle (step 1).
- **2026-12-04, stock manifests.** `web_instance.cm` (no service directory)
  uses VmexResource, `process.Launcher` and memorypressure from its parent;
  `web_instance_with_svc_directory.cm` uses only `/svc` from the client, plus
  `command-line-config`, `config-data`, `tzdata-icu` and
  `root-ssl-certificates`. Chromium's debug symbols are not downloaded.
- **2026-12-04, step 3a.** `DISABLE_DYNAMIC_CODE_GENERATION` removed from
  the context's features; every run from here on is without it.
- **2026-12-04, step 0 on device: done.** `ffx component show
  core/context_provider` reports merkle `554fbe55...186543`, the stock
  package's. The image (`fx set` of step 2, a bare `fx build`) passes
  `run_all.py --only build`.
- **2026-12-04, step 1: the cause.** FEMU `camellia_emu_large` (KVM),
  Golden logged in, `store-ctl allow org.camelliadesktop.WebView network`,
  launched through the launcher (`waits.run_input`: `chord Mod+Enter`, `type
  web view`, `key Enter`). `context_provider` and `web_instance` start
  (`158.0.8112.0`), `LoadUrl` is accepted, the window opens, then:

  ```
  [component_manager] WARN: Security policy prevented `fuchsia.kernel.VmexResource`
      from `<component_manager>` being routed to
      `core/session-manager/session:session/user:session/elements:org.camelliadesktop.WebView`.
  [elements:org.camelliadesktop.WebView] WARN: [ERROR:page_allocator_internals_fuchsia.h(46)]
      VmexResource.Get():FIDL operation failed due to peer closed, status: ZX_ERR_PEER_CLOSED (-24)
  [web_engine_exe] ERROR: [.../v8/v8_oom.cc(49)] V8 process OOM
      (Failed to reserve virtual memory for CodeRange).
  <== CRASH: process web_engine_exe:renderer ... partition_alloc::TerminateBecauseOutOfMemory
  ```

  The renderer's executable memory comes from VmexResource; the app's
  service directory carries it; the capability policy refuses it to an app
  in `#elements`; Chromium's page allocator cannot reserve V8's code range
  and reports it as OOM. With `DISABLE_DYNAMIC_CODE_GENERATION` the same
  failure surfaced one allocation later as `SegmentedTableBase::Initialize (r/o
  segments allocation)` -- probable, not re-run.
  Also seen, not the cause: every thread's `Failed to apply scheduler role
  'chromium.base.threading.*': ... -25` (`ZX_ERR_NOT_FOUND`: the product
  defines no Chromium scheduler roles). Harness note: `fx serve` must start
  after the emulator is up, or the first launch fails with
  `RepositoryNotFound` for `web_engine`.
- **2026-12-04, step 2: the control passes.** `fx test web_runner_tests` on
  the same boot: 1/1 PASSED. Same `core/context_provider`, same
  service-directory path, client in `/core/testing/chromium-tests`, which the
  policy allows VmexResource. The engine, kernel and emulator are fine;
  steps 3c, 4 and 5 are not needed for this crash.

## 5. The fix: option A, decided 2026-12-04

The renderer needs `fuchsia.kernel.VmexResource` (executable memory for
V8). It must come from somewhere the capability policy allows:

- **A. Allow it to the web view app alone.** Add
  `core/session-manager/session:session/user:session/elements:org.camelliadesktop.WebView`
  to the VmexResource allowlist (`component_manager_policy_eng.json5`, and
  `component_manager_policy.json5` for user builds), blessed as a patch. The
  route to `#elements` already exists; the policy is the gate, per app id
  (and the store's one-id-one-package rule keeps the id honest). Keeps P7:
  the engine still gets the app's network grant and Camellia's font server.
  Cost: one app id holds the power to make executable memory, and a new
  browser-like app needs its own policy line.
- **B. Let the engine hold it, not the app.** Create the context without a
  service directory (`web_instance.cm`, capabilities from core), offer
  VmexResource to `#context_provider` and allow
  `core/context_provider/**`. The app holds nothing powerful, but the web
  instance then gets its network, fonts and Flatland from core, not from the
  app's realm: P7's per-app network consent and Camellia's fonts no longer
  apply to it.

Chosen: A (it keeps Camellia's permission model and is one policy line per
engine-hosting app). Done on eng (step 3b, log below):
`third_party_patches/component-policy-web-view-vmex.patch`.

Left to do:

- **User builds.** `component_manager_policy.json5` (and `_user` /
  `_userdebug`) carry no entry yet; the web view crashes there as before.
  Needed before a release image (P0d).
- **A P7 permission**, so the user consents to an app holding executable
  memory, as with `network`. Optional; the policy line is the hard gate.
- **The page is drawn translucent.** In the step 3b screenshot the
  wallpaper shows through the page below BBC's navigation bar: the frame's
  surface carries alpha where the page paints no background, and client
  images blend `SrcOver`. Likely fix: `Frame.SetPageBackgroundColor` opaque
  white (or the theme's background). Not yet investigated.
- **A T3 scenario** (launch through the launcher, wait, the window's body is
  not blank). It needs network on FEMU, so it may belong behind an opt-in
  flag like `repository`.
- **The scheduler roles** (`-25` on every thread): define Chromium's roles
  in the product's profile config, or leave them at default priority.
- `CLAUDE.md`'s "Blocked: the web view" line, at close-out.
- **2026-12-04, step 3b: the fix works (eng).** Added
  `/core/session-manager/session:session/user:session/elements:org.camelliadesktop.WebView`
  to the `fuchsia.kernel.VmexResource` allowlist in
  `component_manager_policy_eng.json5` (blessed:
  `component-policy-web-view-vmex.patch`, applied after
  `component-policy-package-cache.patch`; both replayed onto F33's file
  reproduce the live one). Bare `fx build` (the policy reaches
  `obj/bundles/assembly/.../component_manager_policy_eng.json5` and a new
  ZBI), FEMU restarted, `run_all.py --only build` PASS, launched as in step
  1. No policy refusal, no V8 OOM, no renderer crash; bbc.com is drawn
  (header, navigation, headlines, images) in the window. Seen: the page is
  translucent below the navigation bar (section 5).
- **2026-12-04, close-out.** The fix moved into BR1: the policy line is in
  `component_manager_policy_base.json5` (every build type) for
  `org.camelliadesktop.Browser`, VmexResource reaches only an app granted
  the P7 permission `web.content`, and the eng-only
  `component-policy-web-view-vmex.patch` is gone
  (`component-policy-browser.patch` instead). The two other findings were
  also BR1's: the web view never set `ContextFeatureFlags::KEYBOARD`, so it
  received no key (a click focused a field, typing did nothing), and the
  page was translucent where it painted no background (the browser draws
  it over an opaque slot).
