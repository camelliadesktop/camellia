# camellia_session_client

What every client of the accounts daemon (`camellia_accounts`) needs, so no
component re-derives it.

## API

- **`account_of(status)` / `is_admin(status)`**: who is logged in, according
  to a `camellia.accounts.SessionStatus`. An account is logged in while its
  session is `ACTIVE` *or* `LOCKED`: a lock hides the session, it does not
  end it.
- **`AccountWatch`**: `SessionObserver`'s hanging get, reduced to the changes
  that matter to per-user state: login, logout, a different account. Lock and
  unlock are not reported.
- **`bind_user_state(path)` / `unbind_user_state(path)`**: the component's
  own directory on the logged-in account's volume
  (`state/system/<component>/`), opened through `camellia.accounts.UserState`
  and bound into the namespace at `path`, so the caller's file code is plain
  `std::fs`. Rebind it at every account change.
- **`error_text(error)`**, **`avatar(name, id)`**: the user-facing text of an
  account error, and an account's initials and colour.

**Why a protocol and not a routed directory:** a routed directory is opened
once per client and cached, so it would die at the first logout. Call
`bind_user_state` synchronously when synchronous file I/O follows on the same
thread.

## Used by

`camellia_wm`, `camellia_settings`, `camellia_settings_app`,
`camellia_notifications`, `camellia_font_server`, `camellia_store`,
`camellia_app_host`, `camellia_greeter`, `camellia_clock_applet`.

## Tests

`fx test camellia_session_client_tests`

## Design

[documentation/u6_per_user_state.md](../documentation/u6_per_user_state.md)
(per-user state, and §7 on why a protocol).
