# camellia_notifications_ctl

`notify-ctl`: a command-line client for the notification daemon
(`camellia_notifications`), for posting notifications and driving the shell
half of `camellia.notifications` from the host -- QA, scripting, and the B8
golden of a toast, none of which can synthesise input.

It is a never-eager session child that holds both halves of the protocol, so
the only way to run it is inside its own component namespace with
`ffx component explore`.

## Running

```sh
# Once per device boot, so the component is resolvable.
ffx component resolve core/session-manager/session:session/camellia_notifications_ctl

ffx component explore core/session-manager/session:session/camellia_notifications_ctl \
  -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_notifications_ctl \
  -c 'notify-ctl <command>'
```

`-l namespace` is required: the protocols are only visible from the
component's own `/svc`. A shell function saves the typing:

```sh
nc() { ffx component explore core/session-manager/session:session/camellia_notifications_ctl \
  -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_notifications_ctl -c "notify-ctl $1"; }
nc 'notify --summary Hello'
```

## Commands

```
notify-ctl notify --summary <text> [--body <text>] [--app <name>] [--icon <name>]
                  [--urgency low|normal|critical] [--timeout <ms>] [--replaces <id>]
                  [--action <key>=<label>]... [--transient] [--resident] [--watch]
notify-ctl close <id>
notify-ctl active
notify-ctl history
notify-ctl dismiss <id>
notify-ctl invoke <id> <action-key>
notify-ctl shown <id>
notify-ctl hover <id> on|off
notify-ctl remove <id>
notify-ctl clear
notify-ctl read
notify-ctl dnd on|off
notify-ctl watch active|history
```

**Expiry counts from display, not from posting.** A notification's timer
starts when the shell reports its card on screen (`MarkShown`, which the
applet sends as each toast opens); until then it never expires. With no
applet running -- a headless session, or the panel stopped -- a timed
notification therefore stays active until something dismisses it, and
`notify-ctl shown <id>` is how to start its timer by hand.

Two things about connections, because the protocol is built around them:

- **A notification outlives the connection that posted it.** `notify` posts
  and exits, and the toast still shows -- that is what makes this tool a
  usable sender. `--watch` keeps the connection open and prints the
  notification's events (`action`, `closed`) as they happen.
- **Ownership is per connection.** `close <id>` from a fresh process owns
  nothing and is ignored by design; it exists to demonstrate that. Within a
  `--watch` session the id belongs to that connection, but the tool has no
  second input, so closing by sender is exercised by the unit tests and by an
  application, not from here. `--replaces` has the same scope: it replaces
  only within one connection, so from this tool it always posts fresh.

Examples:

```sh
# A toast with two actions; the body press invokes `default`.
nc 'notify --summary "Build finished" --body "camellia_wm: 0 errors" --app fx \
    --icon emblem-ok-symbolic --action default=Open --action dismiss=Later'

# Never expires, shows under do-not-disturb.
nc 'notify --summary "Disk full" --urgency critical --timeout 0'

# What is on screen, then act on it as the shell would.
nc active
nc 'invoke 2 default'
nc 'dismiss 3'

# The history, read it, clear it.
nc history
nc read
nc clear

# Do-not-disturb: normal ones go straight to the history as Suppressed.
nc 'dnd on'
```
