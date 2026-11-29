// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The swapchain's bookkeeping, with no Vulkan and no FIDL in it, so every
//! transition is unit-tested off-device (`documentation/w0_w3a_wgpu_backend.md`
//! §4.5, §8).
//!
//! Each slot is one sysmem image. Two facts are tracked per slot, and they are
//! independent:
//!
//! - **Where it is in the frame cycle** ([`SlotState`]): free, acquired by a
//!   render, rendered and released to the compositor but not yet presented,
//!   or presented (shown, or queued to be) until Flatland's release fence
//!   gives it back.
//! - **Which side owns the image in Vulkan's sense** ([`Owner`]). Between
//!   frames the image belongs to `VK_QUEUE_FAMILY_FOREIGN_EXT` (Flatland) in
//!   layout `GENERAL`; while rendering it belongs to our queue family in
//!   `COLOR_ATTACHMENT_OPTIMAL`. A fresh image has never been written, so the
//!   first acquire needs no transfer (its contents are undefined anyway); an
//!   acquire whose render was abandoned leaves the image ours, so the next
//!   acquire must not transfer it again.

/// Where a slot is in the frame cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotState {
    Free,
    /// Handed to a render.
    Acquired,
    /// Rendered and released to the foreign queue family; waiting for the
    /// present that names it.
    Submitted,
    /// Named by a present; free again when Flatland's release fence fires.
    Presented,
}

/// Who owns the image, in Vulkan's queue-family sense.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// Never used: layout `UNDEFINED`, no owner yet.
    Fresh,
    /// `VK_QUEUE_FAMILY_FOREIGN_EXT`, layout `GENERAL`.
    Foreign,
    /// Our queue family, layout `COLOR_ATTACHMENT_OPTIMAL`.
    Local,
}

/// What [`SlotModel::acquire`] hands out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Acquired {
    pub index: usize,
    /// The image must be acquired from the foreign queue family (layout
    /// `GENERAL` -> `COLOR_ATTACHMENT_OPTIMAL`) before the render.
    pub transfer_from_foreign: bool,
    /// Buffer age, as EGL defines it: how many frames ago this image's
    /// contents were the newest frame; 0 if they are undefined.
    pub age: u8,
}

/// A transition the model refused. A refusal leaves the model unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotError {
    /// Every slot is acquired, waiting to be presented, or on screen.
    NoFreeSlot,
    OutOfRange {
        index: usize,
    },
    WrongState {
        index: usize,
        expected: SlotState,
        found: SlotState,
    },
}

impl std::fmt::Display for SlotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SlotError::NoFreeSlot => write!(f, "no free swapchain image"),
            SlotError::OutOfRange { index } => write!(f, "swapchain image {index} out of range"),
            SlotError::WrongState { index, expected, found } => {
                write!(f, "swapchain image {index} is {found:?}, expected {expected:?}")
            }
        }
    }
}

impl std::error::Error for SlotError {}

#[derive(Clone, Copy, Debug)]
struct Slot {
    state: SlotState,
    owner: Owner,
    /// Value of `SlotModel::frames` when this slot was last submitted; 0 if
    /// never.
    written_at: u64,
}

#[derive(Debug)]
pub struct SlotModel {
    slots: Vec<Slot>,
    /// Frames submitted so far (the newest frame's number).
    frames: u64,
    /// Round-robin start for the next acquire, so free slots are used in
    /// turn rather than the lowest index always winning (which would keep
    /// one image hot and starve buffer-age reuse of the others).
    next: usize,
}

