# camellia_notifications

The notification daemon (ROADMAP E5). A static session child with **no
view**: it owns every notification -- ids, the active set, the timers, the
history -- and serves `camellia.notifications` in two halves:

- **`Notifier`** -- to every application. Post a notification (optionally
  replacing one of your own), close it, and watch for what happened to it
  (an action invoked, or closed and why).
- **`Notifications`** -- to the shell only. Watch what is active and the
  history, and act on them: dismiss, invoke an action, mark shown, hover,
  remove from or clear the history, mark it read, and do-not-disturb.

Routing is the privilege boundary: the session offers `Notifier` to its
elements and `Notifications` to the window manager's shell collection, where
`camellia_notifications_applet` draws it.

## Why it is a separate component

Senders live in the session's `elements` collection, and a protocol cannot be
routed **from** a collection, so the store cannot live in the applet that
renders it. That is also what lets it outlive its renderer: the applet (or the
whole panel) can crash and relaunch while every timer here keeps running.

## Rules worth knowing

- **Expiry counts from display, not from posting.** A timer starts only when
  the shell reports the card on screen (`MarkShown`); one queued behind a full
  toast stack does not expire unseen. So in a session with no applet running,
  a timed notification stays active until something dismisses it.
- **Lifetime:** the sender's `timeout_ms`; `0` is never; unset is 5 s, except
  **critical**, which stays until acted on. Hovering a card pauses its timer.
- **A notification outlives the connection that posted it** -- a command-line
  sender can post and exit. **Ownership is per connection**: only the posting
  connection can replace or close its notifications, and replacing an unknown
  or foreign id simply posts a new one.
- **Caps:** 32 active (8 per connection); when full, the oldest of the lowest
  urgency present is evicted, a critical one only when nothing else is left.
  The history keeps the last 100, session-scoped (nothing is written to disk).
- **Do-not-disturb** sends everything but critical straight to the history as
  `Suppressed`, and tells the sender so.
- **Transient** notifications are never recorded in the history; **resident**
  ones survive an action being invoked.
- **Idle cost:** one timer, which exists only while something is timed. An
  idle daemon holds no wakeups.

## Source

- `src/store.rs` -- the whole model, pure: time is a parameter, so expiry,
  hover pauses, replace, ownership, caps, eviction, do-not-disturb, the
  history and each sender's event queue are unit-tested without sleeping.
- `src/main.rs` -- the FIDL servers, the hanging gets and the one timer.

The protocol is `../fidl/camellia.notifications`. Design:
`../documentation/e5_notifications.md`.

## Trying it

`camellia_notifications_ctl` (`notify-ctl`) holds both halves of the protocol
and drives the daemon from the host; see its README.

## Tests

```sh
fx test camellia_notifications_tests
```

On device, B8's `toast` golden covers the daemon and the applet together.
