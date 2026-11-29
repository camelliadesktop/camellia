# D6 — Reduced motion

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic D, **D6**. Depends: D1 (the
engine), D2 and D4 (which gave it something to turn off), A4 (the config).

## 1. Goals & Non-Goals

**Goals**

- One switch turns **all** window-manager motion off, and the result is
  *exactly* the pre-animation behaviour — not a fast animation, not a flicker.
- The switch is live: no rebuild, no relaunch.
- It is **verified** rather than asserted: every animation the WM can start is
  shown to honour it, and the claim is pinned by tests so a future transition
  cannot quietly opt out.

**Non-Goals**

- No new machinery. D1 was built with `motion_scale`, and if D6 needs a
  primitive D1 lacks, that is a D1 change.
- No per-transition switches. "Reduced motion" is one decision a person makes
  about their desktop, not five.
- **No platform integration** — see §3.3: there is nothing to integrate with.

## 2. The audit — is `duration_scale` really plugged into everything?

The task was scoped as "a config default plus a test", which assumes the answer
is yes. It is, with one gap (§4). What was checked, and how:

| Path | Goes through | Honours scale? |
|---|---|---|
| D2 open / close / minimize / restore | `start_transition` → `animate_property` → `Tweener` | ✅ |
| D4 focus crossfade | `sync_focus_levels` → `animate_property` → `Tweener` | ✅ |
| Any future D3/D5 tween | `animate_property` is the only way to start one | ✅ by construction |
| G4a cursor placement | D7's resampler, not the tweener | **n/a — not motion design** |
| The 100 ms geometry-wait timer (`ReceivedClientViewRef`) | `fasync::Timer` | **n/a — a timeout, nothing moves** |

Three properties make the "✅ by construction" row true, and each is worth
naming because they are what a future task could break:

1. **`Tweener` is the only animator.** Every visible animation in the WM is a
   `(window, property)` track; there is no second timer driving a property.
   `animate_property` is the single entry point, so a new transition cannot
   accidentally bypass the scale.
2. **The scale is applied at `start`, to duration *and delay*** (`Tweener::scaled`).
   Scaling only the duration would leave a staggered animation (D5's workspace
   switch is the first that will want delays) waiting out its stagger with motion
   off.
3. **Zero is a documented contract, not a division by zero.** `Tweener::drive`
   treats `duration_ms <= 0.0` as `transition_instantaneous`, so the track lands
   on its target and reports `done` on the **next tick** — which matters far more
   than it sounds: D2's terminal side effects (releasing a closing window's
   viewport, parking a minimized one) hang off that `done`. Motion off must
   still *complete* transitions, not skip them. A design that special-cased "no
   animation → do the side effect immediately" would have two code paths for
   every transition; this has one.

`enabled = false` is exactly `duration_scale = 0.0` (`AnimationsConfig::motion_scale`),
kept as its own flag because "off" and "instant" are the same thing here and a
person looking for the switch will look for a boolean.

## 3. Design decisions

1. **One knob, live.** `set_motion_scale` is called from `load_config`, which
   runs at bring-up *and* on A4's live reload, so the switch takes effect on a
   file save. (Note the standing H8 caveat: an idle desktop notices a config
   change on the next keypress.)
2. **Scale, not a boolean, is the underlying primitive.** `0.0` is reduced
   motion, `1.0` normal, `5.0` is the slow-motion setting every D-epic hand pass
   uses (D2 §10.5). One mechanism serves accessibility *and* the debugging
   workflow that has found more animation bugs than any test.
3. **No platform integration, and this is a verified absence.**
   `fuchsia.settings.Accessibility` was read: it carries `audio_description`,
   `screen_reader`, `color_inversion`, `enable_magnification`,
   `color_correction` and `captions_settings` — and **no reduced-motion field**.
   There is nothing to honour, so the config is the whole story. If the platform
   ever adds one, the seam is a single `set_motion_scale` call.
4. **Turning motion off mid-animation finishes what is running, immediately** —
   see §4. D1's original rule was that a scale change applies only to tweens
   started afterwards, which is right for `1.0 → 5.0` and wrong for the one
   case that matters: someone turning motion *off* is asking not to see motion,
   including the motion currently on screen.

## 4. The gap the audit found

`set_motion_scale` documents that "in-flight motion is left to finish rather
than snapped". For a person switching reduced motion **on**, that means the
animation they were objecting to keeps playing. It is a small window, but it is
precisely the moment the setting is for.

So: when the scale reaches zero, every live track is driven to its target
immediately. The next tick emits each at its endpoint with `done` set, which
routes through the *existing* completion path — so a closing window still
releases its viewport and a minimizing one still parks. Nothing about the
terminal semantics changes; only the frames in between disappear, which is the
whole request.

## 5. Performance / Security

None either way. Motion off strictly removes work: fewer ticks, fewer Flatland
calls, and B4's idle-to-zero property is untouched (a completed tween stops
being a redraw source).

## 6. Testing

Unit:

1. **Catalog-wide:** with the scale at zero, every D2 transition *and* D4's focus
   fade reaches its endpoint and reports `done` on the first tick — the whole
   catalog, so a new transition added later is covered by the same test only if
   it goes through `steps_for`, and is caught by it if it does not.
