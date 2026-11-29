// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G7 -- write-behind persistence. A burst of edits (a spin button held down,
//! a slider committed several times in a row, a script driving
//! `settings-ctl`) used to rewrite its file once per edit. Each edit now only
//! marks its document dirty; one task writes every dirty document once, a
//! fixed `delay` after the first mark of a batch. The window is fixed rather
//! than restarted by each mark, so a continuous stream of edits is still
//! written at most once per `delay` and the file is never more than `delay`
//! behind.
//!
//! The cost is on the record: an edit made in the last `delay` before the
//! provider dies is not on disk. It is still published to every watcher at
//! once -- only the file lags -- and a desktop that loses the last half second
//! of a settings drag on a crash has lost nothing it cannot redo.

use fuchsia_async as fasync;
use futures::channel::mpsc;
use futures::{FutureExt, StreamExt, select};

/// Which document an edit dirtied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Config,
    Library,
    Theme,
}

/// U6: whose copy of a document a write is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The machine's, on the system volume.
    Machine,
    /// The account logged in at the given epoch. A write whose account has
    /// since changed is dropped, never written into the next account's.
    User(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Doc {
    pub kind: Kind,
    pub scope: Scope,
}

impl Doc {
    pub const fn new(kind: Kind, scope: Scope) -> Self {
        Self { kind, scope }
    }
}

/// How long after the first edit of a batch the provider writes.
pub const DELAY_MS: i64 = 500;

/// Receive dirty marks until the channel closes; after each first mark, wait
/// `delay` for more, then call `write` once per distinct document. A close
/// during the wait still writes what was pending before returning.
pub async fn write_behind(
    mut rx: mpsc::UnboundedReceiver<Doc>,
    delay: fasync::MonotonicDuration,
    mut write: impl FnMut(Doc),
) {
    while let Some(first) = rx.next().await {
        let mut dirty = vec![first];
        // `Timer` is not `Unpin` (B11 met the same), so it is boxed.
        let mut timer = Box::pin(fasync::Timer::new(delay)).fuse();
        let mut closed = false;
        loop {
            select! {
                doc = rx.next() => match doc {
                    Some(d) => {
                        if !dirty.contains(&d) {
                            dirty.push(d);
                        }
                    }
                    None => {
                        closed = true;
                        break;
                    }
                },
                () = timer => break,
            }
        }
        for d in dirty {
            write(d);
        }
        if closed {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: Doc = Doc::new(Kind::Config, Scope::Machine);
    const THEME: Doc = Doc::new(Kind::Theme, Scope::Machine);
    const LIBRARY: Doc = Doc::new(Kind::Library, Scope::Machine);
    use std::cell::RefCell;
    use std::rc::Rc;

    fn short() -> fasync::MonotonicDuration {
        fasync::MonotonicDuration::from_millis(20)
    }

    /// The point of the task: a burst of edits is one write per document.
    #[fuchsia::test]
    async fn a_burst_writes_each_document_once() {
        let (tx, rx) = mpsc::unbounded();
        for _ in 0..50 {
            tx.unbounded_send(CONFIG).unwrap();
        }
        tx.unbounded_send(THEME).unwrap();
        tx.unbounded_send(CONFIG).unwrap();
        drop(tx);
        let writes = Rc::new(RefCell::new(Vec::new()));
        let w = writes.clone();
        write_behind(rx, short(), move |d| w.borrow_mut().push(d)).await;
        assert_eq!(*writes.borrow(), vec![CONFIG, THEME]);
    }

    /// Edits separated by more than the delay are written separately --
    /// nothing is held back indefinitely.
    #[fuchsia::test]
    async fn quiet_periods_each_get_their_write() {
        let (tx, rx) = mpsc::unbounded();
        let writes = Rc::new(RefCell::new(Vec::new()));
        let w = writes.clone();
        let task = fasync::Task::local(write_behind(rx, short(), move |d| w.borrow_mut().push(d)));
        tx.unbounded_send(LIBRARY).unwrap();
        fasync::Timer::new(fasync::MonotonicDuration::from_millis(80)).await;
        assert_eq!(*writes.borrow(), vec![LIBRARY], "written after the quiet period");
        tx.unbounded_send(LIBRARY).unwrap();
        drop(tx);
        task.await;
        assert_eq!(*writes.borrow(), vec![LIBRARY, LIBRARY]);
    }

    #[fuchsia::test]
    async fn nothing_marked_means_nothing_written() {
        let (tx, rx) = mpsc::unbounded::<Doc>();
        drop(tx);
        let writes = Rc::new(RefCell::new(0));
        let w = writes.clone();
        write_behind(rx, short(), move |_| *w.borrow_mut() += 1).await;
        assert_eq!(*writes.borrow(), 0);
    }

    /// U6: the same document for two accounts is two writes.
    #[fuchsia::test]
    async fn each_scope_is_its_own_document() {
        let (tx, rx) = mpsc::unbounded();
        let first = Doc::new(Kind::Config, Scope::User(1));
        let second = Doc::new(Kind::Config, Scope::User(2));
        tx.unbounded_send(first).unwrap();
        tx.unbounded_send(second).unwrap();
        tx.unbounded_send(first).unwrap();
        drop(tx);
        let writes = Rc::new(RefCell::new(Vec::new()));
        let w = writes.clone();
        write_behind(rx, short(), move |d| w.borrow_mut().push(d)).await;
        assert_eq!(*writes.borrow(), vec![first, second]);
    }
}
