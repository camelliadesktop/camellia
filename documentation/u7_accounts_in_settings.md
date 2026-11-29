# U7 — Accounts in Settings

Status: **done (2026-11-01)**; results in §6. Epic U, ROADMAP_WM.md. Builds
on U1 (roles, no escrow, admin re-confirmation), U2 (`AccountManager`), U5
(the greeter; the recovery-key screen), U6 (`camellia_session_client`).

Decisions (operator, 2026-11-01):

| Question | Decision |
|---|---|
| A new account's secrets | **Changed at first login**: the admin sets a temporary passphrase; at the person's first login the greeter makes them choose their own and shows them their recovery key once. The admin never sees the key |
| Who sees what | **Everyone**: their own name, passphrase, recovery key. **Admins also**: the account list, add, remove, change role; every admin action asks for the admin's passphrase again |
| Pictures | **Initials** in a coloured circle, derived from the name and id; no storage |
| Removal | **A confirmation** naming the account and saying its files are destroyed for good, then the admin's passphrase |

## 1. Goals and non-goals

Goals:
- A Settings page, **Accounts**, over `AccountManager`.
- No escrow for added accounts: what the admin typed stops working at the
  person's first login, and only the person ever sees their recovery key.
- Initials avatars in Settings and in the greeter's account list.

Non-goals: chosen pictures (a later task), fast user switching, guest
accounts, quotas, password hints.

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| `AccountManager` has `Create`, `Remove`, `SetRole`, `SetDisplayName`, `ChangePassphrase`, `RegenerateRecoveryKey`, `CheckPassphrase`; admin verbs take the admin's passphrase | `accounts.fidl` | The page is mostly UI; the daemon enforces every rule |
| `Create` returned the new account's recovery key to the caller | `accounts.fidl` `NewAccount` | It must stop doing so: the admin would hold the key (escrow) |
| Only the greeter could list accounts (`Greeter.WatchAccounts`) | `accounts.fidl` | `AccountManager` gains `WatchAccounts` |
| `AccountManager` reached `accounts-ctl` only | `camellia_session.cml` | Routed through the WM to `#privileged`, the Settings application alone |
| `Recover` proves a secret, sets a new passphrase, replaces the recovery key, does not log in, returns the key (U5) | `accounts.rs::recover` | The first-login change is the same shape |

## 3. Design

### 3.1 The daemon

- `Record` gains `must_change_passphrase` (serde default `false`: existing
  accounts are unaffected). `Create` sets it, and returns the new account's
  id only. The recovery slot made at creation is never shown to anyone and
  is replaced at first login.
- `Login` with the right passphrase for a flagged account answers
  `MUST_CHANGE_PASSPHRASE` and starts no session (the attempt counts like
  any other; a wrong one is still `WRONG_CREDENTIAL`).
- `Greeter.SetFirstPassphrase(id, passphrase, new_passphrase) ->
  (recovery_key)`: the flagged account only (`BAD_STATE` otherwise); proves
  `passphrase`, refuses a `new_passphrase` equal to it, applies the policy,
  mounts the volume to prove it opens and locks it again, writes the new
  passphrase and recovery slots, clears the flag. Does not log in. It shares
  `replace_passphrase_and_key` with `Recover`.
- `AccountInfo` gains `must_change_passphrase`; `AccountManager.WatchAccounts`
  is `Greeter.WatchAccounts`'s twin (one `watch_accounts` helper), and the
  manager's server is concurrent so a parked watch holds nothing up.

### 3.2 The greeter

`LoggedIn(Err(MUST_CHANGE_PASSPHRASE))` leads to **First passphrase**:
"Welcome, <name>. Choose your own passphrase" (twice, with the policy check
as typed), then the **Recovery key** screen (shown once), then login with
the new passphrase -- the Setup and Recover pattern. The temporary
passphrase is kept only as long as that screen. Enter with the confirmation
field still empty moves the focus there (Setup, Recover, First passphrase).

### 3.3 Settings > Accounts

- **You**: name (edit, save); *Change passphrase* (current, new twice);
  *New recovery key* (passphrase, then the key shown once).
