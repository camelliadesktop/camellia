// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F3: the screen turns off when idle (f3_power.md §6).
//!
//! After `power.screen_off_minutes` without a key or pointer event (the
//! idle tick the lock uses, U5), the window manager puts its own opaque
//! black fill over everything -- the last child of the root, above the
//! cursor -- and asks Scenic's `DisplayPower` to switch the display off.
//! Where the display can, the fill under it is never seen; where it cannot
//! (`NOT_SUPPORTED`, or no `DisplayPower`: FEMU), the fill *is* the screen
//! off -- the same behaviour, no power saved -- and which happened is logged
//! and published (`root/screen`).
//!
//! **Any input wakes it, and the waking input is swallowed** (operator,
//! 2026-11-25): a key press and its release, or a pointer sample and every
//! sample until the buttons are up, so nothing is typed or clicked blind.

use fidl_fuchsia_ui_display_singleton as display;
use std::collections::HashSet;
use std::time::Duration;

/// The fill's colour.
pub(crate) const FILL: crate::chrome::Rgba = crate::chrome::Rgba::opaque(0, 0, 0);

/// Whether the screen should go off now: a timeout, that much time since
/// the last input, and not off already.
pub(crate) fn off_due(minutes: u32, idle_for: Duration, off: bool) -> bool {
    !off && minutes > 0 && idle_for >= Duration::from_secs(u64::from(minutes) * 60)
}

/// What swallows the input that woke the screen.
#[derive(Debug, Default)]
pub(crate) struct Swallow {
    /// Keys pressed to wake it: their releases are swallowed too.
    keys: HashSet<u32>,
    /// A pointer woke it: samples are swallowed until no button is down.
    pointer: bool,
}

/// A key event's kind, as `input3` gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyEdge {
    Pressed,
    Released,
    /// The key went up while focus moved: the latch must end here too.
    Cancel,
    /// The key is down as focus arrives.
    Sync,
}

impl KeyEdge {
    pub(crate) fn of(type_: fidl_fuchsia_ui_input3::KeyEventType) -> KeyEdge {
        use fidl_fuchsia_ui_input3::KeyEventType as T;
        match type_ {
            T::Pressed => KeyEdge::Pressed,
            T::Cancel => KeyEdge::Cancel,
            T::Sync => KeyEdge::Sync,
            _ => KeyEdge::Released,
        }
    }

    /// Only a person pressing or releasing a key wakes the screen; `SYNC`
    /// and `CANCEL` come from focus moving.
    pub(crate) fn is_user(self) -> bool {
        matches!(self, KeyEdge::Pressed | KeyEdge::Released)
    }
}

impl Swallow {
    /// A key event while the screen is off (it wakes it) or after: whether
    /// to swallow it. SEC3 §5: the waking key's latch ends with its release
    /// or its `CANCEL` (both swallowed: the client never saw the press), and
    /// a `SYNC` for it is swallowed too -- a lossy channel's edges (CLAUDE.md).
    pub(crate) fn key(&mut self, waking: bool, key: u32, edge: KeyEdge) -> bool {
        if waking {
            if edge == KeyEdge::Pressed {
                self.keys.insert(key);
            }
            return true;
        }
        match edge {
            KeyEdge::Pressed => false,
            KeyEdge::Released | KeyEdge::Cancel => self.keys.remove(&key),
            KeyEdge::Sync => self.keys.contains(&key),
        }
    }

    /// A pointer sample while the screen is off (it wakes it) or after:
    /// whether to swallow it.
    pub(crate) fn pointer(&mut self, waking: bool, buttons_down: bool) -> bool {
        if waking {
            self.pointer = buttons_down;
            return true;
        }
        if self.pointer {
            self.pointer = buttons_down;
            return true;
        }
        false
    }
}

/// SEC3 §5: of the requests waiting, the last is the one that matters: an
/// off superseded by an on (a key just as the timeout fired) is never sent.
pub(crate) fn last_wins(first: bool, waiting: impl IntoIterator<Item = bool>) -> bool {
    waiting.into_iter().last().unwrap_or(first)
}

