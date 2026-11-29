// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! One launch per app id within Dt (p1a_app_identity.md §9.4).
//!
//! A `Launch` for an id joins the previous launch of that id while it is in
//! flight, or within `window` of when it started; otherwise it starts a new
//! one. A double click, or a dock click and an Open With together, open the
//! app once and are answered by the same result. Time is passed in, so the
//! rule is tested without a clock.

use futures::FutureExt;
use futures::future::{LocalBoxFuture, Shared};
use std::collections::HashMap;
use std::time::Duration;

/// A launch other callers can join.
pub type Joinable<T> = Shared<LocalBoxFuture<'static, T>>;

struct Recent<T: Clone> {
    started: Duration,
    launch: Joinable<T>,
}

/// Recent launches by app id. `T` is the launch's result.
pub struct Coalescer<T: Clone> {
    window: Duration,
    recent: HashMap<String, Recent<T>>,
}

impl<T: Clone + 'static> Coalescer<T> {
    pub fn new(window: Duration) -> Self {
        Self { window, recent: HashMap::new() }
    }

    /// The launch to await for `id` at time `now`: the recent one if it is in
    /// flight or started less than the window ago, else a new one from
    /// `start`. The second value is whether `start` was used.
    pub fn launch(
        &mut self,
        id: &str,
        now: Duration,
        start: impl FnOnce() -> LocalBoxFuture<'static, T>,
    ) -> (Joinable<T>, bool) {
        // Forget finished launches older than the window, so the map holds
        // only what can still be joined.
        let window = self.window;
        self.recent
            .retain(|_, r| r.launch.peek().is_none() || now.saturating_sub(r.started) < window);
        if let Some(r) = self.recent.get(id) {
            return (r.launch.clone(), false);
        }
        let launch = start().shared();
        self.recent.insert(id.to_string(), Recent { started: now, launch: launch.clone() });
        (launch, true)
    }

    /// Remove and return any tracked launch for `id` (used when uninstalling
    /// so an in-flight launch can be awaited and its cached entry evicted).
    pub fn take(&mut self, id: &str) -> Option<Joinable<T>> {
        self.recent.remove(id).map(|r| r.launch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::channel::oneshot;
    use futures::executor::block_on;
    use std::cell::Cell;
    use std::rc::Rc;

    const DT: Duration = Duration::from_millis(1000);

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    fn counting(
        starts: &Rc<Cell<u32>>,
        value: u32,
    ) -> impl FnOnce() -> LocalBoxFuture<'static, u32> {
        let starts = starts.clone();
        move || {
            starts.set(starts.get() + 1);
            async move { value }.boxed_local()
        }
    }

    #[test]
    fn calls_within_the_window_share_one_launch() {
        let starts = Rc::new(Cell::new(0));
        let mut c = Coalescer::new(DT);
        let (a, started_a) = c.launch("app", ms(0), counting(&starts, 1));
        let (b, started_b) = c.launch("app", ms(10), counting(&starts, 2));
        let (d, started_d) = c.launch("app", ms(999), counting(&starts, 3));
        assert_eq!((started_a, started_b, started_d), (true, false, false));
        assert_eq!(starts.get(), 1);
        assert_eq!(block_on(a), 1);
        assert_eq!(block_on(b), 1, "answered by the first launch");
        assert_eq!(block_on(d), 1);
    }

    #[test]
    fn a_finished_launch_older_than_the_window_is_not_joined() {
        let starts = Rc::new(Cell::new(0));
        let mut c = Coalescer::new(DT);
        let (a, _) = c.launch("app", ms(0), counting(&starts, 1));
        assert_eq!(block_on(a), 1);
        let (b, started) = c.launch("app", ms(1000), counting(&starts, 2));
        assert!(started);
        assert_eq!(block_on(b), 2);
        assert_eq!(starts.get(), 2);
    }

    #[test]
    fn a_launch_in_flight_is_joined_however_long_it_takes() {
        let starts = Rc::new(Cell::new(0));
        let mut c = Coalescer::new(DT);
        let (tx, rx) = oneshot::channel::<u32>();
        let s = starts.clone();
        let (a, _) = c.launch("app", ms(0), move || {
            s.set(s.get() + 1);
            async move { rx.await.unwrap() }.boxed_local()
        });
        let (b, started) = c.launch("app", ms(5000), counting(&starts, 9));
        assert!(!started, "still in flight");
        tx.send(7).unwrap();
        assert_eq!((block_on(a), block_on(b)), (7, 7));
        assert_eq!(starts.get(), 1);
    }

    #[test]
    fn ids_are_independent() {
        let starts = Rc::new(Cell::new(0));
        let mut c = Coalescer::new(DT);
        let (_, a) = c.launch("one", ms(0), counting(&starts, 1));
        let (_, b) = c.launch("two", ms(0), counting(&starts, 2));
        assert!(a && b);
        assert_eq!(starts.get(), 2);
    }
}
