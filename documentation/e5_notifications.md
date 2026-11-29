# E5 — `camellia_notifications` + `camellia.notifications`

Toasts, a notification history, do-not-disturb, and the second of the four
shell-to-compositor FIDLs the protocol budget reserves. Built on libcosmic;
cosmic-notifications (GPL-3.0) and the freedesktop notification spec are the
behavioural references, not sources.

**Status:** design 2026-09-16; **phase 1 (FIDL + daemon + `notify-ctl`) built, unit-tested, and verified on FEMU by the operator the same day** (§12, §12.7). **Phase 2 (sticky popups) built, unit-tested and verified on FEMU 2026-09-18** (§13). **Phase 3 (the applet: bell + toasts) built and verified on FEMU by the operator 2026-09-18** (§14, close-out §14.9). **Phase 4 (the history popup + the gallery's sender row) built and verified on FEMU by the operator 2026-09-18** (§15, close-out §15.4). **Phase 5 (the B8 `toast` golden, the roadmap close-out) done 2026-09-18** (§16). **E5 is complete.**

---

## 0. What was verified first

Three premises were checked before anything was designed. Two hold and one is
false; the false one decides the topology.

**(1) A toast is a popup — holds, and it is the design.** A8 phase 3 built a
third view class whose whole job is "a small view the window manager places,
stacks above its parent, shadows, injects pointer events into, and fades"
(`layout/popup.rs`, `popup.rs`, `WindowSelf.CreatePopup`). Phase 4d then let
an **applet** open one, anchored to the applet's own rectangle through the
panel's `RegisterHostedSurface` (`camellia_clock_applet` does this today).
Every mechanism a toast needs — a Flatland view of exactly the card's size,
placement from an anchor and an offset, a drop shadow at the theme's popup
radius, pointer input, fade-in and fade-out, `Popup.Reposition` to move it —
already exists and has been QA'd. **What a popup lacks is only stickiness:**
`layout/popup.rs::dismiss_for_press` dismisses every popup on a press outside
it, and `DismissCause` also lists `Escape` and `WorkspaceSwitch`. A toast must
survive all three. That is the one WM change in E5 (§3.3).

**(2) The notification store cannot live in the applet — false premise,
decides the topology.** The roadmap's sketch ("history kept by the
notifications component") reads as one component. But an applet is a
dynamic child of the panel, itself a dynamic child of the WM's `#shell`
collection, and `cml` rejects a **protocol** routed from a collection
(`tools/lib/cml/src/validate.rs:5548`, `test_cml_offer_protocol_from_
collection_invalid`; only *services* aggregate). Senders live in `#elements`
and must reach `camellia.notifications` somewhere **static**. K3 hit the same
fact (a directory from a dynamic child could not reach the Settings app) and
took the same answer: the component that serves the protocol is a static
session child, like `camellia_settings` and `camellia_wallpapers`.

So E5 is a static **daemon** that owns the state, and one **applet** that
renders it twice — as toasts and as the history — over one protocol.

**(3) A popup's parent must be something that is never focused, dragged or
switched away — holds for the panel.** `popup.rs:600` dismisses a parent's
chains when the parent dies, loses focus, is dragged, animates, or leaves the
workspace. A toast anchored to a *window* would be dismissed by ordinary
desktop use; anchored to the **panel** (via the applet, phase 4d's hosted
resolution) none of those can happen, because a shell surface is on every
workspace, never focused, never moved. The applet is therefore the right
owner of a toast for a structural reason, not only a tidiness one.

---

## 1. Goals & Non-Goals

### Goals

- **A sender posts a notification and a toast appears** at the top-right
  below the panel, fades in, times out or is dismissed, and lands in the
  history. Senders are ordinary applications (`#elements`) and shell
  components alike.
- **The FIDL is complete from day one** (roadmap E5): urgency, actions,
  replace-by-id, timeout, app icon, close-by-sender, action/close feedback to
  the sender, do-not-disturb, and history list/dismiss/clear. Retrofitting
  actions or feedback later is protocol churn; defining them now costs a few
  table fields.
- **One applet**, `camellia_notifications_applet`, copied from
  `camellia_clock_applet`: a bell with an unread count in the bar, the
  toasts as sticky popups, and a history popup with clear and a DND toggle.
- **Motion:** the WM's existing popup fade, plus a stack that closes up
  through `Popup.Reposition` — its first consumer on device.
- **Scriptable QA:** `notify-ctl`, the `settings-ctl` shape, so a toast can be
  posted from the host with no input synthesis — which also makes a **B8
  golden of a toast** possible.

### Non-Goals

- **The freedesktop D-Bus interface, hints beyond `transient`/`resident`,
  sounds, images-by-pixels.** A notification's icon is a *name* from the
  routed `/icons` set (K1); a sender-supplied bitmap is a reserved table slot,
  not defined.
- **Persistent history.** Session-scoped, in the daemon's memory, per the
  roadmap. A restart clears it.
- **DND persistence and a Settings page.** DND is a session toggle in the
  daemon (decision 2, §11). Promoting it to a `camellia.settings` key is a
  follow-on with a known shape (G3's schema table).
- **Sender identity.** `app_name` is self-declared and unverifiable — the
  component framework gives a server no caller identity. Recorded as a
  known limitation (§6), not solved.
- **A keyboard path into a toast.** Popups never take focus (A8 §17); actions
  are pointer-only.
- **Toasts over a fullscreen window.** A popup sits immediately above its
  parent, so toasts live in the panel's `Top` band and a fullscreen window
  covers them (`attach_order`: `top < fullscreen < overlay`), as it covers the
  panel. That is COSMIC's behaviour too, and it is accepted rather than
  worked around: the notification still reaches the history.
- **The WM as a sender** ("window not responding"). One follow-on line once
  the protocol exists; deliberately not in the first landing so the fixture
  stays the CLI.
- **A slide-in.** The WM fades popups (A8 §17.6); a translation tween on the
  popup's transform is one `animate_property` call away and is left for the
  operator's slowed pass to decide whether the fade alone reads well.

---

## 2. Architecture & topology

```
  camellia_session
  |
  |-- camellia_notifications  (static child, eager, no view)      <- the DAEMON
  |     serves camellia.notifications.Notifier        (unprivileged)
  |     serves camellia.notifications.Notifications   (privileged)
  |     owns: active set, timers, history, DND, id allocation
  |
  |-- #elements ............ Notifier  ----->  daemon        (senders)
  |
  |-- camellia_wm
  |     |-- #shell
  |     |     |-- camellia_panel
  |     |           |-- #applets
  |     |                 |-- camellia_notifications_applet
  |     |                       Notifications.WatchActive / WatchHistory
  |     |                       WindowSelf.CreatePopup  (sticky) x N toasts
  |     |                       WindowSelf.CreatePopup  (normal) x 1 history
  |     |
  |     |-- popups: one Flatland view per toast, placed and shadowed by
  |         the WM, stacked immediately above the panel
  |
  |-- camellia_notifications_ctl (static, never eager)   <- notify-ctl namespace
```

### 2.1 Where a toast's pixels are

Each toast is **its own Flatland view**, minted by the WM. The applet calls
`popup::open(bell_koid, positioner)`; the WM answers `CreatePopup` with a
`ViewCreationToken`, creates and places the viewport, and parents it to the
panel's transform; the runtime's `window::open` claims the token (A8 phase
2's `create_window` path) and the applet draws an ordinary libcosmic window
into it — the card. The view is exactly the card's size, so **the WM's hit
test for the popup is the card**, and the windows beside and below it receive
their clicks untouched. A card's buffers exist only while it is on screen.

### 2.2 Why the daemon is separate, beyond the routing fact

- **The store outlives its renderer.** The panel's applet host relaunches a
  crashed applet; if it crashes mid-toast, the daemon's timers keep running
  and the notification still reaches the history. One component would lose
  the session's history to a rendering bug.
- **One truth, two readers.** The applet and `notify-ctl` both watch the
  daemon; `WatchActive` *is* what is on screen, `WatchHistory` *is* the list,
  and the applet's local state is only which popup shows which id.
- **The daemon is pure logic plus FIDL.** No Flatland, no fonts, no toolkit:
  a `LocalExecutor`, a `Store`, a `HangingGet` per watcher (the
  `camellia_settings` shape). Everything policy-shaped (expiry, replace, DND,
  caps) is a pure, unit-tested module.

### 2.3 Dataflow — a notification's life

```
 sender                daemon                      applet                 WM
   |  Notify(n)           |                           |                     |
   |--------------------->| id = alloc()              |                     |
   |<---- id -------------| store.insert(id, n)       |                     |
   |                      | timer(id, timeout)        |                     |
   |                      |-- WatchActive answers --->| popup::open(sticky) |
   |                      |                           |-- CreatePopup ----->| view, place, fade in
   |                      |                           |<-- token -----------|
   |                      |                           | window::open(card)  |
   |                      |                           |                     |
   |                      |    [press on the card: G4 -> WM -> popup view]  |
   |                      |<-- InvokeAction(id,key) --|                     |
   |<- WatchEvents:       | store.close(id, ACTION)   |                     |
   |   ActionInvoked      |-- WatchActive answers --->| Popup.Dismiss ----->| fade out, OnDismissed
   |   Closed(ACTION)     |   (id gone)               | drop the view       |
   |                      |-- WatchHistory answers -->| unread + 1 on bell  |
   |                      |                           | Reposition the rest | stack closes up
```

Expiry is the same path with the daemon's timer in place of the press; a
dismissal the same from the card's close control; the sender's `Close(id)`
the same from the left.

### 2.4 What each piece owns

| Piece | Owns | Does not own |
|---|---|---|
| daemon | ids, the active set and its order, timers, replace-by-id, DND, history (cap, unread), per-sender event queues | pixels, placement |
| applet | one sticky popup per visible toast, the card view, the bell, the history popup, hover-pause reporting | timers, what is showing |
| WM | popup placement, stacking, shadow, fade, pointer injection (all existing); **stickiness** (new) | anything about notifications |

The WM never learns what a notification is. Its one new concept is a popup
that outlives an outside press.

---

## 3. Protocol design: `camellia.notifications`

`fidl/camellia.notifications/notifications.fidl`. Two protocols, split on the
privilege boundary the way `camellia.window` splits `WindowSelf` from
`WindowManager`: **routing is the boundary, not a runtime check.**

### 3.1 Types

```fidl
library camellia.notifications;

using zx;

const MAX_SUMMARY uint32 = 256;
const MAX_BODY uint32 = 2048;
const MAX_APP_NAME uint32 = 128;
const MAX_ICON_NAME uint32 = 128;
const MAX_ACTION_KEY uint32 = 64;
const MAX_ACTION_LABEL uint32 = 64;
const MAX_ACTIONS uint32 = 4;
const MAX_ACTIVE uint32 = 32;
const MAX_HISTORY uint32 = 100;
const MAX_EVENTS uint32 = 64;

/// The well-known action key a press on the card's body invokes.
const DEFAULT_ACTION_KEY string = "default";

type Urgency = flexible enum : uint8 {
    LOW = 0;
    NORMAL = 1;
    CRITICAL = 2;
};

type Action = table {
    1: key string:MAX_ACTION_KEY;
    2: label string:MAX_ACTION_LABEL;
};

/// What a sender posts. `summary` is the only required field.
type Notification = table {
    1: summary string:MAX_SUMMARY;
    2: body string:MAX_BODY;
    3: app_name string:MAX_APP_NAME;
    /// A name from the routed `icons` set (K1); rendered by libcosmic by
    /// name, so an unknown name renders nothing, as everywhere else.
    4: app_icon string:MAX_ICON_NAME;
    5: urgency Urgency;
    /// Shown as buttons on the card, in order; the `default` key is not
    /// drawn but is invoked by a body press. A card with no `default` action
    /// is dismissed by a body press instead.
    6: actions vector<Action>:MAX_ACTIONS;
    /// Absent: the daemon's default for the urgency. `0`: never expires.
    7: timeout_ms uint32;
    /// Replace the notification with this id (from an earlier `Notify` on
    /// the same connection) in place: same card, same stack position,
    /// timer restarted. An unknown or foreign id is treated as absent.
    8: replaces_id uint32;
    /// Do not keep it in the history once closed (a progress tick, a volume
    /// change). freedesktop's `transient` hint.
    9: transient bool;
    /// Keep the card after an action is invoked; only `Close`, expiry or
    /// dismissal remove it. freedesktop's `resident` hint.
    10: resident bool;
};

type CloseReason = flexible enum : uint8 {
    EXPIRED = 1;
    DISMISSED = 2;
    CLOSED_BY_SENDER = 3;
    ACTION_INVOKED = 4;
    /// The daemon dropped it: the active-set cap, or it is shutting down.
    EVICTED = 5;
    /// Do-not-disturb sent it straight to the history; it was never shown.
    SUPPRESSED = 6;
};

/// Feedback to a sender about one of its own notifications.
type NotificationEvent = flexible union {
    1: action_invoked struct {
        id uint32;
        action_key string:MAX_ACTION_KEY;
    };
    2: closed struct {
        id uint32;
        reason CloseReason;
    };
};

type NotifyError = flexible enum {
    /// `summary` missing or empty.
    INVALID = 1;
    /// Too many active notifications from this connection.
    TOO_MANY = 2;
};
```

### 3.2 The two protocols

```fidl
/// Unprivileged: every application and every shell component. Ids are
/// allocated by the daemon and are unique for the session; a connection
/// only ever hears about, and may only close or replace, its own.
@discoverable
closed protocol Notifier {
    strict Notify(struct {
        notification Notification;
    }) -> (struct {
        id uint32;
    }) error NotifyError;

    /// Withdraw a notification. Unknown or foreign ids are ignored.
    strict Close(struct {
        id uint32;
    }) -> ();

    /// Hanging get over this connection's own events, oldest first. The
    /// first call answers immediately (possibly empty); later calls park
    /// until there is something new; a second call while one is parked
    /// closes the channel. Events a sender never collects are dropped past
    /// MAX_EVENTS, oldest first -- a sender that does not watch pays nothing.
    strict WatchEvents() -> (struct {
        events vector<NotificationEvent>:MAX_EVENTS;
    });
};

type ActiveNotification = table {
    1: id uint32;
    2: notification Notification;
    /// Zircon monotonic, for the card's own relative time.
    3: posted_at zx.Time;
};

type HistoryEntry = table {
    1: id uint32;
    2: notification Notification;
    3: posted_at zx.Time;
    4: closed_at zx.Time;
    5: reason CloseReason;
    /// Not yet seen in the history popup.
    6: unread bool;
};

type ActiveSnapshot = table {
    /// Newest first: index 0 is the top card.
    1: active vector<ActiveNotification>:MAX_ACTIVE;
    2: do_not_disturb bool;
};

type HistorySnapshot = table {
    /// Newest first.
    1: entries vector<HistoryEntry>:MAX_HISTORY;
    2: unread uint32;
    3: do_not_disturb bool;
};

/// Privileged: routed to `#shell` and by the panel onward to `#applets`,
/// never to `#elements`. A holder sees every application's notifications
/// and can dismiss them, which is a shell capability.
@discoverable
closed protocol Notifications {
    /// Hanging gets, `camellia.window` semantics.
    strict WatchActive() -> (ActiveSnapshot);
    strict WatchHistory() -> (HistorySnapshot);

    /// The user closed the card. Moves it to the history as DISMISSED.
    strict Dismiss(struct {
        id uint32;
    }) -> ();
    /// The user pressed an action or the card's body. The sender hears
    /// `action_invoked`; unless the notification is `resident` it then
    /// closes with ACTION_INVOKED.
    strict InvokeAction(struct {
        id uint32;
        action_key string:MAX_ACTION_KEY;
    }) -> ();
    /// The card is on screen: start its expiry timer (§14.8). Until then a
    /// notification never expires.
    strict MarkShown(struct {
        id uint32;
    }) -> ();
    /// The pointer is over the card: pause its expiry (`true`) or resume it
    /// (`false`). Idempotent.
    strict SetHovered(struct {
        id uint32;
        hovered bool;
    }) -> ();

    strict RemoveFromHistory(struct {
        id uint32;
    }) -> ();
    strict ClearHistory() -> ();
    /// Everything currently in the history is now read.
    strict MarkHistoryRead() -> ();
    strict SetDoNotDisturb(struct {
        enabled bool;
    }) -> ();
};
```

**Why the applet does not run the timers.** `WatchActive` is the single
statement of what is on screen; if the applet owned expiry, "what is showing"
would have two authorities (D2 §8.1's hazard, in a protocol), and an applet
restart would resurrect every card. `SetHovered` is the cost of that choice:
one round trip on enter and one on leave, only while a card exists.

**Why events are a hanging get and not FIDL events.** Every watch in Camellia
is a hanging get with the same three-line contract (`camellia.window`,
`camellia.settings`), the runtime's shell bridge already pumps that shape,
and a sender that never calls `WatchEvents` costs the daemon nothing beyond a
bounded queue. Events would push at every sender whether or not it cares.

**Why ids are per-daemon and ownership is per-connection.** A sender can
`Close` or `replaces_id` only an id it was given on the same channel; the
daemon keys ownership by connection, the only identity it has. A foreign id
is *ignored*, not an error, so a sender cannot probe which ids exist.

### 3.3 The one `camellia.window` change: a sticky popup

```fidl
type Positioner = table {
    // ... 1-6 as today ...
    /// A8 phase 3 dismisses a popup on a press outside its chain, on Escape
    /// and on a workspace switch (the menu contract). A sticky popup survives
    /// all three: it goes only when its client asks (`Popup.Dismiss`), drops
    /// the view, or its parent goes away. For a toast, which must outlive
    /// every click the user makes elsewhere. Default false.
    7: sticky bool;
};
```

**WM side.** `PopupTree` entries carry the flag; `dismiss_for_press` excludes
sticky entries from its result (both branches — a press *inside* a normal
popup dismisses sibling popups not on its path, and a sticky sibling must
survive that too); the `Escape` and `WorkspaceSwitch` causes skip them;
`ParentGone` and `ClientRequest` do not. `hit`, stacking, the shadow, the
fade and injection are untouched — a sticky popup is a popup in every other
respect, so it is a flag on an existing entry rather than a kind.

One consequence worth stating: a press **on a toast** still dismisses the
history popup (a normal popup not on the toast's path). That is correct — it
is a click elsewhere from the history's point of view.

`Popup.Reposition` (built in phase 3, never run on device) is what closes the
stack up when a card leaves; E5 is its first consumer.

---

## 4. The applet: `camellia_notifications_applet`

`camellia_clock_applet` copied — `bootstrap_as(SurfaceRole::ShellSurface)`,
`cosmic::app::run`, E2 §9's flag block, `RegisterHostedSurface` done by the
panel — with three parts.

### 4.1 The bell

`notification-symbolic`, or `notification-new-symbolic` with a count badge
(`9+` past nine) when `unread > 0`, `notification-disabled-symbolic` under
DND. Configured in the panel's applet list beside the clock
(`EmbedApplet { name, url }`); the panel offers
`camellia.notifications.Notifications` onward to `#applets`, the first new
capability in that offer block since 4b.

### 4.2 Toasts

The applet reconciles each `ActiveSnapshot` against its map
`id -> (popup_koid, window id)`:

- **Arrival:** `popup::open(bell_koid, positioner)` with `sticky = true`,
  then `window::open` for the card (A8 §17.1's "two adjacent statements").
  The positioner anchors to the bell's rect, gravity `BOTTOM_LEFT` so the
  card's right edge aligns under the bell with `bar_menu_gap()`, and
  `offset.y` = the card's slot in the stack (index x (card height + gap)).
  The WM's constraint adjustment slides it inside the work area if the bell
  is near the screen edge.
- **Departure:** `Popup.Dismiss`; the WM fades it out and sends
  `OnDismissed`; the applet drops the view then. **Not** dropping the view
  first — that is the instant-vanish case `Popup.Dismiss`'s doc warns about.
- **Stack close-up:** every remaining card gets `popup::reposition` with its
  new slot.
- **Replace:** the same popup keeps its slot; the card's content changes.
- **Cap:** at most **3** cards; the snapshot's fourth and later wait in the
  daemon and open as the top three thin out. Newest on top (decision 3).

Each card is a libcosmic window: `container` at `radius_m` (E2 §14: the WM
cuts the popup's shadow at `popup_corner_radius` = `radius_m`, so the client
must round at the same value or C6 §10's crescent returns) in
`applet::popup_container`'s surface colours, an icon column, `text::heading`
summary, `text::body` body, an action row of `button::standard`, a close
control top-right. CRITICAL cards carry an accent-coloured left rule; LOW
cards no icon column. Card size **380 x content** logical px; the height is
derived from the content by the applet before `open` (the positioner needs a
size), and a body longer than four lines is truncated.

### 4.3 Pointer

G4 injects into a popup view like any other (a popup is in
`injection_view_refs`); libcosmic's own hover and press handling do the rest.
Body press sends `InvokeAction(id, "default")` when declared, else
`Dismiss(id)`; the close control always `Dismiss`; action buttons
`InvokeAction(id, key)`; `mouse_area` enter/leave send `SetHovered`. All are
`shell::run_on_worker` jobs against one `Notifications` proxy held on the
worker (G6's pattern); `WatchActive` and `WatchHistory` are
`Request::WatchNotifications` loops answering
`ShellEvent::NotificationsActive` / `NotificationsHistory` (§9).

### 4.4 The history popup

A press on the bell opens a **normal** (non-sticky) popup, phase 4d's path
unchanged: a header row (title, DND toggle, Clear), then the history as
`Button::AppletMenu` rows — icon, summary, body (one line, ellipsized),
relative time — each with its own remove control. Opening it sends
`MarkHistoryRead`. `MAX_POPUPS_PER_APP = 8` leaves room for three toasts,
the history and slack.

---

## 5. Motion

The WM's popup fade (A8 §17.6, D1's `animate_property` on the popup's
opacity) covers arrival and departure; `Reposition` moves survivors, and
whether that move should tween rather than jump is a D1 call on the popup's
transform, decided by the operator's slowed pass. With
`animations.duration_scale = 0` (D6) every fade completes on its first tick.
**Nothing in the applet ticks:** it has no subscription beyond the shell
bridge, so a resting desktop with no toast presents nothing from it (B10's
idle property; the panel's clock remains the one standing animation).

---

## 6. Security threat model & sandboxing

**Capabilities.**

| Component | Uses | Offered to it by |
|---|---|---|
| `camellia_notifications` (daemon) | `fuchsia.logger.LogSink`, `fuchsia.inspect` | session |
| `#elements` | `camellia.notifications.Notifier` | session, `from: "#camellia_notifications"` |
| `camellia_wm` | `Notifier`, `Notifications` — **only to offer onward** into `#shell`; the WM never connects | session |
| `#shell` (panel) | `Notifier`, `Notifications` | WM |
| `#applets` | `Notifications`, `WindowSelf` (existing) | panel |
| `camellia_notifications_ctl` | `Notifier`, `Notifications` | session, never eager |

`Notifications` is never offered to `#elements` — the privilege boundary is
the routing decision, the same shape as `WindowManager`. `Notifier` reaches
`#shell` so a shell component can post (the WM-as-sender follow-on needs the
same route).

**Threats considered.**

- *A sender floods.* Per-connection cap on active notifications
  (`TOO_MANY`), a global `MAX_ACTIVE` with oldest-LOW eviction, string
  lengths bounded by the FIDL, `MAX_HISTORY` ring. A sender that dies keeps
  its active notifications (§12.1) and loses only its event queue. The
  applet's three-card cap bounds the popups a flood can open.
- *A sender impersonates another app.* `app_name`/`app_icon` are
  self-declared; there is no caller identity to check them against. Known
  limitation; the daemon logs the connection's koid with each `Notify` so a
  dispute can be attributed from the log.
- *A sender closes or replaces someone else's notification.* Ownership is
  per-connection; foreign ids are ignored.
- *A sticky popup that never goes away.* Only a shell component can open
  one? **No** — `Positioner` is on the unprivileged `WindowSelf`, so an
  application could open a sticky popup of its own. It would still be
  dismissed by `ParentGone`, and its parent is the app's *window*, which is
  dismissed by focus loss, drags and workspace switches (§0.3) — those causes
  are deliberately **not** exempted. A sticky popup is therefore only
  persistent when hung off a shell surface. Documented on the field.
- *The applet crashes.* The panel's applet host relaunches it; every toast
  popup goes with it (`ParentGone`-equivalent: the view dies), and the
  relaunched applet re-opens the daemon's active set from its first
  `WatchActive`. Nothing is lost.
- *The daemon crashes.* A static eager child; restarted on next connection.
  History is lost (session-scoped by design); the applet's watch channels
  close, it dismisses its toasts and reconnects (the request loop retries like
  `WatchWorkspaces`).

---

## 7. Performance impact

- **Idle is zero.** No timers exist in the daemon when the active set is
  empty; the applet has no tick; a resting desktop presents nothing new.
- **Per notification:** one `Notify` round trip, one `WatchActive` reply, one
  `CreatePopup` + `window::open` (a view and a sysmem collection of
  ~380 x ~120 x 4 x 3 buffers, about 550 KB at scale 1.0, freed on
  dismissal), one `WatchHistory` reply at close, one `WatchEvents` reply if
  the sender watches, `SetHovered` on enter/leave, and one `Reposition` per
  surviving card when the stack closes up. Nothing per frame. Allocation is
  per toast, not per event — bounded by the three-card cap.
- **Daemon memory:** at most `MAX_ACTIVE + MAX_HISTORY` notifications,
  bounded by the FIDL string maxima (~3 KB each worst case).
- **Raster:** the card is a libcosmic window with B17 damage; a hover
  highlight repaints the button, not the card.
- **Hit path:** one popup entry per visible toast in `PopupTree::hit`, no
  new allocation.

---

## 8. Testing

### Pure (host)

- **Daemon `store.rs`:** insert/replace/close ordering, per-urgency default
  timeouts, `timeout_ms = 0` never expires, DND routes LOW/NORMAL straight to
  history and lets CRITICAL through, `transient` skips history, `resident`
  survives an action, per-connection ownership (foreign close ignored),
  active-set eviction order, history cap, unread accounting, event queue cap.
  Time is injected, so expiry is tested without sleeping.
- **WM `layout/popup.rs`:** a sticky entry survives an outside press, survives
  a press inside a normal sibling, is included in `chains_rooted_at`, and
  is dismissed by `ClientRequest`; a normal sibling is still dismissed by a
  press on the sticky one.
- **Applet `stack.rs`:** reconciliation of `ActiveSnapshot` against the popup
  map — arrivals, departures, replace keeps its slot, the three-card window,
  and the slot -> positioner arithmetic.
- **Applet `history.rs`:** relative-time formatting, badge text, every row
  has icon + summary (E2 §11's rule).

### On device (FEMU)

1. `notify-ctl notify --summary "Hello" --body "..."` — a card fades in
   under the bell, times out at 5 s, and `notify-ctl history` lists it as
   `EXPIRED`.
2. **Stickiness:** with a card showing, click a window, press Escape, switch
   workspace (`Mod+2`); the card stays. Open the system menu; the card stays
   and the menu works. Click the card; the menu closes.
3. Close control dismisses; `history` shows `DISMISSED`. An action button
   fires `ActionInvoked` on a watching `notify-ctl watch` and closes the card.
4. `--replaces-id` updates a card in place; `--timeout 0` never expires;
   `--urgency critical` shows under DND while `normal` does not.
5. Three posted at once show three, newest on top; a fourth waits and appears
   as one leaves; the survivors close up (`Reposition`'s first run).
6. The bell's badge counts unread; opening the history lists them and clears
   the badge; Clear empties the list; the DND toggle round-trips.
7. `ffx component stop` the applet with two cards showing; both vanish; the
   relaunched applet re-opens both from `WatchActive`.
8. **Idle settles:** after the last card leaves, `presents_total` on the
   applet and the WM are frozen (B10).
9. **B8:** the existing ten crops unchanged. A new `toast` scenario posts one
   `--timeout 0` notification through `notify-ctl` and crops the card — the
   first golden of a popup, made possible by a sender that needs no input.
10. A slowed pass at `duration_scale = 5.0` by the operator (D2 §10.5's
    standing rule): fade-in, close-up, fade-out, a replace with no fade — and
    the decision whether close-up should tween.

---

## 9. Files

```
fidl/camellia.notifications/
  BUILD.gn
  notifications.fidl                     §3.1-3.2
fidl/camellia.window/window.fidl         Positioner.sticky (§3.3)

camellia_notifications/                  the daemon (static session child)
  BUILD.gn, meta/camellia_notifications.cml
  src/main.rs                            serve both protocols, LocalExecutor
  src/store.rs                           pure: the model (§8)
  src/service.rs                         FIDL plumbing, hanging gets, timers

camellia_notifications_applet/           copied from camellia_clock_applet
  BUILD.gn, meta/camellia_notifications_applet.cml
  src/main.rs                            bell, popups, update/view
  src/stack.rs                           pure: reconciliation + positioners
  src/card.rs                            the toast view
  src/history.rs                         pure: row model, relative time

camellia_notifications_ctl/              notify-ctl, the settings-ctl shape
  BUILD.gn, meta/..., src/main.rs        notify / close / watch / history /
                                         dismiss / clear / dnd

winit_fuchsia_runtime/src/shell.rs       Request::WatchNotifications,
                                         ShellEvent::{NotificationsActive,
                                         NotificationsHistory}
winit_fuchsia_runtime/src/window_loop.rs pump the two loops on the worker
winit_fuchsia_runtime/src/popup.rs       Positioner.sticky passthrough

camellia_wm/src/layout/popup.rs          sticky entries and the three causes
camellia_wm/src/popup.rs                 carry the flag from CreatePopup
camellia_wm/meta/camellia_wm.cml         offer both protocols to #shell
camellia_panel/meta/camellia_panel.cml   offer Notifications to #applets
camellia_panel/src/main.rs               embed the applet
session/meta/camellia_session.cml        the daemon + ctl children; routes
```

---

## 10. Phasing

Sliced so each phase is visible and the daemon is exercised before any UI
depends on it.

1. **FIDL + daemon + `notify-ctl`.** `notify --summary` returns an id;
   `history` lists it after expiry; `watch` sees the events. Pure tests for
   the store. No pixels.
2. **Sticky popups in the WM**, unit-tested in `layout/popup.rs`, and
   exercised on device by giving the clock applet's date popup a temporary
   `sticky` flag — one line, reverted — before the applet exists, so a
   stickiness bug is a WM bug and not an applet one.
3. **The applet: bell + toasts.** FEMU items 1-5, 7, 8, 10.
4. **The history popup**, item 6, and the gallery's "Send test notification"
   row.
5. **B8 scenario** (item 9) and close-out.

---

## 11. Decisions taken (2026-09-16)

Answered by the operator; the design above is written to them:

1. **Toasts are popups opened by the panel's notifications applet**, not a
   shell surface of their own. The applet is copied from the clock applet and
   the panel offers `Notifications` onward to `#applets`.
2. **DND lets CRITICAL through**; LOW/NORMAL go straight to history. DND is
   session-scoped in the daemon, off at boot.
3. **Top-right under the bell, newest on top, 3 visible, hover pauses
   expiry.**
4. **`notify-ctl` is the fixture**, plus a "Send test notification" row in
   `cosmic_gallery_app` for the in-app path (phase 4).

Defaults chosen here, open to veto before the build:

5. **Timeouts:** LOW and NORMAL 5 s, CRITICAL never (freedesktop's
   convention; GNOME and COSMIC both do this).
6. **Body press** invokes the `default` action if declared, else dismisses.
7. **A fullscreen window covers toasts** (§1 non-goals); they still reach the
   history.
8. **Card width 380 logical**; spacing from `theme::spacing()`, not
   constants.
9. **Arrival and departure use the WM's existing fade**; a slide or a tweened
   close-up is decided by the slowed pass, not up front.

---

## 12. Phase 1 build design + results (2026-09-16)

FIDL, daemon and `notify-ctl`, per §10. Three things changed against the
design while building, and one reinforced it.

### 12.1 A notification outlives its sender's connection

§6 said a sender that dies has its notifications closed `EVICTED`. That would
have made the fixture useless on the first run: `notify-ctl notify` posts and
**exits**, and under that rule its toast would be gone before `WatchActive`
answered. freedesktop has the same shape (`notify-send` exits immediately),
so the rule is now: closing the channel drops only the undelivered
**events**; the notification stays until expiry, dismissal or an action.
Ownership still lives with the connection -- nobody else can `Close` or
replace it -- which is exactly what you want from a fire-and-forget sender.
`Store::drop_conn` is the one line, and a test pins it.

### 12.2 `SUPPRESSED` is its own close reason

A notification DND sends straight to the history needs a reason, and every
existing one lies: it did not expire, nobody dismissed it. The sender is told
`closed(SUPPRESSED)` too, so an application can tell "shown and ignored" from
"never shown". Sixth variant on a flexible enum; free.

### 12.3 One timer, poked

The daemon holds **at most one** `fasync::Timer`, armed at
`Store::next_deadline()` and rebuilt whenever a mutation pokes it through an
unbounded channel -- B11's trim timer and the runtime's process-wide deadline
(`lib.rs::earliest_deadline`) are the same shape. With nothing timed there is
no timer at all, so an idle daemon holds no wakeups. `Timer` is not `Unpin`
(B11 §7 found this too), so it is boxed before `select!`.

### 12.4 The store is pure over `i64` nanoseconds

`Nanos = i64` rather than `zx::MonotonicInstant`, so every policy test runs
with an injected clock and no sleeping: expiry, the hover pause keeping the
*remaining* time across a resume, replace restarting the timer, eviction
picking the oldest of the lowest urgency, and the two caps. Twenty tests, all
green on FEMU (`fx test camellia_notifications_tests`).

### 12.5 Routing, as built

`camellia_session.cml`: the daemon is a static eager child beside
`camellia_settings`; `Notifier` goes to `#elements`; both halves go to
`#camellia_wm` (to offer onward) and `#camellia_notifications_ctl`.
`camellia_wm.cml`: both halves offered from `parent` to `#shell`. The panel's
onward offer to `#applets` is phase 3's. **The WM connects to neither**, which
is the same "only to offer onward" shape as the settings managers.

### 12.6 Smoke test on FEMU

After `ffx session restart` (a new static child needs one), through
`notify-ctl`: posted `#1` (normal, two actions) and `#2` (critical,
`--timeout 0`); `active` listed both newest first; `#1` had **expired into
the history** by the next call while `#2` stayed; `invoke 2 default` closed
it `ActionInvoked`; under `dnd on` a normal post went straight to the
history as `Suppressed` and a critical one showed; `read` zeroed `unread`;
`dismiss`, `clear` and `dnd off` all round-tripped. Every result matched the
store's unit tests, which is the point of the split: the FIDL half has
nothing to decide.

**Not yet exercised on device:** `WatchEvents` delivery to a live sender
(`notify --watch` needs a second `explore` to drive it -- a manual item), the
hanging-get park/answer path under a real watcher (`watch active` is the
manual item; the applet is its real consumer), and `SetHovered` beyond the
unit tests.

### 12.7 Phase 1 close-out (2026-09-16)

The operator ran the manual list (§12.6's eight items) on FEMU and every
path behaved: post/expire, critical and `--timeout 0` never expiring,
`--watch` printing `action` then `closed(ActionInvoked)` when a second shell
invoked the action, `watch active` answering only on change, the hover pause
holding a card past its deadline and releasing it with the remaining time,
DND suppressing normal and passing critical, and read/remove/clear. Phase 1
is closed; the daemon and its protocol are the fixed point the applet
(phases 3-4) and the sticky popup (phase 2) build against.

---

## 13. Phase 2 build + close-out: the sticky popup (2026-09-18)

`Positioner.sticky` (field 7 of the `camellia.window` table), and nothing
else in the WM. Four things worth recording.

**(1) It is a flag on an entry, not a kind.** `PopupTree::Entry` carries
`sticky`, set once by `insert_with` at `CreatePopup`. Placement, stacking,
the shadow, the fade, injection and `Reposition` are untouched -- a sticky
popup is a popup in every respect but three dismissals. `Reposition`
re-decodes the whole table, so the WM **carries the creation-time value over
whatever the new table says**; otherwise a client that repositions with a
default positioner would silently un-stick its toast, and the tree and the
`PopupSurface` would disagree.

**(2) Both branches of `dismiss_for_press` exempt it, and only one direction
is symmetric.** A press outside everything spares the toast; a press inside a
menu beside it spares the toast too (the toast is on nobody's path, and the
old code would have dismissed it as a sibling). But a press *inside* the toast
keeps only the toast's own path, so a menu beside it closes -- which is
exactly a click elsewhere from the menu's point of view. Tested both ways.

**(3) `dismiss_all_popups` now means "every non-sticky popup".** Escape and
the workspace switch are its only callers. `ParentGone`, `ParentUnfocused`,
`ParentMoved` and `ClientRequest` are deliberately **not** exempted, which is
what keeps an application's sticky popup from being persistent: its parent is
a window, and windows lose focus. Hung off a shell surface none of those can
fire, and that is where a toast lives (§0.3).

**(4) Proven on device with a one-line temporary flag**, reverted before the
commit: the clock applet's date popup was made sticky, and the operator
confirmed it survived a click on the desktop and on a window, `Escape`, a
`Mod+2`/`Mod+1` round trip, and the system menu opening beside it -- while a
click on the date popup closed the system menu, the clock's own second click
dismissed it with the normal fade, and an ordinary popup still closed on an
outside click and on `Escape`. Six pure tests in `layout/popup.rs` pin the
same matrix. No phase 3 code yet exists, so this is the WM's half of E5
proven in isolation, as §10 intended.

---

## 14. Phase 3 build design + results: the applet, bell and toasts (2026-09-18)

`camellia_notifications_applet`: `stack.rs` (pure), `client.rs` (the FIDL
bridge), `card.rs` (the view), `main.rs` (the app). Plus the panel's applet
host generalised from one hard-coded slot to a name-keyed pair, and the
panel's onward offer of `Notifications` to `#applets`.

### 14.1 The runtime needed no change

§9 listed `Request::WatchNotifications` / `ShellEvent::Notifications*` in the
runtime. Not built: G6's `client.rs` shape -- `shell::run_on_worker` for the
watch loops and every verb, one `mpsc` drained by a `Subscription` that
borrows its receiver per poll -- carries the applet's own protocol on the
*general* bridge, and the runtime stays ignorant of notifications. The
shell-bridge enums are for verbs the runtime itself must act on (embedding,
placing); a protocol the application alone consumes belongs to the
application.

### 14.2 One open per pass, by construction

A popup is claimed by **adjacency** -- `popup::open` then the very next
`window::open` (A8 §17.1) -- and both are FIFO queues, so opening three
toasts in one `update` would pair correctly *today* and depend on an
ordering nobody promised. `stack::plan` therefore returns at most **one**
`open`; the applet opens it, waits for the window's spawn task
(`Message::Opened`), and plans again. A burst of four posts opens four
cards in four passes, ~10 ms apart, invisible on screen.

### 14.3 The daemon is the only authority for presence

Every card interaction -- close control, body press, action button, hover --
is a fire-and-forget verb on the daemon and **changes nothing locally**. The
card leaves when the next `WatchActive` says it is gone. That is what makes
`notify-ctl dismiss` and a click on the card indistinguishable to the applet,
and what lets a dismissal from *anywhere* (a future dock, the WM) look the
same. The one local state is which popup shows which id.

### 14.4 The visible cap is first-come, not newest-wins

§4.2 said "at most 3; the rest wait". Two readings: newest-wins (a fourth
arrival evicts the oldest visible card, which then *reappears* when a newer
one leaves) or first-come (the fourth waits for a slot). Built first-come:
a card that is on screen stays on screen until it closes, and the newest
*waiting* card opens when a slot frees -- at the **top**, since slot order is
active order. Eviction-then-return would read as a bug.

### 14.5 The card is sized before it is laid out, so the view fits the model

A positioner needs a size, and iced lays out only after the window exists.
`stack::card_height` is a row-by-row model (header 24, summary 24, body
lines 20, action row 32, gaps 4, padding 12, slack 6) and `card.rs` uses the
**same constants** as explicit row heights and line height, so the two
cannot drift independently. The first device pass had the model short by a
header row (an icon button is 24-32 px, not the 16 of its glyph) and the
body and buttons were clipped off the bottom; `button::icon(..).extra_small()`
plus the explicit rows fixed it. A long body wraps at ~48 chars and is capped
at four lines.

### 14.6 What the device pass showed

Through `notify-ctl`, screenshots decoded with B8's `pngio`:

- A toast hangs under the bell, right-aligned to it, with the popup shadow
  and `radius_m` corners; `Gravity::BottomLeft` on the applet's bottom-right
  anchor is the right pair.
- **Three cards stack newest on top; a fourth waited**, and when the third
  expired at 12 s the fourth opened at the top and the bell switched to
  `notification-new-symbolic` with a `1` badge.
- `dismiss` and `invoke` from the shell side each produced `toast N leaving`
  -> `popup closing; waiting for its fade` -> `dismissed (at our own
  request)`: the fade path, not the instant-vanish one.
- **Idle holds with a toast on screen**: the applet's and the WM's
  `presents_total` both frozen across 30 s.
- Two visual defects, both fixed the same pass: the CRITICAL accent rule sat
  at the card's edge and poked past the rounded corners (the border is a
  style, not a clip) -- now inside the padding with `radius_xs`; and the
  header-row height (§14.5).
- One non-defect worth knowing: an icon name absent from the packaged set
  renders as a **dot**, not blank (libcosmic's missing-icon fallback), so a
  sender's typo is visible after all -- as a dot.

### 14.7 Deliberately not in phase 3

The bell press logs (the history popup is phase 4); `Event::History` feeds
only the unread count and the DND flag. `SetHovered` is wired but its pause
is verifiable only with a mouse. No animation beyond the WM's fade;
`Reposition` on close-up jumps (§5's slowed-pass decision still open).

### 14.8 The operator's pass: two findings, both fixed (2026-09-18)

Items 1-7 of the manual list passed. Two things came out of it.

**A click on a toast also clicked the window under it.** The toasts hang
at the top-right under the panel -- exactly where a maximized libcosmic
window's own header controls sit -- and a body click on a card minimized the
window beneath. Not the applet's routing: the press went to the popup, the
card asked for its dismissal **on press**, and the WM's `dismiss_popups`
called `router.forget(popup)`, which set the press latch to `None` while the
button was still down. Every following sample was then routed **by
position** into the CSD window: an `Add` at button mask 1 (which the runtime
decodes as a press transition), then the release -- a complete click on the
minimize button that the window never saw begin. C6a §5.3 names exactly this
hazard for `take_over` ("merely clearing the latch lets the next sample
re-enter the client by position"); `forget` predates C6a and had it.

Fixed in `render/injection.rs`: `forget` re-points a **held** latch at
`Route::Wm` instead of clearing it, so the rest of that press goes to the WM
(which ignores a release it has no grab for), and the next press latches
afresh. The release itself is still classified by position, as after
`take_over` -- that is an `Add` at mask 0, which carries no transition and
therefore no click, and is how the window gets its hover stream back. Two
router tests pin it. Belt and braces, the card now acts on **release**
(`mouse_area::on_release`), as every toolkit button does; the WM fix is the
one that matters, because it covers any popup dismissed mid-press, not just
this card.

**Expiry counted from posting, not from display.** Six posts in a burst
showed three; when those expired at 5 s, the other three had *also* expired
without ever being seen, because their timers had run from `Notify`. That is
wrong for the same reason the cap exists: a queued notification is one the
user has not had. `Notifications.MarkShown(id)` starts the timer; the applet
sends it as each card's window opens (`Message::Opened`); a replace restarts
only a shown timer; hover pauses only a started one. **Until something marks
it shown, a notification never expires**, which is a documented property of
a headless session (no applet running): timed notifications accumulate until
dismissed, and `notify-ctl shown <id>` starts one by hand. Re-run on device:
toasts 1, 2, 6 shown at t=0 and expiring at t=5, then 5, 4, 3 opening at t=5
and expiring at t=10 -- the queue drains, and every one is seen for its full
five seconds.

Two things the burst also showed, neither a bug: the first three shown were
1, 2, 6 rather than 6, 5, 4, because each open pass picks the newest *at
that moment* and the six snapshots interleaved with the three opens (§14.4's
first-come rule, doing what it says); and six concurrent `explore`s posted
in the order 1 2 3 5 4 6, which is `ffx`, not the daemon.

### 14.9 Phase 3 close-out (2026-09-18)

The operator re-ran the list against the §14.8 build: a body click on a card
over a maximized libcosmic window's header dismisses the card and touches
none of the window's controls, with and without a `default` action and via
the `x`; C6a's header drag and `Mod+G` grab mode are unaffected by the
router change; and the six-post burst shows each toast for its full five
seconds. Phase 3 is closed. What phase 4 owes: the bell's history popup
(clear, DND toggle, `MarkHistoryRead`), and the gallery's "Send test
notification" row.

Standing lessons from this phase, for the record: **a latch fed by a
dismissal that can happen mid-press must re-point, never clear** (the
second time C6a §5.3's rule has been paid for), and **a timer on something
queued for display starts at display**, or the queue is a place things go to
die.

---

## 15. Phase 4 build design: the history popup, and a second sender (2026-09-18)

### 15.1 One `opening` for two kinds of popup

Phase 3's rule -- one `popup::open` + `window::open` pair in flight, because
a popup is claimed by adjacency -- now spans two kinds. `opening` became
`Option<Opening>` (`Toast(id)` | `History`): a bell press that lands while a
toast is mid-open sets `history_pending` and is served on that toast's
`Opened`, and a toast plan that lands while the history is opening waits
for *its* `Opened`. Without this, a toast's `window::open` could claim the
history's popup token and draw a card in a 360x480 popover.

### 15.2 The popup is the clock's, and the surface is the card's

The history is a **normal** popup (not sticky): a press elsewhere closes it,
as a menu should. It hangs under the bell by the same `under_bell`
positioner the toasts use, with `radius_m` and `background.base` from
`card::popup_surface()`, shared with the card so the two popovers of one
applet cannot drift apart. Rows are `Button::AppletMenu` (E2 §14's finding:
clear at rest, highlighted on hover, `background.on` for text), each with
app icon, app name, a coarse relative time (`history::relative`, "4 min
ago"), the summary, one ellipsized body line, and its own remove control;
the header carries the DND toggler; the footer, Clear. Opening it sends
`MarkHistoryRead`, so the badge clears the moment the list is seen.

`history.rs` is pure: relative times (coarse on purpose -- the popup is not
re-rendered on a timer, so a finer unit would be wrong more often than
right), the one-line ellipsis, the badge cap. Three tests.

### 15.3 The gallery's row

`cosmic_gallery_app` gains a "Send test notification" button: `Notifier`
`use`d in its manifest (already offered to every element), the FIDL crate
and `fuchsia-component` as deps, and the call on
`shell::run_on_worker` -- the same E2a rule every application follows, and
the whole of what a real application needs to post. Each press posts
"Test notification N" with a `default` action.

### 15.4 Phase 4 close-out (2026-09-18)

The operator ran the seven-item list and everything held: the badge and its
clearing on open, per-row remove and Clear, the DND toggler routing a
normal post straight to the list while a critical one still toasts, the
popover's ordinary dismissals (elsewhere, second press, Escape), the
sticky/normal interleaving in both orders -- a press on a toast closes the
history beside it and the toast stays; a toast opening under an open history
leaves the history up -- the gallery's button posting a card whose body
press reaches the history as `ActionInvoked`, and idle presents frozen once
everything is closed. Phase 4 is closed; E5's remaining work is phase 5.

---

## 16. Phase 5: the `toast` golden, and the close-out (2026-09-18)

### 16.1 Three harness generalisations, each forced by the scene

B8's base config pins **no shell surface** -- every existing golden measures
the WM with E1 present and unused. A toast is a popup of the panel's
applet, so the scene needs the panel; changing the base would re-capture
four scenarios for the sake of one. So a scenario may carry its own
**`config`** fragment, applied live through `settings-ctl` (a
`shell_surface` change is a live Launch/Stop in the WM) and undone at
teardown by re-applying the base fragment.

It needs a sender, so a scenario may carry **`notify`** steps through
`notify-ctl`, dismissed and cleared at teardown. §14.8's `MarkShown` is
what makes the ordering safe: a post that lands before the applet is up
is held, unexpiring, until the applet shows it.

And with a panel up **a whole frame is never still** -- the clock's seconds
digit changes every second -- so `screenshot_stable`'s three-identical-
frames rule could never be met. **`stable_regions_only`** judges stability
on the scenario's crop rects instead: stable where we look. The full frame
is still what is captured.

### 16.2 A non-authoritative golden, caught by the harness's own warning

The first `toast` golden was created on a run *without* `--reset`, straight
after a `--reset --probe`: the probe's teardown had restarted the session
onto the operator's theme (camellia-dark, warm), so the golden would have
pinned the wrong palette. The harness said so ("not authoritative -- re-run
with `--reset`"), the golden was recreated under `--reset`, and the whole
suite then ran under `--reset`: **five scenarios, eleven crops, all at
`worst=0`** -- the ten existing ones unchanged by E5, and the card
reproducing bit-exactly.

### 16.3 What the golden pins

`goldens/toast/card.png`, 400x172 at scale 1.0 under cosmic-dark: the
popup's shadow and `radius_m` corners, the header row (icon, app name,
close), the bold summary, one body line, the action button. `expect.tiles =
0` states the structural half: a toast is not a window.

### 16.4 Close-out

E5 is complete: five phases in three days, each built, unit-tested and
verified on FEMU by the operator, with the WM's share of it one field
(`Positioner.sticky`) and one router fix. Recorded in ROADMAP.md under Epic
E and struck from ROADMAP_WM.md; CLAUDE.md carries the six things to
remember. Two follow-ons are on the record there: the WM as a sender
("window not responding", from the A8 close deadline) and DND as a
`camellia.settings` key with a Settings-app toggle.

## Fix (2026-10-25): the close button drew a "v"

The toast's and the history row's close (x) button used libcosmic's
`extra_small()` icon button. That pads by `space_xxs` (8 px) on every side, so
the button is 32 px tall around its 16 px icon. The card's header row is 24 px
(`stack::HEADER_HEIGHT`, which the card is sized by before it is laid out).
The button was squeezed and the glyph cropped to the few rows above its
centre, so the x read as a small "v". It dated from E5, not from C11 or C17:
the pre-C17 golden shows it too. Both rows now use one helper,
`card::close_button`, padded by `space_xxxs` (4), which makes the button
exactly 24 px with the icon whole. The `toast/card` golden was re-blessed
after the before/after was inspected: only the 40 pixels around the button
changed.
