# camellia_greeter

The greeter and the lock screen. A full-screen overlay shell surface that
the window manager shows exactly while nobody is logged in or the session is
locked (the "curtain"), sending it every key and making it the only pointer
target.

## What it does

- **First boot:** sets up the administrator account and shows its recovery
  key once.
- **Login:** the account list, then the passphrase; an account an
  administrator created asks for a new passphrase at first login.
- **Recovery:** replaces a forgotten passphrase using the recovery key.
- **Unlock:** unlocks the locked session.
- **Power:** answers the power button while nobody is logged in.

It talks only to `camellia.accounts` (`Greeter` and `Session`), which only
it is offered, and draws in the machine's theme, never a user's. Passphrases
cross as bytes and are never logged.

## As a component

It is an ordinary libcosmic app, run by the window manager in its own
`#greeter` collection, and never relaunched by an account change. If it
crashes while the curtain is up, the window manager's opaque fill covers
everything, so nothing behind it shows. The window manager's rules for the
curtain live in `camellia_wm/src/curtain.rs`.

## Source

`flow.rs` decides which screen shows and its wording (pure, every transition
unit-tested); `service.rs` is the `camellia.accounts` side; `main.rs` is the
app.

## Tests

`fx test camellia_greeter_tests`. On the device: the golden scenarios
`greeter_login` and `lock_screen`; the harness logs in its own account
through the same protocol.

## Design

[documentation/u5_greeter_lock.md](../documentation/u5_greeter_lock.md)
