# B13 — Scheduler roles for render/present threads

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B13**.
**Measure-first:** only proceed if B7/A10 numbers show scheduler-shaped
frame-time variance under load (see §2 gate). Review corrections already
recorded: `fuchsia.scheduler.ProfileProvider` does **not** exist — the API
is `fuchsia.scheduler.RoleManager.SetRole` (verified role.fidl:54/67); the
role→parameters mapping lives in **product config**, and affinity is a
role-config concern, not an API call.

## 1. Goals & Non-Goals

**Goals**

- The threads on the frame path — the winit main thread (raster) and the
  runtime's FIDL/present worker in each app, plus `camellia_wm`'s message
  loop — run under a media/UI scheduler role, so background load (component
  launches, I/O) stops preempting rasterization mid-frame.
- Measured: frame-time variance and missed-vsync count drop in an A/B under
  synthetic load.

**Non-Goals**

- No custom kernel profiles or hand-rolled deadline math; **no new role
  definitions** if a suitable platform role exists (survey first — §3.1).
  Not a fix for raster being *slow* (that's B17/B20 territory) — only for
  raster being *preempted*.

## 2. The measurement gate (before any code)

Using B7/A10 on FEMU (and NUC once H0a lands): run H6's drag scenario
concurrently with a load generator (launch/kill a component in a loop +
`dd`-style I/O). Proceed iff the loaded run shows p99 `input_to_present_ns`
degradation > 1 frame vs unloaded **and** trace shows the render thread
runnable-but-not-running gaps (thread state visible in `ffx trace` with the
`kernel:sched` category). Record the numbers here either way — "B13 not
needed" is a valid, documented outcome.

## 3. Design

### 3.1 Role survey (first implementation step)

Enumerate what the platform ships and what Scenic/session components use on
`workbench_eng` (grep product config + `//src/ui` for `SetRole` /
role-name strings, e.g. the `fuchsia.ui.*`/media role families). Pick the
closest existing role for "UI client render thread"; only if none fits does
this task grow a product-config leg (a `//local` role definition, blessed
per third_party_patches). Decision recorded in §6.

### 3.2 Application

```
common helper (small shared fn, camellia_fonts-style placement or a
tiny util in winit_fuchsia_runtime, reused by the WM):
  set_thread_role(role_name: &str):
    RoleManager.SetRole { target: this thread's borrowed handle,
                          role: RoleName { role: role_name } }
    (verified request shape: resource table, role.fidl:67)
    failure ⇒ WARN once and continue — roles are an optimization,
    never a liveness dependency (capability may be unrouted on some
    products; `availability: optional`)

applied at thread birth:
  winit_fuchsia_runtime: main thread (before run_app), worker thread
    (at spawn); camellia_wm: main loop thread at startup
manifests: use fuchsia.scheduler.RoleManager (optional) in the runtime-
  based apps' shard + camellia_wm.cml; session offers it (verify the
  capability is routable in workbench's session realm — spike step S0,
  same pattern as G4).
```

## 4. Performance Impact Assessment

One FIDL call per thread at startup; zero steady-state cost. The *system*
cost of elevated roles (starving genuinely-background work) is bounded by
picking the standard UI/media role rather than anything real-time-hard —
and validated by re-running the load A/B watching total-system behavior,
not just our frames.

## 5. Security Threat Model & Sandboxing

`RoleManager` grants scheduling influence — a (mildly) privileged
capability. Route it to the WM and to Camellia app components only via
`camellia_session.cml`; never expose onward. An app abusing its role can
degrade the system no more than the role's config allows (platform-defined
ceiling — part of why we survey rather than define).

## 6. Automated testing instructions

1. **Unit:** the helper's failure path — a closed/absent RoleManager
   channel ⇒ Ok-with-WARN, no panic, thread continues
   (`fx test winit_fuchsia_runtime_tests --test-filter role`). Role-name
   table pinned against the §3.1 survey outcome.
2. **On-FEMU smoke:** with the capability routed — `ffx log` shows no
   SetRole errors; with it deliberately unrouted — apps and WM start
   normally, one WARN each (the optional-capability drill, K2b-style).
3. **The A/B is the acceptance (H6 machinery):** the §2 scenario re-run
   with roles applied — p99 input_to_present under load improves toward
   the unloaded baseline; missed-vsync count (presents landing > 1 frame
   after their requested time — derivable from the B7 timeline) drops;
   numbers recorded here. If the delta is negligible, revert the manifest
   routing and close as "measured, not needed" — the gate in §2 makes
   that outcome cheap.
4. Role verification on-device: `ffx target ssh ps` / kernel trace shows
   the render threads under the expected role (exact observability command
   per the survey — record it).
