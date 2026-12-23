# accounts-ctl

U2's developer tool: the accounts daemon from `ffx`, until the greeter (U5)
and the Settings pages (U7) exist. `camellia_accounts_ctl` in the session is
a namespace holding `camellia.accounts.{Greeter, Session, AccountManager}`
and the unlocked account's volume root (`/user_root`, read/write); the tool
runs inside it. `-l namespace` is required: without it the tool's `/svc` is
not the component's and every call fails with `NOT_FOUND`.

```sh
ffx component explore core/session-manager/session:session/camellia_accounts_ctl \
    -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_accounts_ctl \
    -c "accounts-ctl create-first Anna 'correct horse battery staple'"
```

`<account>` is an id or a unique display name. Passphrases on the command
line are acceptable only because this is an eng tool; quote them for the
device shell.

| command | does |
|---|---|
| `list` | id, role, display name of every account |
| `state` | `logged-out`, or `active`/`locked` and the account |
| `attempts <account>` | failures since the last success, and the wait |
| `create-first <name> <passphrase>` | the first account (an admin); prints its recovery key |
| `create <name> admin\|standard <passphrase> <admin passphrase>` | as the unlocked admin; U7: the passphrase is temporary (`first-passphrase` at first login) and no recovery key is printed |
| `login <account> <passphrase>` | unlocks the volume; `user_root` appears |
| `unlock <passphrase>`, `lock`, `logout [--force]` | the session; logout asks every app to close first, and stops if one declines unless forced (U4) |
| `passwd <old> <new>` | the unlocked account's passphrase |
| `recover <account> <recovery key> <new>` | sets a new passphrase and prints the new recovery key (does not log in) |
| `first-passphrase <account> <temporary> <new>` | U7: an account an admin created replaces the admin's temporary passphrase and gets its recovery key (does not log in) |
| `regen-recovery <passphrase>` | a new recovery key; the old one stops working |
| `rename <name>` | the unlocked account's display name |
| `role <account> admin\|standard <admin passphrase>` | never leaves no admin |
| `remove <account> <admin passphrase>` | crypto-shreds the account |
| `check <name> <passphrase>` | the passphrase policy, without setting anything |
| `ls [<path>]`, `put <path> <text>`, `replace <path> <text>` (DEBT20: written beside it and renamed over it, as an editor saves), `cat <path>`, `rm <path>` (a file or an empty folder, S3.1) | in the unlocked volume (`files/`, `apps/`, `state/`; U6: `state/system/<component>/` is each system component's per-user state) |

See `documentation/u2_accounts_daemon.md` and `u1_accounts_design.md`.
