# G7 — Settings edits: one ordered connection, commit on release, write-behind

Status: **done 2026-09-27** -- unit tests + two FEMU passes (§5). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) G7.

## 1. The defects

- **A slider made one manager call per drag step.** The Settings app's `F32`
  configuration rows and the two shadow-strength sliders sent
  `ConfigManager.Set` / `ThemeManager.SetShadow` from `on_change`. Each step
  made the provider re-derive, **rewrite its file** and republish, and for the
  theme every open libcosmic application restyled and repainted in full. A 2 s
  drag is on the order of a hundred steps.
- **Every call opened a new channel** (`client.rs`, `connect_to_protocol` per
  call). Calls on separate channels have no ordering guarantee at the
  provider, so the value that stuck after a fast drag was not guaranteed to be
  the one the slider stopped on.
- **The provider wrote synchronously on every change**, so even a bounded
  number of calls cost one write-then-rename each.

**Correction to the review.** The review also named the colour pickers. They
are not a storm: the `Message::Picker` handler ignores
`ColorPickerUpdate::ActionFinished` and sends only on `AppliedColor`, i.e. the
picker's Apply button. The spin buttons send one call per click, which is the
intended rate. The double-click slider has three stops and sends only when a
stop changes. So the two slider kinds above are the whole of the client half.

## 2. Design

### 2.1 Client: drafts (`camellia_settings_app/src/drafts.rs`, pure)

- A slider step stores a **draft** (`Message::Draft(key, value)`); the page
  shows the draft instead of the document's value. Nothing is sent.
- **Release** (`Slider::on_release` -> `Message::Commit(key)`) sends the one
  call.
- A change with **no release** -- iced's slider takes arrow keys while the
  cursor is over it, and those publish `on_change` only -- is sent once it
  has been **unchanged for 750 ms** (`SETTLE_MS`), checked every 250 ms
  (`iced::time::every`). The subscription exists only while an uncommitted
  draft exists, so an idle Settings window holds no timer. A drag that pauses
  for the settle time also commits, which is the live preview; a continuous
  drag sends nothing until it is released.
- A committed draft stays on screen until the provider publishes the document
  it produced (`Event::Config` retires config drafts, `Event::Theme` shadow
  drafts), so the slider does not snap back for the round trip. A draft still
  moving after a flush survives the publication of the flushed value. A failed
  call (`Done(Err)`) drops the committed drafts so the page shows the
  provider's truth again.
- `send_draft` routes the committed value through the existing `SetNum` /
  `ShadowOpacity` handlers, so the fragment formatting and the shadow merge
  exist once.

### 2.2 Client: one connection per manager (`client.rs`)

`config_manager()` / `theme_manager()` hold one proxy each in a thread-local on
the FIDL worker and reconnect only if it has closed. One channel means the
provider serves the calls in the order sent.

### 2.3 Provider: write-behind (`camellia_settings/src/persist.rs`)

`persist()`, `persist_library()` and `persist_theme()` only mark a document
dirty on a channel. One local task writes each dirty document once, **500 ms
after the first mark of a batch** (`write_atomically`, unchanged). The window
is fixed, not restarted by later marks, so a stream of edits is written at
most twice a second and the file is never more than 500 ms behind.
Publication to watchers is **not** delayed -- only the file.

Accepted risk: a component stopped inside the 500 ms window loses the last
change **on disk** (it was applied live). Settings are edited by a human; the
window is shorter than any path that restarts the provider.

## 3. Tests

- `drafts.rs` (5): a hundred steps commit once on release; a keyboard nudge
  is flushed and a late release then sends nothing; publication retires only
  its own kind of committed draft; an outstanding draft survives publication;
  a failure drops committed drafts only.
- `persist.rs` (3): a burst writes each document once; separate quiet periods
  each get a write; nothing marked means nothing written.

## 4. FEMU acceptance

In a host terminal: `ffx log --filter camellia_settings | grep -E "G6: (ConfigManager|ThemeManager)|G7: persisted"`.

1. Settings -> Appearance -> Animations -> Animation speed: drag the slider back and forth for ~2 s without pausing, release. Expect **one**
   `ConfigManager.Set` (plus one per pause of 750 ms or more) and **one**
   `G7: persisted .../config.ron` about half a second after release. The label
   follows the drag smoothly and the value that sticks is where you let go.
2. Appearance -> Shadows -> Strength (focused): same drag. Expect one
   `ThemeManager SetShadow` and one `persisted .../theme.ron`; open windows
   restyle once, not throughout the drag.
3. Hover a slider and press the arrow keys a few times: each run of presses
   lands within ~1 s of the last press as one call.
4. Restart the session: the dragged values persisted.
5. Spin buttons, toggles, dropdowns and the colour picker's Apply behave as
   before.

## 5. First FEMU pass (2026-09-27)

Toggles, spin buttons, dropdowns and the colour picker's Apply were unchanged.
The slider was bounded but still chatty: a ~12 s back-and-forth drag of
Animation speed produced **~45 `ConfigManager.Set` calls** (one every ~250 ms)
and **~23 writes** (one every ~500 ms). The client rule was the cause: the
first build flushed **every** outstanding draft on every 250 ms tick, so a
moving slider committed four times a second. Four times a second is not a
storm, but each call still republishes the configuration to the window manager
and every other watcher, and nothing needs that during a drag.

Retuned so a flush sends a draft only once it has been **still for 750 ms**:
a moving slider sends nothing until it is released or paused, and a keyboard
nudge still lands under a second after the last press. The flush now takes the
time as an argument (`Drafts::flush(now)`), and the tests pin both halves: a
slider moving every 16 ms is never flushed, and a nudge is flushed exactly at
the settle time.

The provider's 500 ms window behaved as designed (at most two writes a
second under a continuous stream). With the client fixed it sees one call per
drag, so it writes once.

**Second pass (2026-09-27):** a continuous drag now sends one call on release
and one write; the operator confirmed it. Closed.
