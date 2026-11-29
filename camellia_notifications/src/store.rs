// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The notification model (E5) -- the pure half of the daemon.
//!
//! Everything policy-shaped lives here and nothing else does: ids, the active
//! set and its order, expiry deadlines and hover pauses, replace-by-id,
//! per-connection ownership, the active-set caps and eviction, do-not-disturb,
//! the history ring and its unread count, and each sender's event queue.
//! Time is a parameter (`Nanos`, monotonic nanoseconds), so expiry is tested
//! without sleeping; the FIDL half (`main.rs`) owns the one timer and asks
//! [`Store::next_deadline`] when to fire it.
//!
//! **Expiry counts from display, not from posting.** A notification's
//! timer starts when the shell reports it shown ([`Store::mark_shown`]); one
//! queued behind a full toast stack must not expire unseen. Until something
//! marks it shown it never expires -- the daemon cannot know what has been
//! seen -- which is a documented property of a headless session.
//!
//! **Why the timers are here and not in the applet.** `WatchActive` is the
//! single statement of what is on screen; if the renderer owned expiry, "what
//! is showing" would have two authorities, and a renderer restart would
//! resurrect every card. The cost is `SetHovered`, one round trip per
//! enter/leave while a card exists.

use std::collections::{HashMap, VecDeque};

/// Monotonic nanoseconds. A plain integer so this module needs no `zx`.
pub type Nanos = i64;
/// One `Notifier` connection. Allocated by the FIDL half; the store never
/// interprets it beyond equality.
pub type ConnId = u64;

pub const MAX_ACTIVE: usize = 32;
pub const MAX_ACTIVE_PER_CONNECTION: usize = 8;
pub const MAX_HISTORY: usize = 100;
pub const MAX_EVENTS: usize = 64;

/// freedesktop's convention, and GNOME's and COSMIC's: five seconds, and a
/// critical notification stays until acted on.
pub const DEFAULT_TIMEOUT_MS: u32 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Urgency {
    Low = 0,
    #[default]
    Normal = 1,
    Critical = 2,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Action {
    pub key: String,
    pub label: String,
}

/// What a sender posted, as the store keeps it. `timeout_ms` is the sender's
/// request: `None` means the urgency's default, `Some(0)` never.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Notification {
    pub summary: String,
    pub body: String,
    pub app_name: String,
    pub app_icon: String,
    pub urgency: Urgency,
    pub actions: Vec<Action>,
    pub timeout_ms: Option<u32>,
    pub transient: bool,
    pub resident: bool,
}

