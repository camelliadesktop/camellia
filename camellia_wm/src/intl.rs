// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G8a: the shell fleet follows the interface language. The decisions are
//! `layout/intl_gate.rs`'s; this is the profile feed, the boot wait, the
//! deadline and the Inspect node (`intl/`).

use crate::layout::intl_gate::{self, Decision, Key};
use crate::messages::MessageInternal;
use crate::wm::CamelliaWm;
use fidl_fuchsia_intl as fintl;
use fuchsia_async as fasync;
use futures::StreamExt;
use futures::channel::mpsc::UnboundedSender;
use log::info;

/// Boot (§5.4): the profile's languages once they hold what the settings
/// service will write for `section`, or when [`intl_gate::WAIT_MS`] is up
/// the last profile read. Every call is inside that deadline: a slow or
/// wedged `core/intl` delays the shell by 2 s at most. `None` with no
/// profile read in time, or without a `PropertyProvider` (a test realm).
pub(crate) async fn boot_profile(section: &intl_gate::Section) -> Option<Vec<String>> {
    use futures::FutureExt;
    let provider =
        fuchsia_component::client::connect_to_protocol::<fintl::PropertyProviderMarker>().ok()?;
    let mut last: Option<Vec<String>> = None;
    let ready = {
        let last = &mut last;
        async move {
            let mut events = provider.take_event_stream();
            loop {
                let locales = camellia_intl::locales(&provider.get_profile().await.ok()?);
                let done = intl_gate::boot_ready(&intl_gate::key_of(&locales), section);
                *last = Some(locales);
                if done {
                    return Some(());
                }
                match events.next().await {
                    Some(Ok(_)) => {}
                    _ => return None,
                }
            }
        }
    };
    let timer =
        fasync::Timer::new(fasync::MonotonicDuration::from_millis(intl_gate::WAIT_MS as i64));
    let outcome = futures::select! {
        done = std::pin::pin!(ready.fuse()) => done,
        () = std::pin::pin!(timer.fuse()) => {
            info!("G8a: the profile did not match within {} ms; launching the shell", intl_gate::WAIT_MS);
            None
        }
    };
    if outcome.is_some() {
        info!("G8a: launching the shell in {last:?}");
    }
    last
}

/// The profile's locales, at start and on every change. Ends if there was
/// never a `PropertyProvider`: no language gate.
pub(crate) fn watch_profile(sender: UnboundedSender<MessageInternal>) {
    crate::scope::feeds().spawn_local(camellia_intl::watch_profile(move |profile| {
        let locales = camellia_intl::locales(&profile);
        sender.unbounded_send(MessageInternal::IntlProfile { locales }).is_ok()
    }));
}

/// `intl/` in the WM's Inspect tree: the profile's first locale as it came
/// (with its `-u-` keywords), the languages the fleet runs, and the
/// relaunches the gate has made.
pub(crate) struct IntlInspect {
    profile_locale: fuchsia_inspect::StringProperty,
    shell_languages: fuchsia_inspect::StringProperty,
    relaunches: fuchsia_inspect::UintProperty,
    last_reason: fuchsia_inspect::StringProperty,
    /// The profile's first locale when the fleet last (re)launched: a zone
    /// change that relaunched would show its `-tz-` here.
    relaunch_profile: fuchsia_inspect::StringProperty,
    /// The profile's first locale as last reported.
    profile: String,
    _node: fuchsia_inspect::Node,
}

impl IntlInspect {
    pub(crate) fn new(parent: &fuchsia_inspect::Node) -> Self {
        let node = parent.create_child("intl");
        Self {
            profile_locale: node.create_string("profile_locale", ""),
            shell_languages: node.create_string("shell_languages", ""),
            relaunches: node.create_uint("relaunches", 0),
            last_reason: node.create_string("last_reason", ""),
            relaunch_profile: node.create_string("relaunch_profile", ""),
            profile: String::new(),
            _node: node,
        }
    }
}

impl CamelliaWm {
    /// Act on a gate decision: relaunch the fleet (never the greeter).
    pub(crate) async fn apply_intl(&mut self, decision: Decision) {
        use fuchsia_inspect::{NumericProperty, Property};
        let Decision::Relaunch(reason) = decision else { return };
        info!(
            "G8a: relaunching the shell ({reason:?}): {:?} -> {:?}",
            self.session.intl.running(),
            self.session.intl.profile()
        );
        self.relaunch_shell_fleet().await;
        self.session.intl.launched();
        self.intl_inspect.relaunches.add(1);
        self.intl_inspect.last_reason.set(&format!("{reason:?}"));
        self.record_intl();
    }

    /// The fleet (re)launched: what it runs, and the profile it started on.
    pub(crate) fn record_intl(&mut self) {
        use fuchsia_inspect::Property;
        let join = |k: Option<&Key>| k.map(|k| k.join(",")).unwrap_or_default();
        self.intl_inspect.shell_languages.set(&join(self.session.intl.running()));
        self.intl_inspect.relaunch_profile.set(&self.intl_inspect.profile);
    }

    pub(crate) async fn on_intl_profile(&mut self, locales: Vec<String>) {
        use fuchsia_inspect::Property;
        self.intl_inspect.profile = locales.first().cloned().unwrap_or_default();
        self.intl_inspect.profile_locale.set(&self.intl_inspect.profile);
        let decision = self.session.intl.on_profile(intl_gate::key_of(&locales));
        self.apply_intl(decision).await;
    }

    /// U4: the account changed; the relaunch waits for its languages.
    pub(crate) async fn on_intl_account_changed(&mut self, logged_in: bool) {
        let decision =
            self.session.intl.on_account_changed(logged_in, crate::shell::now_ms() as u64);
        if decision == Decision::Wait {
            let sender = self.internal_sender.clone();
            crate::scope::jobs().spawn_local(async move {
                fasync::Timer::new(fasync::MonotonicDuration::from_millis(
                    intl_gate::WAIT_MS as i64,
                ))
                .await;
                let _ = sender.unbounded_send(MessageInternal::IntlDeadline);
            });
        }
        self.apply_intl(decision).await;
    }

    pub(crate) async fn on_intl_deadline(&mut self) {
        let decision = self.session.intl.on_deadline(crate::shell::now_ms() as u64);
        self.apply_intl(decision).await;
    }

    pub(crate) async fn on_intl_config(&mut self, text: &str) {
        let decision =
            self.session.intl.on_config(intl_gate::section(text), crate::shell::now_ms() as u64);
        self.apply_intl(decision).await;
    }
}
