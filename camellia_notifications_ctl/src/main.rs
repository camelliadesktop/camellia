// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `notify-ctl` (E5) -- drive `camellia.notifications` from `ffx`.
//!
//! The QA fixture for the notification daemon, and a sender that needs no
//! input synthesis -- which is what makes a B8 golden of a toast possible.
//! `camellia_notifications_ctl` in the session is a **namespace** both halves
//! of the protocol are routed into, and this binary runs inside it via
//!
//! ```sh
//! ffx component explore core/session-manager/session:session/camellia_notifications_ctl \
//!     -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_notifications_ctl \
//!     -c 'notify-ctl notify --summary "Hello" --body "from the host"'
//! ```
//!
//! `settings-ctl`'s shape exactly. A notification outlives this process, so
//! `notify` posts and exits; `watch` stays connected to hear the feedback.

use anyhow::{Context, Error, bail};
use fidl_camellia_notifications as fnotif;
use fuchsia_component::client::connect_to_protocol;

const USAGE: &str = "\
usage:
  notify-ctl notify --summary <text> [--body <text>] [--app <name>] [--icon <name>]
                    [--urgency low|normal|critical] [--timeout <ms>] [--replaces <id>]
                    [--action <key>=<label>]... [--transient] [--resident]
                    [--watch]        stay connected and print this notification's events
  notify-ctl close <id>              (only meaningful with --watch's connection; see README)
  notify-ctl active                  what is on screen
  notify-ctl history                 what has been closed and kept
  notify-ctl dismiss <id>
  notify-ctl invoke <id> <action-key>
  notify-ctl shown <id>              start its expiry timer, as the applet does when it shows it
  notify-ctl hover <id> on|off
  notify-ctl remove <id>
  notify-ctl clear
  notify-ctl read                    mark the history read
  notify-ctl dnd on|off
  notify-ctl watch active|history    print each snapshot as it changes";

fn parse_notify(args: &[&str]) -> Result<(fnotif::Notification, bool), Error> {
    let mut n = fnotif::Notification::default();
    let mut actions = Vec::new();
    let mut watch = false;
    let mut i = 0;
    let value = |i: &mut usize, flag: &str| -> Result<String, Error> {
        *i += 1;
        args.get(*i).map(|s| s.to_string()).with_context(|| format!("{flag} needs a value"))
    };
    while i < args.len() {
        match args[i] {
            "--summary" => n.summary = Some(value(&mut i, "--summary")?),
            "--body" => n.body = Some(value(&mut i, "--body")?),
            "--app" => n.app_name = Some(value(&mut i, "--app")?),
            "--icon" => n.app_icon = Some(value(&mut i, "--icon")?),
            "--urgency" => {
                n.urgency = Some(match value(&mut i, "--urgency")?.as_str() {
                    "low" => fnotif::Urgency::Low,
                    "normal" => fnotif::Urgency::Normal,
                    "critical" => fnotif::Urgency::Critical,
                    other => bail!("urgency must be low, normal or critical, not {other:?}"),
                })
            }
            "--timeout" => {
                n.timeout_ms =
                    Some(value(&mut i, "--timeout")?.parse().context("--timeout is milliseconds")?)
            }
            "--replaces" => {
                n.replaces_id =
                    Some(value(&mut i, "--replaces")?.parse().context("--replaces is an id")?)
            }
            "--action" => {
                let spec = value(&mut i, "--action")?;
                let (key, label) = spec.split_once('=').unwrap_or((&spec, &spec));
                actions.push(fnotif::Action {
                    key: Some(key.to_string()),
                    label: Some(label.to_string()),
                    ..Default::default()
                });
            }
            "--transient" => n.transient = Some(true),
            "--resident" => n.resident = Some(true),
            "--watch" => watch = true,
            other => bail!("unknown flag {other:?}\n{USAGE}"),
        }
        i += 1;
    }
    if !actions.is_empty() {
        n.actions = Some(actions);
    }
    Ok((n, watch))
}

fn describe(n: &fnotif::Notification) -> String {
    let urgency = match n.urgency {
        Some(fnotif::Urgency::Low) => "low",
        Some(fnotif::Urgency::Critical) => "critical",
        _ => "normal",
    };
    let actions: Vec<String> = n
        .actions
        .iter()
        .flatten()
        .map(|a| format!("{}={}", a.key.as_deref().unwrap_or(""), a.label.as_deref().unwrap_or("")))
        .collect();
    format!(
        "[{urgency}] {app}: {summary} -- {body}{actions}{transient}{resident}",
        app = n.app_name.as_deref().unwrap_or("?"),
        summary = n.summary.as_deref().unwrap_or(""),
        body = n.body.as_deref().unwrap_or(""),
        actions = if actions.is_empty() {
            String::new()
        } else {
            format!("  actions: {}", actions.join(", "))
        },
        transient = if n.transient == Some(true) { "  transient" } else { "" },
        resident = if n.resident == Some(true) { "  resident" } else { "" },
    )
}

fn print_active(snap: &fnotif::ActiveSnapshot) {
    println!("do-not-disturb: {}", snap.do_not_disturb.unwrap_or(false));
    let list = snap.active.as_deref().unwrap_or(&[]);
    println!("{} active (newest first):", list.len());
    for a in list {
        println!(
            "  #{:<4} {}",
            a.id.unwrap_or(0),
            a.notification.as_ref().map(describe).unwrap_or_default()
        );
    }
}

fn print_history(snap: &fnotif::HistorySnapshot) {
    println!(
        "do-not-disturb: {}   unread: {}",
        snap.do_not_disturb.unwrap_or(false),
        snap.unread.unwrap_or(0)
    );
    let list = snap.entries.as_deref().unwrap_or(&[]);
    println!("{} in history (newest first):", list.len());
    for e in list {
        println!(
            "  #{:<4} {:<16} {}{}",
            e.id.unwrap_or(0),
            format!("{:?}", e.reason.unwrap_or(fnotif::CloseReason::Expired)),
            if e.unread == Some(true) { "* " } else { "  " },
            e.notification.as_ref().map(describe).unwrap_or_default()
        );
    }
}

async fn print_events(notifier: &fnotif::NotifierProxy) -> Result<(), Error> {
    loop {
        for e in notifier.watch_events().await? {
            match e {
                fnotif::NotificationEvent::ActionInvoked(a) => {
                    println!("event: #{} action {:?}", a.id, a.action_key)
                }
                fnotif::NotificationEvent::Closed(c) => {
                    println!("event: #{} closed ({:?})", c.id, c.reason)
                }
                _ => println!("event: (unknown)"),
            }
        }
    }
}

#[fuchsia::main]
async fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["notify", rest @ ..] => {
            let (n, watch) = parse_notify(rest)?;
            let notifier = connect_to_protocol::<fnotif::NotifierMarker>()?;
            let id = notifier.notify(&n).await?.map_err(|e| anyhow::anyhow!("refused: {e:?}"))?;
            println!("posted #{id}");
            if watch {
                print_events(&notifier).await?;
            }
        }
        ["close", id] => {
            // A fresh connection owns nothing, so this is refused silently by
            // design; it exists to demonstrate exactly that.
            let notifier = connect_to_protocol::<fnotif::NotifierMarker>()?;
            notifier.close(id.parse()?).await?;
            println!("close sent for #{id} (ignored unless this connection posted it)");
        }
        ["active"] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            print_active(&m.watch_active().await?);
        }
        ["history"] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            print_history(&m.watch_history().await?);
        }
        ["dismiss", id] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            m.dismiss(id.parse()?).await?;
            println!("dismissed #{id}");
        }
        ["invoke", id, key] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            m.invoke_action(id.parse()?, key).await?;
            println!("invoked {key:?} on #{id}");
        }
        ["shown", id] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            m.mark_shown(id.parse()?).await?;
            println!("marked #{id} shown");
        }
        ["hover", id, state] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            let on = match *state {
                "on" => true,
                "off" => false,
                other => bail!("hover must be on or off, not {other:?}"),
            };
            m.set_hovered(id.parse()?, on).await?;
            println!("hover {state} on #{id}");
        }
        ["remove", id] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            m.remove_from_history(id.parse()?).await?;
            println!("removed #{id} from history");
        }
        ["clear"] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            m.clear_history().await?;
            println!("history cleared");
        }
        ["read"] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            m.mark_history_read().await?;
            println!("history marked read");
        }
        ["dnd", state] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            let on = match *state {
                "on" => true,
                "off" => false,
                other => bail!("dnd must be on or off, not {other:?}"),
            };
            m.set_do_not_disturb(on).await?;
            println!("do-not-disturb {state}");
        }
        ["watch", "active"] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            loop {
                print_active(&m.watch_active().await?);
                println!("--");
            }
        }
        ["watch", "history"] => {
            let m = connect_to_protocol::<fnotif::NotificationsMarker>()?;
            loop {
                print_history(&m.watch_history().await?);
                println!("--");
            }
        }
        // No arguments is how the component itself runs when `explore`
        // resolves it: usage, quietly, and a clean exit.
        [] => println!("{USAGE}"),
        _ => bail!("{USAGE}"),
    }
    Ok(())
}
