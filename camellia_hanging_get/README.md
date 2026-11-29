# camellia_hanging_get

The one hanging-get state machine behind every Camellia `Watch*` method: the
window manager's `camellia.window` watches, the settings service's `Config`,
`Library` and `Theme`, the notification daemon's `WatchActive` and
`WatchHistory`, and the store's and files service's watches. Do not hand-roll
another.

## The contract

Every `Watch*` behaves the same way: the first call on a connection returns
at once with the current value, and each later call blocks until the value
differs from the one that connection was last sent. A slow client therefore
throttles itself (it asks again later and gets the newest value) instead of
the server queueing stale events for it.

## API

- **`HangingGet<T, R>`**, one per connection: `watch(responder, &current)`
  answers now or parks the responder; `on_change(&current)` hands back a
  parked responder and the value to send, if the value moved.
- **`Watchers<R>`** for a value identified by a generation number:
  `connect()` gives each connection a `Watcher`, and `changed(generation)`
  returns every parked responder that is now behind.

Pure and generic over the responder type: the FIDL responders are just `R`,
and the tests use integers.

## Used by

`camellia_wm`, `camellia_settings`, `camellia_notifications`,
`camellia_store`, `camellia_files_service`.

## Tests

`fx test camellia_hanging_get_tests`

## Design

[documentation/e0_camellia_window_fidl.md](../documentation/e0_camellia_window_fidl.md),
where the contract was first defined.