impl Notification {
    /// The effective lifetime: `None` is "never expires".
    pub fn lifetime_ns(&self) -> Option<Nanos> {
        match (self.timeout_ms, self.urgency) {
            (Some(0), _) => None,
            (Some(ms), _) => Some(ms as Nanos * 1_000_000),
            (None, Urgency::Critical) => None,
            (None, _) => Some(DEFAULT_TIMEOUT_MS as Nanos * 1_000_000),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Expired,
    Dismissed,
    ClosedBySender,
    ActionInvoked,
    Evicted,
    Suppressed,
}

/// Feedback for the sender that posted the notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    ActionInvoked { id: u32, action_key: String },
    Closed { id: u32, reason: CloseReason },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Active {
    pub id: u32,
    pub owner: Option<ConnId>,
    pub notification: Notification,
    pub posted_at: Nanos,
    /// `mark_shown` has been called: the timer is running (or paused).
    pub shown: bool,
    /// When it expires, if it does and is not paused.
    deadline: Option<Nanos>,
    /// While hovered: how much lifetime was left when the pause began.
    paused_remaining: Option<Nanos>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: u32,
    pub notification: Notification,
    pub posted_at: Nanos,
    pub closed_at: Nanos,
    pub reason: CloseReason,
    pub unread: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotifyError {
    /// `summary` empty.
    Invalid,
    /// The connection is at `MAX_ACTIVE_PER_CONNECTION`.
    TooMany,
}

#[derive(Debug, Default)]
pub struct Store {
    next_id: u32,
    /// Newest first.
    active: Vec<Active>,
    /// Newest first, capped at `MAX_HISTORY`.
    history: VecDeque<HistoryEntry>,
    do_not_disturb: bool,
    /// Undelivered events per sender connection, oldest first.
    events: HashMap<ConnId, VecDeque<Event>>,
    /// Bumped by anything a `WatchActive` / `WatchHistory` reader can see.
    /// Each is one number rather than a diff: the readers re-render from the
    /// snapshot, so "changed at all" is the whole question.
    active_generation: u64,
    history_generation: u64,
}

impl Store {
    pub fn new() -> Self {
        Store { next_id: 1, active_generation: 1, history_generation: 1, ..Default::default() }
    }

    // --- reading -----------------------------------------------------------

    pub fn active(&self) -> &[Active] {
        &self.active
    }

    pub fn history(&self) -> impl Iterator<Item = &HistoryEntry> {
        self.history.iter()
    }

    pub fn unread(&self) -> u32 {
        self.history.iter().filter(|e| e.unread).count() as u32
    }

    pub fn do_not_disturb(&self) -> bool {
        self.do_not_disturb
    }

    pub fn active_generation(&self) -> u64 {
        self.active_generation
    }

    pub fn history_generation(&self) -> u64 {
        self.history_generation
    }

    /// The earliest expiry among the unpaused active notifications, or `None`
    /// when nothing is timed -- in which case the daemon holds no timer at
    /// all, so an idle desktop costs nothing.
    pub fn next_deadline(&self) -> Option<Nanos> {
        self.active.iter().filter_map(|a| a.deadline).min()
    }

    // --- senders -------------------------------------------------------------

    /// Post, or replace. Returns the id the sender should keep.
    pub fn notify(
        &mut self,
        conn: ConnId,
        notification: Notification,
        replaces_id: Option<u32>,
        now: Nanos,
    ) -> Result<u32, NotifyError> {
        if notification.summary.trim().is_empty() {
            return Err(NotifyError::Invalid);
        }

        // Replace in place: same id, same position, timer restarted. A foreign
        // or unknown id is simply "absent" -- a sender cannot learn whether an
        // id exists by trying to replace it.
        if let Some(rid) = replaces_id {
            if let Some(a) = self.active.iter_mut().find(|a| a.id == rid && a.owner == Some(conn)) {
                a.notification = notification;
                // A shown card restarts its timer; an unshown one waits for
                // `mark_shown` as before.
                a.deadline =
                    if a.shown { a.notification.lifetime_ns().map(|l| now + l) } else { None };
                a.paused_remaining = None;
                self.active_generation += 1;
                return Ok(rid);
            }
        }

        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);

        // Do-not-disturb: straight to the history, never shown, and the
        // sender is told so. CRITICAL goes through (decision 2).
        if self.do_not_disturb && notification.urgency != Urgency::Critical {
            self.record_history(id, notification, now, now, CloseReason::Suppressed);
            self.push_event(Some(conn), Event::Closed { id, reason: CloseReason::Suppressed });
            return Ok(id);
        }

        if self.active.iter().filter(|a| a.owner == Some(conn)).count() >= MAX_ACTIVE_PER_CONNECTION
        {
            return Err(NotifyError::TooMany);
        }
        if self.active.len() >= MAX_ACTIVE {
            self.evict_one(now);
        }

        self.active.insert(
            0,
            Active {
                id,
                owner: Some(conn),
                notification,
                posted_at: now,
                shown: false,
                deadline: None,
                paused_remaining: None,
            },
        );
        self.active_generation += 1;
        Ok(id)
    }

    /// The sender withdrawing its own notification. `false` if the id is not
    /// this connection's (or not active) -- ignored by the protocol, but the
    /// tests want to see it.
    pub fn close(&mut self, conn: ConnId, id: u32, now: Nanos) -> bool {
        match self.active.iter().position(|a| a.id == id && a.owner == Some(conn)) {
            Some(i) => {
                self.close_at(i, CloseReason::ClosedBySender, now);
                true
            }
            None => false,
        }
    }

    /// Drain a sender's queue. Empty when there is nothing, which is also a
    /// valid first answer to `WatchEvents`.
    pub fn take_events(&mut self, conn: ConnId) -> Vec<Event> {
        self.events.remove(&conn).map(Vec::from).unwrap_or_default()
    }

    pub fn has_events(&self, conn: ConnId) -> bool {
        self.events.get(&conn).is_some_and(|q| !q.is_empty())
    }

    /// The sender's channel closed. **Its notifications stay** -- a
    /// command-line sender posts and exits, and the toast must still show --
    /// so clear their `owner` (preventing future close/action events from
    /// re-creating dead queues in `self.events`) and drop undelivered events.
    pub fn drop_conn(&mut self, conn: ConnId) {
        for a in &mut self.active {
            if a.owner == Some(conn) {
                a.owner = None;
            }
        }
        self.events.remove(&conn);
    }

    // --- the shell -----------------------------------------------------------

    pub fn dismiss(&mut self, id: u32, now: Nanos) -> bool {
        match self.active.iter().position(|a| a.id == id) {
            Some(i) => {
                self.close_at(i, CloseReason::Dismissed, now);
                true
            }
            None => false,
        }
    }

    /// An action, or the body press (`DEFAULT_ACTION_KEY`). The sender hears
    /// it; a non-resident notification then closes.
    pub fn invoke_action(&mut self, id: u32, action_key: &str, now: Nanos) -> bool {
        let Some(i) = self.active.iter().position(|a| a.id == id) else { return false };
        let owner = self.active[i].owner;
        self.push_event(owner, Event::ActionInvoked { id, action_key: action_key.to_string() });
        if !self.active[i].notification.resident {
            self.close_at(i, CloseReason::ActionInvoked, now);
        }
        true
    }

    /// The card is on screen: start the timer. Idempotent.
    pub fn mark_shown(&mut self, id: u32, now: Nanos) {
        let Some(a) = self.active.iter_mut().find(|a| a.id == id) else { return };
        if a.shown {
            return;
        }
        a.shown = true;
        a.deadline = a.notification.lifetime_ns().map(|l| now + l);
        a.paused_remaining = None;
    }

    /// Pause (`true`) or resume (`false`) expiry. Idempotent; a notification
    /// that never expires, or is not yet shown, is unaffected.
    pub fn set_hovered(&mut self, id: u32, hovered: bool, now: Nanos) {
        let Some(a) = self.active.iter_mut().find(|a| a.id == id) else { return };
        match (hovered, a.deadline, a.paused_remaining) {
            (true, Some(deadline), None) => {
                a.paused_remaining = Some((deadline - now).max(0));
                a.deadline = None;
            }
            (false, None, Some(remaining)) => {
                a.deadline = Some(now + remaining);
                a.paused_remaining = None;
            }
            _ => {}
        }
    }

    /// Close everything whose deadline has passed. Returns how many.
    pub fn expire(&mut self, now: Nanos) -> usize {
        let mut n = 0;
        while let Some(i) = self.active.iter().position(|a| a.deadline.is_some_and(|d| d <= now)) {
            self.close_at(i, CloseReason::Expired, now);
            n += 1;
        }
        n
    }

    pub fn remove_from_history(&mut self, id: u32) -> bool {
        let before = self.history.len();
        self.history.retain(|e| e.id != id);
        let changed = self.history.len() != before;
        if changed {
            self.history_generation += 1;
        }
        changed
    }

    pub fn clear_history(&mut self) {
        if !self.history.is_empty() {
            self.history.clear();
            self.history_generation += 1;
        }
    }

    /// U6: the account changed. Nothing of the last account's -- what is
    /// showing, the history, do not disturb, undelivered events -- reaches
    /// the next. Ids keep counting up, so a stale one never matches.
    pub fn forget_account(&mut self) {
        *self = Store {
            next_id: self.next_id,
            active_generation: self.active_generation + 1,
            history_generation: self.history_generation + 1,
            ..Default::default()
        };
    }

    pub fn mark_history_read(&mut self) {
        let mut changed = false;
        for e in self.history.iter_mut() {
            changed |= e.unread;
            e.unread = false;
        }
        if changed {
            self.history_generation += 1;
        }
    }

    /// Both snapshots carry the flag, so both generations move.
    pub fn set_do_not_disturb(&mut self, enabled: bool) {
        if self.do_not_disturb != enabled {
            self.do_not_disturb = enabled;
            self.active_generation += 1;
            self.history_generation += 1;
        }
    }

    // --- internals ---------------------------------------------------------

    fn close_at(&mut self, index: usize, reason: CloseReason, now: Nanos) {
        let a = self.active.remove(index);
        self.active_generation += 1;
        self.push_event(a.owner, Event::Closed { id: a.id, reason });
        if !a.notification.transient {
            self.record_history(a.id, a.notification, a.posted_at, now, reason);
        }
    }

    fn record_history(
        &mut self,
        id: u32,
        notification: Notification,
        posted_at: Nanos,
        closed_at: Nanos,
        reason: CloseReason,
    ) {
        self.history.push_front(HistoryEntry {
            id,
            notification,
            posted_at,
            closed_at,
            reason,
            unread: true,
        });
        self.history.truncate(MAX_HISTORY);
        self.history_generation += 1;
    }

    /// Make room: the oldest of the lowest urgency present. A CRITICAL
    /// notification is evicted only when nothing else is left.
    fn evict_one(&mut self, now: Nanos) {
        let Some(lowest) = self.active.iter().map(|a| a.notification.urgency).min() else { return };
        // Newest first, so the oldest of that urgency is the last match.
        if let Some(i) = self.active.iter().rposition(|a| a.notification.urgency == lowest) {
            self.close_at(i, CloseReason::Evicted, now);
        }
    }

    fn push_event(&mut self, owner: Option<ConnId>, event: Event) {
        let Some(conn) = owner else { return };
        let q = self.events.entry(conn).or_default();
        q.push_back(event);
        while q.len() > MAX_EVENTS {
            q.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Nanos = 1_000_000_000;

    fn n(summary: &str) -> Notification {
        Notification { summary: summary.to_string(), ..Default::default() }
    }

    fn ids(store: &Store) -> Vec<u32> {
        store.active().iter().map(|a| a.id).collect()
    }

    /// Post and mark shown at once: the common case for the timer tests.
    fn post(s: &mut Store, conn: ConnId, n: Notification, now: Nanos) -> u32 {
        let id = s.notify(conn, n, None, now).unwrap();
        s.mark_shown(id, now);
        id
    }

    #[test]
    fn a_notification_is_posted_newest_first_with_the_default_deadline() {
        let mut s = Store::new();
        let a = post(&mut s, 1, n("a"), 0);
        let b = post(&mut s, 1, n("b"), S);
        assert_eq!(ids(&s), vec![b, a]);
        assert_eq!(s.next_deadline(), Some(5 * S));
    }

    #[test]
    fn expiry_counts_from_being_shown_not_from_posting() {
        let mut s = Store::new();
        let a = s.notify(1, n("a"), None, 0).unwrap();
        // Posted, never shown: no timer, never expires.
        assert_eq!(s.next_deadline(), None);
        assert_eq!(s.expire(1_000 * S), 0);
        assert!(!s.active()[0].shown);
        // Shown at 100 s: expires at 105 s.
        s.mark_shown(a, 100 * S);
        assert!(s.active()[0].shown);
        assert_eq!(s.next_deadline(), Some(105 * S));
        s.mark_shown(a, 200 * S); // idempotent: no restart
        assert_eq!(s.next_deadline(), Some(105 * S));
        assert_eq!(s.expire(104 * S), 0);
        assert_eq!(s.expire(105 * S), 1);
        s.mark_shown(999, 0); // unknown: nothing
    }

    #[test]
    fn replace_restarts_only_a_shown_timer() {
        let mut s = Store::new();
        let a = s.notify(1, n("a"), None, 0).unwrap();
        let again = s.notify(1, n("a2"), Some(a), 3 * S).unwrap();
        assert_eq!(again, a);
        assert_eq!(s.next_deadline(), None, "unshown stays unstarted");
        s.mark_shown(a, 10 * S);
        assert_eq!(s.next_deadline(), Some(15 * S));
        s.notify(1, n("a3"), Some(a), 12 * S).unwrap();
        assert_eq!(s.next_deadline(), Some(17 * S), "shown: restarted");
    }

    #[test]
    fn an_empty_summary_is_invalid() {
        let mut s = Store::new();
        assert_eq!(s.notify(1, n("  "), None, 0), Err(NotifyError::Invalid));
        assert!(s.active().is_empty());
    }

    #[test]
    fn expiry_closes_and_records_history_and_tells_the_sender() {
        let mut s = Store::new();
        let id = post(&mut s, 7, n("a"), 0);
        assert_eq!(s.expire(4 * S), 0);
        assert_eq!(s.expire(5 * S), 1);
        assert!(s.active().is_empty());
        assert_eq!(s.next_deadline(), None);
        let h: Vec<_> = s.history().collect();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].reason, CloseReason::Expired);
        assert!(h[0].unread);
        assert_eq!(s.unread(), 1);
        assert_eq!(s.take_events(7), vec![Event::Closed { id, reason: CloseReason::Expired }]);
        assert!(!s.has_events(7));
    }

    #[test]
    fn timeout_zero_and_critical_never_expire() {
        let mut s = Store::new();
        post(&mut s, 1, Notification { timeout_ms: Some(0), ..n("never") }, 0);
        post(&mut s, 1, Notification { urgency: Urgency::Critical, ..n("crit") }, 0);
        assert_eq!(s.next_deadline(), None);
        assert_eq!(s.expire(1_000 * S), 0);
        assert_eq!(s.active().len(), 2);
    }

    #[test]
    fn an_explicit_timeout_is_honoured() {
        let mut s = Store::new();
        post(&mut s, 1, Notification { timeout_ms: Some(250), ..n("a") }, 0);
        assert_eq!(s.next_deadline(), Some(250_000_000));
    }

    #[test]
    fn replace_keeps_the_id_and_position_and_restarts_the_timer() {
        let mut s = Store::new();
        let a = post(&mut s, 1, n("a"), 0);
        let b = post(&mut s, 1, n("b"), 0);
        let again = s.notify(1, n("a2"), Some(a), 3 * S).unwrap();
        assert_eq!(again, a);
        assert_eq!(ids(&s), vec![b, a]);
        assert_eq!(s.active()[1].notification.summary, "a2");
        // b expires at 5 s, a now at 8 s.
        assert_eq!(s.expire(5 * S), 1);
        assert_eq!(ids(&s), vec![a]);
        assert_eq!(s.next_deadline(), Some(8 * S));
    }

    #[test]
    fn replacing_a_foreign_or_unknown_id_posts_fresh() {
        let mut s = Store::new();
        let a = s.notify(1, n("a"), None, 0).unwrap();
        let x = s.notify(2, n("x"), Some(a), 0).unwrap();
        assert_ne!(x, a);
        let y = s.notify(1, n("y"), Some(999), 0).unwrap();
        assert_ne!(y, a);
        assert_eq!(s.active().len(), 3);
    }

    #[test]
    fn a_sender_closes_only_its_own() {
        let mut s = Store::new();
        let a = s.notify(1, n("a"), None, 0).unwrap();
        assert!(!s.close(2, a, S));
        assert_eq!(s.active().len(), 1);
        assert!(s.close(1, a, S));
        assert!(s.active().is_empty());
        assert_eq!(s.history().next().unwrap().reason, CloseReason::ClosedBySender);
    }

    #[test]
    fn a_dropped_connection_keeps_its_notifications_and_loses_its_events() {
        let mut s = Store::new();
        let a = s.notify(1, n("a"), None, 0).unwrap();
        s.invoke_action(a, "default", S);
        assert!(s.has_events(1));
        s.drop_conn(1);
        assert!(!s.has_events(1));
        // A second one, still active after the drop, still expires normally.
        post(&mut s, 1, n("b"), 0);
        s.drop_conn(1);
        assert_eq!(s.active().len(), 1);
        assert_eq!(s.expire(5 * S), 1);
    }

    #[test]
    fn dismiss_and_action_have_their_reasons() {
        let mut s = Store::new();
        let a = s.notify(1, n("a"), None, 0).unwrap();
        let b = s.notify(1, n("b"), None, 0).unwrap();
        assert!(s.dismiss(a, S));
        assert!(s.invoke_action(b, "open", S));
        assert!(!s.dismiss(999, S));
        let reasons: Vec<_> = s.history().map(|e| (e.id, e.reason)).collect();
        assert_eq!(reasons, vec![(b, CloseReason::ActionInvoked), (a, CloseReason::Dismissed)]);
        assert_eq!(
            s.take_events(1),
            vec![
                Event::Closed { id: a, reason: CloseReason::Dismissed },
                Event::ActionInvoked { id: b, action_key: "open".into() },
                Event::Closed { id: b, reason: CloseReason::ActionInvoked },
            ]
        );
    }

    #[test]
    fn a_resident_notification_survives_an_action() {
        let mut s = Store::new();
        let a = s.notify(1, Notification { resident: true, ..n("a") }, None, 0).unwrap();
        assert!(s.invoke_action(a, "default", S));
        assert_eq!(ids(&s), vec![a]);
        assert_eq!(
            s.take_events(1),
            vec![Event::ActionInvoked { id: a, action_key: "default".into() }]
        );
    }

    #[test]
    fn a_transient_notification_leaves_no_history() {
        let mut s = Store::new();
        let a = s.notify(1, Notification { transient: true, ..n("a") }, None, 0).unwrap();
        s.dismiss(a, S);
        assert_eq!(s.history().count(), 0);
        assert_eq!(s.unread(), 0);
        // The sender still hears it.
        assert_eq!(s.take_events(1), vec![Event::Closed { id: a, reason: CloseReason::Dismissed }]);
    }

    #[test]
    fn hover_pauses_and_resumes_with_the_remaining_time() {
        let mut s = Store::new();
        let a = post(&mut s, 1, n("a"), 0);
        s.set_hovered(a, true, 2 * S); // 3 s left
        assert_eq!(s.next_deadline(), None);
        assert_eq!(s.expire(100 * S), 0);
        s.set_hovered(a, true, 100 * S); // idempotent
        s.set_hovered(a, false, 100 * S);
        assert_eq!(s.next_deadline(), Some(103 * S));
        s.set_hovered(a, false, 101 * S); // idempotent
        assert_eq!(s.next_deadline(), Some(103 * S));
        assert_eq!(s.expire(103 * S), 1);
    }

    #[test]
    fn hover_on_a_never_expiring_or_unshown_notification_changes_nothing() {
        let mut s = Store::new();
        let a = post(&mut s, 1, Notification { urgency: Urgency::Critical, ..n("a") }, 0);
        s.set_hovered(a, true, S);
        s.set_hovered(a, false, 2 * S);
        assert_eq!(s.next_deadline(), None);
        let b = s.notify(1, n("b"), None, 0).unwrap();
        s.set_hovered(b, true, S);
        s.set_hovered(b, false, 2 * S);
        assert_eq!(s.next_deadline(), None);
        // Shown after a hover round trip: the timer starts cleanly.
        s.mark_shown(b, 3 * S);
        assert_eq!(s.next_deadline(), Some(8 * S));
    }

    #[test]
    fn do_not_disturb_suppresses_low_and_normal_but_not_critical() {
        let mut s = Store::new();
        s.set_do_not_disturb(true);
        let low = s.notify(1, Notification { urgency: Urgency::Low, ..n("low") }, None, 0).unwrap();
        let normal = s.notify(1, n("normal"), None, 0).unwrap();
        let crit =
            s.notify(1, Notification { urgency: Urgency::Critical, ..n("crit") }, None, 0).unwrap();
        assert_eq!(ids(&s), vec![crit]);
        let h: Vec<_> = s.history().map(|e| (e.id, e.reason)).collect();
        assert_eq!(h, vec![(normal, CloseReason::Suppressed), (low, CloseReason::Suppressed)]);
        assert_eq!(s.unread(), 2);
        assert_eq!(
            s.take_events(1),
            vec![
                Event::Closed { id: low, reason: CloseReason::Suppressed },
                Event::Closed { id: normal, reason: CloseReason::Suppressed },
            ]
        );
    }

    #[test]
    fn do_not_disturb_moves_both_generations_only_on_change() {
        let mut s = Store::new();
        let (a, h) = (s.active_generation(), s.history_generation());
        s.set_do_not_disturb(false);
        assert_eq!((a, h), (s.active_generation(), s.history_generation()));
        s.set_do_not_disturb(true);
        assert!(s.active_generation() > a && s.history_generation() > h);
        assert!(s.do_not_disturb());
    }

    #[test]
    fn the_per_connection_cap_refuses_and_the_global_cap_evicts_the_oldest_lowest() {
        let mut s = Store::new();
        for i in 0..MAX_ACTIVE_PER_CONNECTION {
            s.notify(1, n(&format!("{i}")), None, i as Nanos).unwrap();
        }
        assert_eq!(s.notify(1, n("one too many"), None, 0), Err(NotifyError::TooMany));

        // Fill to the global cap from other connections, all NORMAL except one
        // old LOW and one old CRITICAL.
        let mut s = Store::new();
        let crit =
            s.notify(1, Notification { urgency: Urgency::Critical, ..n("crit") }, None, 0).unwrap();
        let low = s.notify(1, Notification { urgency: Urgency::Low, ..n("low") }, None, 1).unwrap();
        let mut conn = 2;
        while s.active().len() < MAX_ACTIVE {
            s.notify(conn, n("filler"), None, 2).unwrap();
            conn += 1;
        }
        let newest = s.notify(conn, n("newest"), None, 3).unwrap();
        assert_eq!(s.active().len(), MAX_ACTIVE);
        assert!(ids(&s).contains(&newest));
        assert!(ids(&s).contains(&crit));
        assert!(!ids(&s).contains(&low));
        assert_eq!(s.history().next().unwrap().reason, CloseReason::Evicted);
        assert_eq!(s.take_events(1), vec![Event::Closed { id: low, reason: CloseReason::Evicted }]);
    }

    #[test]
    fn the_history_is_capped_newest_first() {
        let mut s = Store::new();
        for i in 0..(MAX_HISTORY + 5) {
            let id = s.notify(1, n(&format!("{i}")), None, 0).unwrap();
            s.dismiss(id, 0);
        }
        let h: Vec<_> = s.history().map(|e| e.notification.summary.clone()).collect();
        assert_eq!(h.len(), MAX_HISTORY);
        assert_eq!(h[0], format!("{}", MAX_HISTORY + 4));
        assert_eq!(h[MAX_HISTORY - 1], "5");
    }

    #[test]
    fn history_read_remove_and_clear() {
        let mut s = Store::new();
        let a = s.notify(1, n("a"), None, 0).unwrap();
        let b = s.notify(1, n("b"), None, 0).unwrap();
        s.dismiss(a, 0);
        s.dismiss(b, 0);
        assert_eq!(s.unread(), 2);
        let g = s.history_generation();
        s.mark_history_read();
        assert_eq!(s.unread(), 0);
        assert!(s.history_generation() > g);
        let g = s.history_generation();
        s.mark_history_read();
        assert_eq!(s.history_generation(), g, "no change, no generation");
        assert!(s.remove_from_history(a));
        assert!(!s.remove_from_history(a));
        assert_eq!(s.history().count(), 1);
        s.clear_history();
        assert_eq!(s.history().count(), 0);
        let g = s.history_generation();
        s.clear_history();
        assert_eq!(s.history_generation(), g);
    }

    #[test]
    fn the_event_queue_is_capped_oldest_dropped() {
        let mut s = Store::new();
        let a = s.notify(1, Notification { resident: true, ..n("a") }, None, 0).unwrap();
        for i in 0..(MAX_EVENTS + 3) {
            s.invoke_action(a, &format!("k{i}"), 0);
        }
        let ev = s.take_events(1);
        assert_eq!(ev.len(), MAX_EVENTS);
        assert_eq!(ev[0], Event::ActionInvoked { id: a, action_key: "k3".into() });
    }

    #[test]
    fn ids_never_repeat_within_a_session() {
        let mut s = Store::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let id = s.notify(1, Notification { transient: true, ..n("x") }, None, 0).unwrap();
            assert!(seen.insert(id));
            s.dismiss(id, 0);
        }
        assert!(!seen.contains(&0));
    }

    #[test]
    fn a_new_account_sees_nothing_of_the_last_ones() {
        let mut s = Store::new();
        let shown = post(&mut s, 1, n("for the last account"), 0);
        post(&mut s, 1, n("also theirs"), 0);
        s.dismiss(shown, 0);
        s.set_do_not_disturb(true);
        let (active, history) = (s.active_generation(), s.history_generation());
        s.forget_account();
        assert!(s.active().is_empty());
        assert_eq!(s.history().count(), 0);
        assert_eq!(s.unread(), 0);
        assert!(!s.do_not_disturb());
        assert!(!s.has_events(1));
        assert!(
            s.active_generation() > active && s.history_generation() > history,
            "watchers hear it"
        );
        let next = post(&mut s, 2, n("the new account's"), 0);
        assert!(next > shown, "ids keep counting up");
    }
}