thread_local! {
    /// SEC3 §5: the one queue into the one task that talks to `DisplayPower`.
    static QUEUE: std::cell::RefCell<Option<futures::channel::mpsc::UnboundedSender<bool>>> =
        const { std::cell::RefCell::new(None) };
}

/// Ask Scenic to switch the display off or on; the outcome comes back as
/// `MessageInternal::DisplayPower`, a word for the log and Inspect. SEC3 §5:
/// requests go, in order, through one task and one connection, and only
/// the newest of those waiting is sent -- an off and an on can no longer
/// complete in the wrong order.
pub(crate) fn request(
    on: bool,
    sender: futures::channel::mpsc::UnboundedSender<crate::MessageInternal>,
) {
    QUEUE.with(|queue| {
        let mut queue = queue.borrow_mut();
        if queue.as_ref().is_none_or(|tx| tx.is_closed()) {
            let (tx, rx) = futures::channel::mpsc::unbounded();
            crate::scope::feeds().spawn_local(serve(rx, sender));
            *queue = Some(tx);
        }
        if let Some(tx) = queue.as_ref() {
            let _ = tx.unbounded_send(on);
        }
    });
}

async fn serve(
    mut requests: futures::channel::mpsc::UnboundedReceiver<bool>,
    sender: futures::channel::mpsc::UnboundedSender<crate::MessageInternal>,
) {
    use futures::{FutureExt as _, StreamExt as _};
    let mut proxy: Option<display::DisplayPowerProxy> = None;
    while let Some(first) = requests.next().await {
        let mut waiting = Vec::new();
        while let Some(Some(next)) = requests.next().now_or_never() {
            waiting.push(next);
        }
        let on = last_wins(first, waiting);
        let mode = if on { display::PowerMode::On } else { display::PowerMode::Off };
        if proxy.is_none() {
            match fuchsia_component::client::connect_to_protocol::<display::DisplayPowerMarker>() {
                Ok(p) => proxy = Some(p),
                Err(e) => {
                    log::info!(
                        "F3: no DisplayPower ({e:?}); the screen off is the window manager's fill"
                    );
                    let _ = sender.unbounded_send(crate::MessageInternal::DisplayPower("absent"));
                    continue;
                }
            }
        }
        let Some(p) = proxy.as_ref() else { continue };
        let outcome = match p.set_power_mode(mode).await {
            Ok(Ok(())) => {
                if on {
                    "on"
                } else {
                    "off"
                }
            }
            Ok(Err(status)) => {
                let status = zx::Status::err_from_raw(status);
                log::info!(
                    "F3: the display cannot go {mode:?} ({status}); the window manager's fill stands in"
                );
                "unsupported"
            }
            Err(e) => {
                log::warn!("F3: DisplayPower.SetPowerMode({mode:?}) failed ({e:?})");
                // The next request connects afresh.
                proxy = None;
                "failed"
            }
        };
        let _ = sender.unbounded_send(crate::MessageInternal::DisplayPower(outcome));
    }
}

impl crate::CamelliaWm {
    /// The idle tick's half for the screen.
    pub(crate) fn screen_tick(&mut self, idle_for: Duration) -> Result<(), anyhow::Error> {
        if off_due(self.config.power.screen_off_minutes, idle_for, self.backdrop.screen_off) {
            self.set_screen_off(true)?;
        }
        Ok(())
    }

