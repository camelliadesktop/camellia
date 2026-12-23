# DEBT21: an idle-CPU check for every app and the shell

Status: done (2026-12-20). Tracking: `tech_debt.md` DEBT21.

## 1. Context

DEBT19's spin (the Files app holding a core at 100% while idle) lasted from
S3.1 until someone noticed it in a screenshot of the System Monitor. Nothing
measured what an idle app costs, so the bug showed in no counter. DEBT19
added `files_idle_cpu`, which covers Files alone, built on the Monitor's
per-app CPU in Inspect (`ui/apps/<app id>/cpu_permille`) and the harness's
`at_most` comparator.

### 1.1 Measured before designing (FEMU, 2026-12-20)

On the emulator that had run DEBT19's acceptance, eight cache apps plus the
Browser, Settings and the Store were opened by hand, then the Monitor:

- **Every app idled at 0.4% of the machine or less** (Monitor, Apps page,
  four samples): CosmicMultiWindow 0.1-0.4%, Files 0-0.1%, the rest 0%.
- **The Browser's row is the toolkit only.** Chromium runs as
  `web_instances_<uuid>` under the platform's `context_provider` (the
  System group), not in the app's realm, so its CPU is not in the
  Browser's row.
- **The machine total was not the sum of the rows.** Resources showed 32-35%
  busy while every app, session and system row was at 1% or less; the kernel
  (`kstats -c`) agreed (about 17% busy, about 17,000 timer callbacks and
  context switches per CPU per second). That emulator had run for about
  2.5 hours, through a full `run_all` and DEBT16's 80-run loop.