impl SlotModel {
    pub fn new(count: usize) -> Self {
        SlotModel {
            slots: vec![Slot { state: SlotState::Free, owner: Owner::Fresh, written_at: 0 }; count],
            frames: 0,
            next: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn state(&self, index: usize) -> Option<SlotState> {
        self.slots.get(index).map(|s| s.state)
    }

    pub fn owner(&self, index: usize) -> Option<Owner> {
        self.slots.get(index).map(|s| s.owner)
    }

    pub fn count_in(&self, state: SlotState) -> usize {
        self.slots.iter().filter(|s| s.state == state).count()
    }

    /// What [`Self::acquire`] would hand out, changing nothing: lets the
    /// caller do the work an acquire needs (the ownership transfer) before
    /// committing to it, so a failure leaves nothing to undo.
    pub fn peek(&self) -> Result<Acquired, SlotError> {
        let n = self.slots.len();
        let index = (0..n)
            .map(|i| (self.next + i) % n)
            .find(|&i| self.slots[i].state == SlotState::Free)
            .ok_or(SlotError::NoFreeSlot)?;
        self.peek_index(index)
    }

    /// [`Self::peek`] for a slot the caller chose (the runtime's buffer pool
    /// picks the index; this model follows it).
    pub fn peek_index(&self, index: usize) -> Result<Acquired, SlotError> {
        self.expect(index, SlotState::Free)?;
        let slot = &self.slots[index];
        let age = if slot.written_at == 0 {
            0
        } else {
            u8::try_from(self.frames - slot.written_at + 1).unwrap_or(u8::MAX)
        };
        Ok(Acquired { index, transfer_from_foreign: slot.owner == Owner::Foreign, age })
    }

    /// Takes the next free slot and makes it ours.
    pub fn acquire(&mut self) -> Result<Acquired, SlotError> {
        let acquired = self.peek()?;
        self.take(acquired);
        Ok(acquired)
    }

    /// Takes slot `index`, which must be free, and makes it ours.
    pub fn acquire_index(&mut self, index: usize) -> Result<Acquired, SlotError> {
        let acquired = self.peek_index(index)?;
        self.take(acquired);
        Ok(acquired)
    }

    fn take(&mut self, acquired: Acquired) {
        self.next = (acquired.index + 1) % self.slots.len();
        let slot = &mut self.slots[acquired.index];
        slot.state = SlotState::Acquired;
        slot.owner = Owner::Local;
    }

    /// The render into `index` was submitted, followed by the release to the
    /// foreign queue family.
    pub fn submitted(&mut self, index: usize) -> Result<(), SlotError> {
        self.expect(index, SlotState::Acquired)?;
        self.frames += 1;
        let slot = &mut self.slots[index];
        slot.state = SlotState::Submitted;
        slot.owner = Owner::Foreign;
        slot.written_at = self.frames;
        Ok(())
    }

    /// The render into `index` never happened (iced failed before
    /// submitting). The image stays ours, so the next acquire of it must not
    /// transfer it from the foreign family again; its contents are as they
    /// were, or undefined if the acquire was its first.
    pub fn abandon(&mut self, index: usize) -> Result<(), SlotError> {
        self.expect(index, SlotState::Acquired)?;
        self.slots[index].state = SlotState::Free;
        Ok(())
    }

    /// A present named `index`.
    pub fn presented(&mut self, index: usize) -> Result<(), SlotError> {
        self.expect(index, SlotState::Submitted)?;
        self.slots[index].state = SlotState::Presented;
        Ok(())
    }

    /// A submitted frame that will never be presented (it is stale, or the
    /// window went): it goes straight back to the pool, still foreign-owned.
    pub fn discard(&mut self, index: usize) -> Result<(), SlotError> {
        self.expect(index, SlotState::Submitted)?;
        self.slots[index].state = SlotState::Free;
        Ok(())
    }

    /// Flatland's release fence for `index` fired.
    pub fn released(&mut self, index: usize) -> Result<(), SlotError> {
        self.expect(index, SlotState::Presented)?;
        self.slots[index].state = SlotState::Free;
        Ok(())
    }

    /// The runtime's pool freed `index`, whichever way: a release fence (it
    /// was presented) or a frame superseded or made obsolete before its
    /// present (it was only submitted). A free slot stays free; an acquired
    /// one is refused (its render is still running).
    pub fn recycle(&mut self, index: usize) -> Result<(), SlotError> {
        match self.state(index).ok_or(SlotError::OutOfRange { index })? {
            SlotState::Free => Ok(()),
            SlotState::Submitted => self.discard(index),
            SlotState::Presented => self.released(index),
            found @ SlotState::Acquired => {
                Err(SlotError::WrongState { index, expected: SlotState::Presented, found })
            }
        }
    }

    fn expect(&self, index: usize, expected: SlotState) -> Result<(), SlotError> {
        let found = self.state(index).ok_or(SlotError::OutOfRange { index })?;
        if found != expected {
            return Err(SlotError::WrongState { index, expected, found });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One whole frame: acquire, submit, present.
    fn frame(m: &mut SlotModel) -> Acquired {
        let a = m.acquire().expect("acquire");
        m.submitted(a.index).expect("submitted");
        m.presented(a.index).expect("presented");
        a
    }

    #[test]
    fn a_fresh_slot_needs_no_transfer_and_has_no_age() {
        let mut m = SlotModel::new(3);
        let a = m.acquire().unwrap();
        assert_eq!(a, Acquired { index: 0, transfer_from_foreign: false, age: 0 });
        assert_eq!(m.owner(0), Some(Owner::Local));
    }

    #[test]
    fn slots_are_used_in_turn() {
        let mut m = SlotModel::new(3);
        let mut seen = vec![];
        for _ in 0..6 {
            let a = frame(&mut m);
            seen.push(a.index);
            m.released(a.index).unwrap();
        }
        assert_eq!(seen, [0, 1, 2, 0, 1, 2]);
    }

    #[test]
    fn a_reused_slot_comes_back_from_the_foreign_family() {
        let mut m = SlotModel::new(1);
        let a = frame(&mut m);
        assert_eq!(m.owner(a.index), Some(Owner::Foreign));
        m.released(a.index).unwrap();
        let b = m.acquire().unwrap();
        assert!(b.transfer_from_foreign);
    }

    /// The case the owner field exists for: an acquire whose render never
    /// happened has already taken the image from the foreign family, so
    /// taking it again would be a transfer from a family that no longer owns
    /// it (and from a layout the image is not in).
    #[test]
    fn an_abandoned_acquire_is_not_transferred_twice() {
        let mut m = SlotModel::new(1);
        let a = frame(&mut m);
        m.released(a.index).unwrap();
        let b = m.acquire().unwrap();
        assert!(b.transfer_from_foreign);
        m.abandon(b.index).unwrap();
        assert_eq!(m.state(b.index), Some(SlotState::Free));
        let c = m.acquire().unwrap();
        assert!(!c.transfer_from_foreign, "already ours");
        assert_eq!(c.age, b.age, "an abandoned render writes nothing");
    }

    #[test]
    fn age_counts_frames_since_the_slot_was_newest() {
        let mut m = SlotModel::new(3);
        for _ in 0..3 {
            let a = frame(&mut m);
            m.released(a.index).unwrap();
        }
        // Slot 0 was frame 1 of 3: two frames newer since, so age 3.
        let a = m.acquire().unwrap();
        assert_eq!((a.index, a.age), (0, 3));
    }

    #[test]
    fn age_saturates() {
        let mut m = SlotModel::new(2);
        let first = frame(&mut m);
        m.released(first.index).unwrap();
        // 400 frames go by elsewhere.
        m.frames += 400;
        let other = m.acquire().unwrap();
        assert_eq!(other.index, 1);
        m.abandon(other.index).unwrap();
        let a = m.acquire().unwrap();
        assert_eq!((a.index, a.age), (0, u8::MAX));
    }

    #[test]
    fn every_slot_busy_is_no_free_slot_and_changes_nothing() {
        let mut m = SlotModel::new(3);
        let on_screen = frame(&mut m).index;
        let queued = m.acquire().unwrap().index;
        m.submitted(queued).unwrap();
        let rendering = m.acquire().unwrap().index;
        assert_eq!(m.acquire(), Err(SlotError::NoFreeSlot));
        assert_eq!(m.state(on_screen), Some(SlotState::Presented));
        assert_eq!(m.state(queued), Some(SlotState::Submitted));
        assert_eq!(m.state(rendering), Some(SlotState::Acquired));
        m.released(on_screen).unwrap();
        assert_eq!(m.acquire().unwrap().index, on_screen);
    }

    #[test]
    fn a_discarded_frame_is_free_and_foreign() {
        let mut m = SlotModel::new(1);
        let a = m.acquire().unwrap();
        m.submitted(a.index).unwrap();
        m.discard(a.index).unwrap();
        assert_eq!(m.state(a.index), Some(SlotState::Free));
        assert!(m.acquire().unwrap().transfer_from_foreign);
    }

    #[test]
    fn out_of_order_transitions_are_refused_without_effect() {
        let mut m = SlotModel::new(2);
        assert_eq!(
            m.submitted(0),
            Err(SlotError::WrongState {
                index: 0,
                expected: SlotState::Acquired,
                found: SlotState::Free
            })
        );
        assert_eq!(
            m.released(0),
            Err(SlotError::WrongState {
                index: 0,
                expected: SlotState::Presented,
                found: SlotState::Free
            })
        );
        let a = m.acquire().unwrap();
        assert!(m.presented(a.index).is_err(), "not submitted yet");
        assert!(m.released(a.index).is_err(), "not presented yet");
        assert_eq!(m.state(a.index), Some(SlotState::Acquired));
        assert_eq!(m.submitted(7), Err(SlotError::OutOfRange { index: 7 }));
        m.submitted(a.index).unwrap();
        assert!(m.submitted(a.index).is_err(), "submitted twice");
        assert!(m.abandon(a.index).is_err(), "already submitted");
    }

    #[test]
    fn peek_is_what_acquire_takes_and_changes_nothing() {
        let mut m = SlotModel::new(2);
        let a = frame(&mut m);
        m.released(a.index).unwrap();
        let other = m.acquire().unwrap();
        m.abandon(other.index).unwrap();
        let peeked = m.peek().unwrap();
        assert_eq!(m.peek().unwrap(), peeked, "peek is pure");
        assert_eq!(m.state(peeked.index), Some(SlotState::Free));
        assert_eq!(m.acquire().unwrap(), peeked);
    }

    #[test]
    fn the_pool_can_choose_the_slot() {
        let mut m = SlotModel::new(3);
        let a = m.acquire_index(2).unwrap();
        assert_eq!((a.index, a.age, a.transfer_from_foreign), (2, 0, false));
        assert!(m.acquire_index(2).is_err(), "already acquired");
        m.submitted(2).unwrap();
        m.recycle(2).unwrap();
        assert!(m.acquire_index(2).unwrap().transfer_from_foreign);
        assert_eq!(m.acquire_index(9), Err(SlotError::OutOfRange { index: 9 }));
    }

    #[test]
    fn recycle_frees_from_either_side_of_the_present() {
        let mut m = SlotModel::new(2);
        let a = frame(&mut m);
        m.recycle(a.index).unwrap();
        assert_eq!(m.state(a.index), Some(SlotState::Free));
        let b = m.acquire().unwrap();
        m.submitted(b.index).unwrap();
        m.recycle(b.index).unwrap();
        assert_eq!(m.state(b.index), Some(SlotState::Free));
        m.recycle(b.index).unwrap();
        let c = m.acquire().unwrap();
        assert!(m.recycle(c.index).is_err(), "a render is still using it");
        assert_eq!(m.state(c.index), Some(SlotState::Acquired));
    }

    #[test]
    fn counts_by_state() {
        let mut m = SlotModel::new(3);
        frame(&mut m);
        let a = m.acquire().unwrap();
        assert_eq!(m.count_in(SlotState::Presented), 1);
        assert_eq!(m.count_in(SlotState::Acquired), 1);
        assert_eq!(m.count_in(SlotState::Free), 1);
        m.abandon(a.index).unwrap();
        assert_eq!(m.count_in(SlotState::Free), 2);
    }
}