    /// Turn the screen off (the fill, and the display asked) or back on.
    pub(crate) fn set_screen_off(&mut self, off: bool) -> Result<(), anyhow::Error> {
        if self.backdrop.screen_off == off {
            return Ok(());
        }
        self.backdrop.screen_off = off;
        log::info!("F3: screen {}", if off { "off" } else { "on" });
        if off {
            let display = self.display_rect();
            self.backdrop.screen_fill.set(&self.flatland, FILL, display.w, display.h)?;
            self.flatland
                .add_child(&self.root_transform_id, &self.backdrop.screen_fill.transform_id)?;
        } else {
            self.flatland
                .remove_child(&self.root_transform_id, &self.backdrop.screen_fill.transform_id)?;
        }
        self.inspect.record_screen_off(off);
        request(!off, self.internal_sender.clone());
        self.queue_present();
        Ok(())
    }

    /// A key event: wakes a screen that is off, and says whether the event
    /// is swallowed (the waking press, and its release).
    pub(crate) fn screen_key(
        &mut self,
        key: Option<u32>,
        edge: KeyEdge,
    ) -> Result<bool, anyhow::Error> {
        // SEC3 §5: focus moving (SYNC, CANCEL) does not wake the screen.
        let waking = self.backdrop.screen_off && edge.is_user();
        if waking {
            self.set_screen_off(false)?;
        }
        Ok(match key {
            Some(k) => self.backdrop.screen_swallow.key(waking, k, edge),
            None => waking,
        })
    }

    /// A pointer sample: as [`Self::screen_key`].
    pub(crate) fn screen_pointer(&mut self, buttons_down: bool) -> Result<bool, anyhow::Error> {
        let waking = self.backdrop.screen_off;
        if waking {
            self.set_screen_off(false)?;
        }
        Ok(self.backdrop.screen_swallow.pointer(waking, buttons_down))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_after_the_timeout_once_and_never_with_zero() {
        let ten = Duration::from_secs(600);
        assert!(off_due(10, ten, false));
        assert!(!off_due(10, ten - Duration::from_secs(1), false));
        assert!(!off_due(10, ten, true), "off already");
        assert!(!off_due(0, ten * 100, false), "0 is never");
    }

    #[test]
    fn the_waking_key_and_its_release_are_swallowed_and_nothing_else() {
        let mut s = Swallow::default();
        use KeyEdge::*;
        assert!(s.key(true, 30, Pressed), "the press that woke it");
        assert!(!s.key(false, 31, Pressed), "another key, after: delivered");
        assert!(!s.key(false, 31, Released));
        assert!(s.key(false, 30, Released), "the waking key's release");
        assert!(!s.key(false, 30, Released), "once");
    }

    #[test]
    fn a_waking_click_is_swallowed_until_the_buttons_are_up() {
        let mut s = Swallow::default();
        assert!(s.pointer(true, true), "the press that woke it");
        assert!(s.pointer(false, true), "the drag that follows");
        assert!(s.pointer(false, false), "the release");
        assert!(!s.pointer(false, false), "then everything is delivered");
        assert!(!s.pointer(false, true));

        let mut moved = Swallow::default();
        assert!(moved.pointer(true, false), "a move that woke it");
        assert!(!moved.pointer(false, false), "only that sample");
    }

    /// SEC3 §5: the latch ends with a CANCEL as with a release, and a SYNC
    /// for the waking key is swallowed; neither wakes the screen.
    #[test]
    fn cancel_ends_the_latch_and_sync_is_swallowed() {
        use KeyEdge::*;
        let mut s = Swallow::default();
        assert!(s.key(true, 30, Pressed));
        assert!(s.key(false, 30, Sync), "focus arrived while it is held: still unseen");
        assert!(s.key(false, 30, Cancel), "focus left: swallowed, and the latch ends");
        assert!(!s.key(false, 30, Pressed), "the next press is the client's");
        assert!(!s.key(false, 30, Released), "and so is its release");
        assert!(!Sync.is_user() && !Cancel.is_user() && Pressed.is_user());
    }

    /// SEC3 §5: of the waiting requests the newest is sent.
    #[test]
    fn the_last_request_wins() {
        assert!(!last_wins(false, std::iter::empty()));
        assert!(last_wins(false, [true]), "off then on: on");
        assert!(!last_wins(true, [false, true, false]));
    }
}