2. **Completion still fires:** `done` is set on that first tick, because D2's
   viewport release depends on it. This is the test that would catch a
   "skip the animation entirely" refactor leaking a viewport.
3. **Delay is scaled too**, not just duration.
4. **`enabled = false` ≡ `duration_scale = 0.0`**, and a negative scale clamps
   rather than running time backwards.
5. **§4:** turning the scale to zero while a tween is live finishes it on the
   next tick at its target value, with `done`.

On-FEMU:

- With `duration_scale = 0.0`, open/close/minimize/restore and focus changes are
  instant, and **B8's goldens still pass** — the same statement made with motion
  *on* in D2 §9.4, from the other side.
- Flip the value live from 0.0 back to 1.0 and motion returns without a restart.

## 7. Files

`render/animate.rs` (the §4 finish-on-zero), `wm.rs` (one call), `camellia.toml`
(the default and its documentation), plus tests. No FIDL, no new config key.

---

# 8. Build (2026-08-28) — built and unit-tested; FEMU pass outstanding

`fx test camellia_wm_tests`: **399 passed**. Four new tests, one behavioural
change, one config default corrected.

## 8.1 The audit's verdict

**`duration_scale` was already plugged into every animation**, as the task
assumed — with the single exception in §4. The three properties in §2 are what
make that true, and the reason the audit is written down rather than just
performed is that they are the things a future task can break: one animator, the
scale applied at `start` to duration *and* delay, and zero meaning
"instantaneous **and** `done`" rather than "skipped".

The one thing that is *not* covered, and should not be: **G4a's cursor
placement**. It is D7's resampler, not a tween, and it is not motion design — a
cursor that lags because reduced motion is on would be a bug, not an
accessibility feature. `pointer_resample = false` is its own switch.

## 8.2 The change: turning motion off finishes what is running

`Tweener::finish_all` (D6 §4), called from `load_config` when the scale reaches
zero. **The first implementation of it did not work, and the test is what said
so** — worth recording because the failure mode is invisible by inspection:

`finish_all` originally drove each track to its target with a zero duration,
which reads correctly and does nothing at all. lilt's `transition_internal`
guards on `self.value != new_value`, and a live track is *already* aimed at its
target — so "go there instantly" is a no-op and the original curve keeps
playing. The fix replaces each track's animation with a settled one at the
target, which is unambiguous: nothing is in progress, so the next tick reports
`done` and emits the endpoint.

The lesson generalises past lilt: **an API that no-ops on "you are already
heading there" cannot be used to change *how* you get there.**

## 8.3 The packaged `duration_scale` is deliberately 5.0, for now

`camellia.toml` ships `duration_scale = 5.0`, and after review that is a
**decision, not a leftover** (operator, 2026-08-28): the D epic is still being
built, an animation is about the frames *between* two states, and FEMU's ~11 Hz
frame signal makes a 200 ms transition unwatchable at 1.0. Slowing motion down
is what found three bugs in D2 in one sitting, and D3 and D5 will each want the
same pass.

The **code** default (`default_duration_scale()`) stays **1.0** — the value a
user should see, and what anyone running without this file gets.

Both are pinned by the packaged-config test, and pinning the *difference*
(rather than skipping the field) is the point: changing it in either direction
should be a decision someone makes on purpose. It must go back to 1.0 before
hardware bring-up (H0a) or a release; the assertion carries that note so
whoever gets there finds it.

That test has now caught three distinct things since C6b introduced it — the
resize button, the click tunables, and the shipped motion settings — which is a
decent argument for its existence: *the shipped config is an artifact, and
artifacts need tests too.*

## 8.4 FEMU checks

Only two, and both are cheap:

1. `duration_scale = 0.0` (or `enabled = false`) in `/data/camellia.toml`, then
   a session restart: opening, closing, minimizing, restoring and focus changes
   are **instant** — not fast, instant — and nothing flickers. Then run B8:
   `python3 testing/golden/golden_test.py` should still pass, which is the same
   statement D2 §9.4 made with motion *on*, from the other side.
2. ~~The §4 case~~ — **not worth performing**; see §8.5.

## 8.5 Changing the config mid-animation is not a supported workflow

The §4 behaviour (turning motion off finishes what is running) is **kept**, but
its acceptance check is withdrawn: the operator does not change `duration_scale`
part-way through an animation and does not intend to (2026-08-28). Recorded so
nobody re-derives the check later, or reads §4 as describing a workflow anyone
uses.

The code stays because it **costs nothing measurable**, which was the question
asked of it. `finish_all` has exactly one call site — inside `load_config`,
guarded by `motion == 0.0 && tweener.len() > 0` — so it cannot run on a frame
path, on an input path, or on any pass where motion is enabled. When it does
run it iterates the live tracks once (at most a handful) and replaces each
animation. There is no per-frame cost, no allocation in steady state, and
nothing for B4's idle-to-zero property to notice. Reverting it would remove a
correctness property (a scale of 0 means what it says) and buy no performance.

What the code *does* still earn is the invariant it protects: reduced motion is
**instant completion**, never a skipped transition. That property matters
whether or not anyone toggles it live, because it is what keeps a closing
window's viewport release on the same code path as an animated one.

Restoring 1.0 for a release is one line; the QA setting is the packaged default
for now (§8.3).
