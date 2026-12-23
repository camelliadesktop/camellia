# DEBT18: the app host's account checks, tested

Status: done (2026-12-21); close-out in section 4. Tracking: `tech_debt.md` DEBT18.

## 1. Context

`camellia.apps.AppRemover` is the store's alone. Its two methods take the
account the store believes is logged in, and the app host checks it before
doing anything (`camellia_app_host/src/main.rs`, `remove_app` and
`storage_usage`):

1. **No user layer** (`user:session` does not exist): `NOT_LOGGED_IN`.
2. **A user layer, but `account` is not the one `SessionObserver` reports**:
   `WRONG_ACCOUNT`. Nothing is touched: no app is asked to close or stopped,
   and no folder is removed or measured.

These are the guard for a stale account (an account switch while the
store's call is in flight). Neither refusal is tested.

### 1.1 Facts (checked 2026-12-21)

- **The hermetic realm already has a user layer.** `camellia_app_host_tests`
  creates `user:session` from `tests/meta/test_user_layer.cml` (U4), with
  the test's `log_in` and `log_out`. The tech_debt entry predates that.
- **It has no `SessionObserver`.** The app host's use is optional and
  nothing offers it, so `logged_in_account()` is `None`, and *every*
  `AppRemover` call with a user layer answers `WRONG_ACCOUNT`. A refusal
  test on this realm would pass whatever the check did, because the check
  could never succeed. The tests need a real observer and a case where the
  check passes.
- **Nothing else in the app host uses `SessionObserver`**, so offering it
  changes no other test.
- **The fake WM declines `CloseApp` for ProbeB** (`tests/src/fakes.rs`, M1's
  "unsaved work"). A `RemoveApp` for a running ProbeB that passes the check
  therefore answers `DECLINED` and leaves ProbeB running, touching no
  storage. That makes a clean positive control.
- **The test realm has no files service**, so a `StorageUsage` that passes
  the check answers `STORAGE_FAILED` (no `AppStorage` in the layer). That is
  distinct from both refusals.
- The cases run one at a time (`parallel = 1`), so login state cannot leak
  between them.

## 2. Design

- **Fake `SessionObserver`** in `app_host_fakes`: `WatchState` answers
  `ACTIVE` with account id `alice` on a connection's first call, then parks
  the call (a hanging get with no change). The app host opens a fresh
  connection per check, so each check reads the current state. Offered from
  `#fakes` to `#camellia_app_host`.
- **The test uses `camellia.apps.AppRemover`** from `#camellia_app_host`.
- **One case**, `app_remover_refuses_another_account_and_nobody_logged_in`,
  in `tests/src/test.rs`:

| Step | Call | Expect |
|---|---|---|
| Logged out (no layer) | `RemoveApp("alice", ProbeA, ...)`, `StorageUsage("alice", ProbeA)` | `NOT_LOGGED_IN` both |
| Log in; launch ProbeB | | ProbeB running |
| Wrong account | `RemoveApp("bob", ProbeB, ...)`, `StorageUsage("bob", ProbeB)` | `WRONG_ACCOUNT` both; ProbeB still running (it was not asked to close or stopped) |
| Right account (positive control) | `RemoveApp("alice", ProbeB, ...)` | `DECLINED`: past the check, ProbeB asked to close and said no; still running |
| Right account (positive control) | `StorageUsage("alice", ProbeB)` | `STORAGE_FAILED`: past the check, no files service here |
| Log out | | |

- **Sensitivity:** with the observer's account changed to `bob` for one run,
  the wrong-account step must fail (it gets `DECLINED`), as must the
  positive controls. This proves the case tests the comparison, not a
  constant.

## 3. Acceptance

- `fx test camellia_app_host_tests`: every case passes, the new one
  included, along with the sensitivity run above.
- `run_all` is GREEN.
- `tech_debt.md`: DEBT18 moves to Done.

## 4. Close-out (2026-12-21)

- **Landed as designed:**
  - the fake `SessionObserver` in `tests/src/fakes.rs` (`ALICE`, `ACTIVE`);
  - its offer to the app host, and the test's use of `AppRemover`
    (`tests/meta/app_host_test.cml`, `app_host_fakes.cml`);
  - the case `app_remover_refuses_another_account_and_nobody_logged_in`.
- **Evidence:**
  - `camellia_app_host_tests` 5/5.
  - **Sensitivity:** with the fake reporting `bob`, the case failed at the
    wrong-account step (`left: Err(Declined)`, `right: Err(WrongAccount)`):
    the "other" account passed the check and the app was asked to close.
    The fake was then restored.
  - The full `run_all` gate is recorded in the commit.
- **Departures:** none.