- **A freshly started emulator does not reproduce it.** Booted, nothing
  open: 0.9% busy, about 100 timer callbacks per second. Each app alone:
  0.5-1.3%, 80-130 per second (CosmicMultiWindow once at 770, which did
  not reproduce: launched alone and sampled from 1 s to 13 s it stayed at
  90-146, the idle machine's rate, all its threads blocked). All eight
  together: 4-11% busy, with bursts of 4,000-11,700 timer callbacks per
  second that came and went over 90 s; with every app removed again the
  load stayed at 3-4.5%. No app was the source; the bursts are unexplained
  (§8).

So per-app CPU is a sharp test (spins show; idle apps sit near zero), and
the machine-wide cost is real but, on FEMU, too noisy to hold to a tight
limit.

### 1.2 Goals

- One T3 scenario, `apps_idle_cpu`, that opens every app in the image and
  holds each one's idle CPU at most 2% of the machine, as `files_idle_cpu`
  holds Files.
- The same for what is always running: the shell fleet (panel and its
  applets, dock, launcher, OSD, background), the WM, and the privileged apps
  (Settings, the Store).
- A machine-wide number recorded in the run, with a loose ceiling that
  catches a gross regression (half the machine), not noise.

### 1.3 Non-goals

- Chromium's own CPU (§1.1): the engine is the platform's prebuilt,
  outside Camellia's code; the Browser's own UI is covered.
- The GPU builds (`*_gpu` packages): they draw on SwiftShader and stay in
  the opt-in `gpu` stage (W5).
- Power, wake-ups and the timer bursts: H0 measures power on the NUC;
  DEBT17 covers surfaces drawing behind a fullscreen window.
- Finding the source of the aged emulator's 30% (§8).

## 2. Where it lives

| What | Where |
|---|---|
| Per-component CPU: `ui/components/<name>/cpu_permille` | `camellia_monitor_app/src/main.rs` (`UiInspect`) |
| The machine's CPU: `ui/cpu_permille` | the same |
| The scenario | `testing/golden/scenarios.toml` |

No protocol, manifest or capability changes: the Monitor already reads all
of it; it only publishes more of what it shows.

## 3. Design

### 3.1 The Monitor's Inspect

- `ui/apps/<app id>/cpu_permille` stays (DEBT19).
- **`ui/components/<name>/cpu_permille`** for each row the Processes page
  puts in the Session group (`Class::Session`: the WM, its collections'
  children, the shell, the session's static children), named by
  `rows::short_name` (what the page shows: `camellia_panel`, `launcher`,
  `settings`). Published once the row has a rate, removed when it goes, like
  the apps'. If two rows share a short name, the larger value is published:
  a ceiling check must not be satisfied by the quieter one. System rows are
  not published: they are the platform's, and many.
- **`ui/cpu_permille`**: the machine's busy share over the last interval,
  the Resources page's figure.

The component rows' CPU is computed whenever processes are walked, which
the Apps page does (`sampler::due`), so the scenario needs only that page.

### 3.2 The scenario `apps_idle_cpu`

1. Launch, by URL (`apps = [...]`, no grants, as the other scenarios):
   Files, Edit, Play, CosmicGallery, CosmicHello, CosmicMultiWindow,
   HelloWorld, OpenDialogDemo.
2. The Browser through the launcher (`Mod+Enter`, `browser`, `Enter`): the
   app host's path, which routes `web.content`; it shows its bundled home
   page, no network.
3. Settings and the Store through the WM (`wm = "settings"`, `"store"`).
4. Liveness: each window is up (`window` steps), the scene still.
5. The Monitor (`Mod+Shift+Escape`), its Apps page; `ui/apps_listed`
   equals 9.
6. For each of the nine apps: `cpu_permille` `at_most` 20.
7. For the session's components: the panel and its applets (`clock`,
   `network`, `audio`, `power`, `notifications`), `launcher`, the dock,
   `camellia_osd`, `camellia_bg`, `settings`, `store`, and the session's
   services (`camellia_settings`, `camellia_notifications`,
   `camellia_accounts`, `camellia_store`, `camellia_clipboard`,
   `camellia_font_server`, `camellia_supervisor`): `at_most` 20; the WM
   (`camellia_wm`), which composites the Monitor's own once-a-second updates:
   `at_most` 50. The Monitor itself is not held: it is the one sampling.
8. `ui/cpu_permille` `at_most` 500.
9. Teardown: close the Monitor, Settings and the Store; remove the Browser.

`at_most` waits until a sample is under the limit, so start-up work passes
once it settles, and an app that never settles fails with its value in the
message. A row is published only once it has a rate, so a zero before the
first sample never satisfies a step.

## 4. Performance

The Monitor publishes a few dozen more Inspect values per walk, already
computed; nothing new is sampled. The scenario adds about a minute to the
golden stage (nine launches, then the waits).

## 5. Security

None: no capability or route changes. The Inspect values are CPU shares of
components the Monitor already shows to the user.

## 6. Test plan

- Monitor: a unit test for the short-name collision rule (larger value
  kept) and the per-mille conversion (exists, DEBT19).
- The scenario itself, on FEMU, then a full `run_all`.
- Sensitivity: the check must fail on a spinning app. DEBT19's spin is
  fixed, so a deliberate one: run the scenario once with
  `CosmicMultiWindow`'s limit at 0 (it idles at 1-4 per mille) and see it
  fail with the value in the message; then restore the limit.

## 7. Steps

1. This design doc.
2. Monitor: `ui/components/*/cpu_permille` and `ui/cpu_permille`; unit test.
3. The scenario; FEMU; the sensitivity run.
4. `run_all`; close-out; DEBT21 to Done.

## 8. Risks and open questions

- **The aged emulator's unattributed 30%** (§1.1): not reproduced fresh.
  Its rows did not account for it, so it was kernel or emulator work, or a
  component the Monitor does not attribute. Recheck on the NUC (H0) with
  `kstats -c` before calling it a platform or emulator artefact.
- **The timer bursts with many apps open**: periodic, 4,000-11,700 callbacks
  per second, no single app the source. A machine-wide measurement on the
  NUC, not FEMU.
- **A short name shared by a session row and nothing else today** may be
  shared tomorrow; the larger-value rule keeps the check conservative.
- **The WM's row read 0%** while it composited the Monitor's updates; if it
  always reads 0 the WM check proves little. Read on device before relying
  on it.

## 9. Close-out

Landed 2026-12-20. Built as §3, with three changes found on device:

- **The harness runs no shell.** Its base config (`config/golden.ron`) has
  `shell_surface: []` and the dock off, a bare desktop for screenshots, so
  the first runs failed at the panel ("it is None"). The scenario turns the
  packaged shell on in its own `config` (panel, background, OSD, dock), as
  `monitor_applet` does for the panel; the harness restores the base after.
- **Not every session component is a Monitor row every time.**
  memory_monitor2's principals, which the rows come from, listed
  `camellia_files_service` and `camellia_app_host` in one run and not in the
  next, so the scenario does not hold them (a missing row times out rather
  than passing). The ones it holds were present in every run.
- **`components` is the Session group as the Processes page shows it**,
  published from the Apps page too (the Apps page walks every job), so the
  scenario needs only that page.

**Measured (FEMU).** `apps_idle_cpu` passes: nine apps, the shell fleet
(`camellia_panel`, `clock`, `network`, `audio`, `power`, `notifications`,
`dock`, `launcher`, `camellia_osd`, `camellia_bg`), Settings, the Store and
the session's services at most 2% each, the WM at most 5%, the machine at
most half. Every value read 0-1 per mille except the Monitor's own (5),
which is not held. Sensitivity: a temporary step holding the Monitor's own
row `at_most` 0 failed with "it is 5", so a busy component fails the wait
with its value. Monitor unit tests pass (the shared-name rule).

**Coverage guard.** A host test (`test_golden.py`,
`IdleCpuCoverageTest`) reads `base_packages.gni`'s cache packages and each
one's `app.ron`, and fails, naming the app, if an app the image ships has no
`at_most` step in `apps_idle_cpu`; GPU builds (`gpu_app.ron`) must not be
held, since they belong to the `gpu` stage. It runs in `run_all.py`'s host
stage, so a new app that skips the check fails in seconds. Checked by
removing Play's step: the test failed with `['org.camelliadesktop.Play']`.
The shell fleet and the session's services stay listed by hand: they change
rarely and always run.

**Review fix.** `ui/cpu_permille` was created at 0 before the first sample;
it is now created by the first sample, like the apps' and components'.
(The review's other claim, that machine CPU is sampled only on the Resources
page, is not so: `sampler::due` takes Resources' readings on every page.)

**Open** (§8): the aged emulator's unattributed 30% and the timer bursts with
many apps open, both to measure on the NUC (H0) with `kstats -c`; the WM's
row reads 0 while it composites, so its 5% bound has not been seen to bind.