- **Accounts** (admins): each account with its initials, name, role, and
  "you" or "has not logged in yet"; *Make admin* / *Make standard* and
  *Remove* for the others; *Add account* (name, role, temporary passphrase
  twice, the admin's passphrase). Each admin action is a dialog that asks
  for the admin's passphrase; its button stays disabled until the form is
  complete.
- **Remove**: "Remove <name>? <name>'s files will be destroyed and cannot be
  recovered.", then the admin's passphrase. Not offered for oneself; the
  daemon also refuses the last admin.
- Errors are the daemon's, worded once (`accounts::error_text`). A refusal
  keeps the dialog and clears its secrets.
- `camellia_settings_app/src/accounts.rs` is pure: state, messages, form
  gates; `update` returns at most one `Request`, which `main.rs` sends.

### 3.4 Initials

`camellia_session_client::avatar(name, id) -> (initials, rgb)`: up to two
initials from the name's words (one for a single word), and a colour whose
hue comes from the id (FNV-1a), so two "Anna"s differ and a rename keeps it.
Each application draws only the circle.

### 3.5 Routing

`camellia.accounts.AccountManager` from `#camellia_accounts` to
`#camellia_wm` (weak), and from the WM to `#privileged` only.

## 4. Security

- No escrow: the admin's temporary passphrase stops working at first login,
  and the recovery key is made and shown then, to the person only.
- Only the Settings application (the `#privileged` collection) holds
  `AccountManager`; admin verbs re-confirm the admin's passphrase in the
  daemon, not in the UI.
- A flagged account's files are the person's from first login on; before
  it, the admin could log in with the temporary passphrase -- but there is
  nothing of the person's yet.

## 5. Tests

- Hermetic (accounts): `an_added_account_chooses_its_own_passphrase_at_first_login`
  -- `Create` returns no key; the flag in `WatchAccounts`; the first login
  answers `MUST_CHANGE_PASSPHRASE` and starts nothing; `SetFirstPassphrase`
  refuses while someone is logged in, for an account not waiting for it, and
  the same passphrase, then returns a key without logging in; once only; the
  temporary passphrase no longer works; the new one logs in. The existing
  two-account and removal tests go through the first login.
- Unit: a pre-U7 record (no flag) loads as needing no change; initials and
  colour; the greeter's flow keeps the first-passphrase form; the Settings
  page's gates (passphrase twice and different, Add complete, a refusal
  clears secrets, the key shown until saved, a name saved only when changed).
- T3 `first_login`: an account added through `accounts-ctl`; logout; the
  greeter's list, the temporary passphrase, the first-passphrase screen
  (logged out still), the recovery key screen (logged out still), login.
- Golden `accounts_page`: Settings > Accounts as an admin, opened with the
  new `wm-ctl settings`. The crops keep right of the avatars: an avatar's
  colour follows the account's id, which is random per emulator.

## 6. Results

Shipped: the daemon's `must_change_passphrase` flag, `MUST_CHANGE_PASSPHRASE`,
`Greeter.SetFirstPassphrase`, `AccountManager.WatchAccounts`, `Create`
without a key; the greeter's first-passphrase screen and initials in its
list; Settings > Accounts; `camellia_session_client::avatar`;
`accounts-ctl first-passphrase`; `wm-ctl settings`.

On FEMU (1.35, camellia-dark), as the admin: the page shows the admin with
its initials; Add (name, role, temporary passphrase twice, the admin's
passphrase) adds Carol, listed as "Standard, has not logged in yet" with
her own colour and role and remove buttons (none on the admin's own row).
Logged out, the greeter lists both with initials (the buttons are now full
width, the U5 follow-up). Carol's temporary passphrase leads to "Welcome,
Carol" with the session still logged out; her own passphrase twice shows
her recovery key (still logged out); confirming it logs her in; the
temporary passphrase is then `WrongCredential`.

Follow-ups: chosen pictures; live policy feedback in Settings' passphrase
dialogs (the daemon's refusal is shown after submit); the remove and role
dialogs are covered by the daemon's hermetic tests and the page's unit
tests, not by a scenario.
