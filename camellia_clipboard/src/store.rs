// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The clipboard's policy, pure (documentation/b36_clipboard.md §4.3): who
//! may read and write, what a write may hold, which type a read gets, and
//! when the content is dropped. Generic over the payload so the tests need
//! no VMOs; `main.rs` uses `vmo::Data`.

use std::fmt;

/// The most representations one copy may offer (`MAX_TYPES`).
pub const MAX_TYPES: usize = 16;
/// The most types one paste may ask for (`MAX_ACCEPTED`).
pub const MAX_ACCEPTED: usize = 64;
/// The largest item, all payloads together (`MAX_ITEM_BYTES`).
pub const MAX_ITEM_BYTES: u64 = 16 * 1024 * 1024;
/// What a read with no accepted types asks for.
pub const TEXT: &str = "text/plain;charset=utf-8";

/// Why a call is refused (the FIDL `ClipboardError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Unauthorized,
    Empty,
    Invalid,
}

/// A payload's size, all the store needs to know of it.
pub trait Bytes {
    fn size(&self) -> u64;
}

/// One representation. Its `Debug` names the type and size, never the
/// content: nothing of a payload reaches a log line (§4.3).
pub struct Entry<P> {
    pub mime_type: String,
    pub data: P,
}

impl<P: Bytes> fmt::Debug for Entry<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({} bytes)", self.mime_type, self.data.size())
    }
}

/// The clipboard. Every call is refused until both the focused view and the
/// session state are known, and the content is dropped whenever the session
/// is not active or its state is not known (§4.3, failing closed).
pub struct Store<P> {
    /// The focused view's koid; `None` until the window manager has said,
    /// or while it is gone. 0 is "nothing focused".
    focused: Option<u64>,
    /// Whether the session is active; `None` until known, or while the
    /// accounts daemon is gone.
    active: Option<bool>,
    item: Vec<Entry<P>>,
    /// S6d: a drag's offer, and the view that offered it. Never the
    /// clipboard: a copy and a drag do not see each other.
    drag: Option<(u64, Vec<Entry<P>>)>,
    /// S6d: the window manager's word on a drop: (source, target). The
    /// target may read the source's offer, once.
    grant: Option<(u64, u64)>,
}

impl<P> Default for Store<P> {
    fn default() -> Self {
        Self { focused: None, active: None, item: Vec::new(), drag: None, grant: None }
    }
}

impl<P> fmt::Debug for Store<P>
where
    P: Bytes,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("focused", &self.focused)
            .field("active", &self.active)
            .field("item", &self.item)
            .field("drag", &self.drag.as_ref().map(|(source, e)| (source, e)))
            .field("grant", &self.grant)
            .finish()
    }
}

impl<P: Bytes> Store<P> {
    /// The window manager's answer: the focused view, or `None` when it is
    /// not known (the feed is gone).
    pub fn set_focused(&mut self, koid: Option<u64>) {
        self.focused = koid;
        // No window manager, no word on a drop.
        if koid.is_none() {
            self.grant = None;
        }
    }

    /// The session's state: `Some(true)` active, `Some(false)` locked or
    /// logged out, `None` unknown. Anything but active drops the content.
    /// Returns whether content was dropped.
    pub fn set_active(&mut self, active: Option<bool>) -> bool {
        self.active = active;
        if active == Some(true) {
            return false;
        }
        self.grant = None;
        if self.item.is_empty() && self.drag.is_none() {
            return false;
        }
        self.item.clear();
        self.drag = None;
        true
    }

    /// Pre-validate authorization, payload count, MIME types, and cumulative
    /// byte budget *before* copying any client VMO into memory.
    pub fn precheck_payloads<'a>(
        &self,
        caller: u64,
        payloads: impl IntoIterator<Item = (&'a str, u64)>,
    ) -> Result<(), Refusal> {
        self.authorize(caller)?;
        let mut count = 0usize;
        let mut total = 0u64;
        for (mime, size) in payloads {
            count += 1;
            if count > MAX_TYPES || essence(mime).is_none() {
                return Err(Refusal::Invalid);
            }
            total = total.checked_add(size).ok_or(Refusal::Invalid)?;
            if total > MAX_ITEM_BYTES {
                return Err(Refusal::Invalid);
            }
        }
        if count == 0 {
            return Err(Refusal::Invalid);
        }
        Ok(())
    }

    /// Bytes held, the clipboard's and a drag's (the Inspect gauge the
    /// logout audit reads).
    pub fn bytes(&self) -> u64 {
        self.item.iter().map(|e| e.data.size()).sum::<u64>() + self.drag_bytes()
    }

    /// S6d: bytes in the drag slot.
    pub fn drag_bytes(&self) -> u64 {
        self.drag.as_ref().map_or(0, |(_, e)| e.iter().map(|e| e.data.size()).sum())
    }

    /// The checks a copy's payloads pass, a drag's too.
    fn valid(payloads: &[Entry<P>]) -> bool {
        let total: u64 = payloads.iter().map(|e| e.data.size()).sum();
        !payloads.is_empty()
            && payloads.len() <= MAX_TYPES
            && total <= MAX_ITEM_BYTES
            && payloads.iter().all(|e| essence(&e.mime_type).is_some())
    }

    /// The first type in `accepted` an item holds (see `read`).
    fn pick<'a>(item: &'a [Entry<P>], accepted: &[String]) -> Result<usize, Refusal> {
        if accepted.len() > MAX_ACCEPTED {
            return Err(Refusal::Invalid);
        }
        let text = [TEXT.to_string()];
        let accepted = if accepted.is_empty() { &text[..] } else { accepted };
        for want in accepted {
            let Some(want_essence) = essence(want) else { continue };
            if let Some(i) = item.iter().position(|e| e.mime_type.eq_ignore_ascii_case(want)) {
                return Ok(i);
            }
            if want_essence == "text/plain" {
                if let Some(i) =
                    item.iter().position(|e| essence(&e.mime_type).as_deref() == Some("text/plain"))
                {
                    return Ok(i);
                }
            }
        }
        Err(Refusal::Empty)
    }

    /// S6d: a drag's offer, from the view that has the keyboard (its window
    /// was just pressed). Replaces any older offer and its grant.
    pub fn offer_drag(&mut self, caller: u64, payloads: Vec<Entry<P>>) -> Result<(), Refusal> {
        self.authorize(caller)?;
        if !Self::valid(&payloads) {
            return Err(Refusal::Invalid);
        }
        self.drag = Some((caller, payloads));
        self.grant = None;
        Ok(())
    }

    /// S6d: the window manager names a drop's source and target.
    pub fn grant_drop(&mut self, source: u64, target: u64) {
        self.grant = Some((source, target));
    }

    /// S6d: the drop's data, for the granted target alone, once: the slot
    /// and the grant are gone afterwards. Only while the session is active.
    pub fn read_drop(&mut self, caller: u64, accepted: &[String]) -> Result<Entry<P>, Refusal> {
        if self.active != Some(true) {
            return Err(Refusal::Unauthorized);
        }
        let granted = match (self.grant, &self.drag) {
            (Some((source, target)), Some((offered_by, _))) => {
                target == caller && caller != 0 && source == *offered_by
            }
            _ => false,
        };
        if !granted {
            return Err(Refusal::Unauthorized);
        }
        let (_, mut item) = self.drag.take().unwrap();
        self.grant = None;
        let i = Self::pick(&item, accepted)?;
        Ok(item.swap_remove(i))
    }

    fn authorize(&self, caller: u64) -> Result<(), Refusal> {
        match (self.active, self.focused) {
            (Some(true), Some(focused)) if focused != 0 && focused == caller => Ok(()),
            _ => Err(Refusal::Unauthorized),
        }
    }

    /// Copy: replace the clipboard with `payloads`. Nothing changes on a
    /// refusal.
    pub fn write(&mut self, caller: u64, payloads: Vec<Entry<P>>) -> Result<(), Refusal> {
        self.authorize(caller)?;
        if !Self::valid(&payloads) {
            return Err(Refusal::Invalid);
        }
        self.item = payloads;
        Ok(())
    }

    /// Paste: the first type in `accepted` the clipboard holds (an exact
    /// match, or plain text in any charset for `text/plain`); text when
    /// `accepted` is empty. A name that is not a MIME type (an X11 target
    /// such as `UTF8_STRING`, which apps written for Linux list) is skipped.
    pub fn read(&self, caller: u64, accepted: &[String]) -> Result<&Entry<P>, Refusal> {
        self.authorize(caller)?;
        Self::pick(&self.item, accepted).map(|i| &self.item[i])
    }

    /// The types on the clipboard.
    pub fn types(&self, caller: u64) -> Result<Vec<String>, Refusal> {
        self.authorize(caller)?;
        Ok(self.item.iter().map(|e| e.mime_type.clone()).collect())
    }

    pub fn clear(&mut self, caller: u64) -> Result<(), Refusal> {
        self.authorize(caller)?;
        self.item.clear();
        Ok(())
    }
}

/// A MIME type's essence (`type/subtype`, lower case, parameters dropped),
/// or `None` if it is not one.
pub fn essence(mime: &str) -> Option<String> {
    if mime.len() > 255 {
        return None;
    }
    let essence = mime.split(';').next()?.trim().to_ascii_lowercase();
    let (kind, sub) = essence.split_once('/')?;
    let name = |s: &str| {
        !s.is_empty()
            && s.starts_with(|c: char| c.is_ascii_alphanumeric())
            && s.chars().all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+".contains(c))
    };
    (name(kind) && name(sub)).then_some(essence)
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Bytes for Vec<u8> {
        fn size(&self) -> u64 {
            self.len() as u64
        }
    }

    const A: u64 = 11;
    const B: u64 = 22;

    fn entry(mime: &str, bytes: &[u8]) -> Entry<Vec<u8>> {
        Entry { mime_type: mime.into(), data: bytes.to_vec() }
    }

    fn ready(focused: u64) -> Store<Vec<u8>> {
        let mut s = Store::default();
        s.set_active(Some(true));
        s.set_focused(Some(focused));
        s
    }

    fn texts(s: &Store<Vec<u8>>, caller: u64, accepted: &[&str]) -> Result<Vec<u8>, Refusal> {
        let accepted: Vec<String> = accepted.iter().map(|s| s.to_string()).collect();
        s.read(caller, &accepted).map(|e| e.data.clone())
    }

    #[test]
    fn the_focused_view_writes_and_reads() {
        let mut s = ready(A);
        s.write(A, vec![entry(TEXT, b"hello")]).unwrap();
        assert_eq!(texts(&s, A, &[]).unwrap(), b"hello");
        assert_eq!(s.types(A).unwrap(), [TEXT]);
        assert_eq!(s.bytes(), 5);
    }

    #[test]
    fn only_the_focused_view() {
        let mut s = ready(A);
        s.write(A, vec![entry(TEXT, b"hello")]).unwrap();
        assert_eq!(texts(&s, B, &[]), Err(Refusal::Unauthorized));
        assert_eq!(s.write(B, vec![entry(TEXT, b"x")]), Err(Refusal::Unauthorized));
        assert_eq!(s.clear(B), Err(Refusal::Unauthorized));
        assert_eq!(s.types(B), Err(Refusal::Unauthorized));
        // Focus moves: B now reads A's copy.
        s.set_focused(Some(B));
        assert_eq!(texts(&s, B, &[]).unwrap(), b"hello");
        assert_eq!(texts(&s, A, &[]), Err(Refusal::Unauthorized));
        // Nothing focused is nobody.
        s.set_focused(Some(0));
        assert_eq!(texts(&s, 0, &[]), Err(Refusal::Unauthorized));
    }

    #[test]
    fn unknown_focus_or_session_refuses_everything() {
        let mut s: Store<Vec<u8>> = Store::default();
        assert_eq!(s.write(A, vec![entry(TEXT, b"x")]), Err(Refusal::Unauthorized));
        s.set_focused(Some(A));
        assert_eq!(s.write(A, vec![entry(TEXT, b"x")]), Err(Refusal::Unauthorized));
        s.set_active(Some(true));
        s.write(A, vec![entry(TEXT, b"x")]).unwrap();
        // The window manager goes away.
        s.set_focused(None);
        assert_eq!(texts(&s, A, &[]), Err(Refusal::Unauthorized));
    }

    #[test]
    fn a_lock_a_logout_or_a_lost_session_empties_it() {
        for state in [Some(false), None] {
            let mut s = ready(A);
            s.write(A, vec![entry(TEXT, b"secret")]).unwrap();
            assert!(s.set_active(state));
            assert_eq!(s.bytes(), 0);
            // Back to active: still empty.
            s.set_active(Some(true));
            assert_eq!(texts(&s, A, &[]), Err(Refusal::Empty));
        }
    }

    #[test]
    fn a_read_takes_the_first_accepted_type_held() {
        let mut s = ready(A);
        s.write(A, vec![entry(TEXT, b"plain"), entry("text/html", b"<b>x</b>")]).unwrap();
        assert_eq!(texts(&s, A, &["text/html", TEXT]).unwrap(), b"<b>x</b>");
        assert_eq!(texts(&s, A, &["image/png", TEXT]).unwrap(), b"plain");
        // Plain text in any charset answers for `text/plain`.
        assert_eq!(texts(&s, A, &["text/plain"]).unwrap(), b"plain");
        assert_eq!(texts(&s, A, &["TEXT/HTML"]).unwrap(), b"<b>x</b>");
        assert_eq!(texts(&s, A, &["image/png"]), Err(Refusal::Empty));
        assert_eq!(texts(&s, A, &["not a type"]), Err(Refusal::Empty));
    }

    /// What cosmic-files asks for: X11 target names among MIME types, and
    /// more types than a copy may offer. Found on FEMU (B36 follow-up).
    #[test]
    fn a_long_list_with_x11_names_still_finds_text() {
        let mut s = ready(A);
        s.write(A, vec![entry(TEXT, b"plain")]).unwrap();
        assert_eq!(
            texts(&s, A, &["UTF8_STRING", "STRING", "TEXT", "text/plain"]).unwrap(),
            b"plain"
        );
        let many: Vec<String> =
            (0..20).map(|i| format!("image/x-{i}")).chain([TEXT.to_string()]).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(texts(&s, A, &many).unwrap(), b"plain");
        let too_many: Vec<String> = (0..=MAX_ACCEPTED).map(|i| format!("image/x-{i}")).collect();
        let too_many: Vec<&str> = too_many.iter().map(String::as_str).collect();
        assert_eq!(texts(&s, A, &too_many), Err(Refusal::Invalid));
    }

    #[test]
    fn a_write_replaces_every_type() {
        let mut s = ready(A);
        s.write(A, vec![entry(TEXT, b"one"), entry("text/html", b"<i>one</i>")]).unwrap();
        s.write(A, vec![entry(TEXT, b"two")]).unwrap();
        assert_eq!(texts(&s, A, &["text/html"]), Err(Refusal::Empty));
        s.clear(A).unwrap();
        assert_eq!(texts(&s, A, &[]), Err(Refusal::Empty));
    }

    #[test]
    fn caps_and_malformed_writes_change_nothing() {
        let mut s = ready(A);
        s.write(A, vec![entry(TEXT, b"kept")]).unwrap();
        let many = (0..=MAX_TYPES).map(|i| entry(&format!("text/x-{i}"), b"x")).collect();
        assert_eq!(s.write(A, many), Err(Refusal::Invalid));
        let big = vec![0u8; MAX_ITEM_BYTES as usize + 1];
        assert_eq!(s.write(A, vec![entry(TEXT, &big)]), Err(Refusal::Invalid));
        assert_eq!(s.write(A, vec![entry("plain", b"x")]), Err(Refusal::Invalid));
        assert_eq!(s.write(A, vec![]), Err(Refusal::Invalid));
        assert_eq!(texts(&s, A, &[]).unwrap(), b"kept");
        // The cap itself is allowed.
        let at_cap = vec![0u8; MAX_ITEM_BYTES as usize];
        s.write(A, vec![entry(TEXT, &at_cap)]).unwrap();
    }

    #[test]
    fn no_content_in_debug_output() {
        let mut s = ready(A);
        s.write(A, vec![entry(TEXT, b"PAYLOAD-7f3a9c")]).unwrap();
        let shown = format!("{s:?}");
        assert!(!shown.contains("PAYLOAD-7f3a9c"), "{shown}");
        assert!(shown.contains("text/plain;charset=utf-8 (14 bytes)"), "{shown}");
    }

    /// S6d: the drag slot is the source's offer, read once by the target
    /// the window manager named, and by nobody else.
    #[test]
    fn a_drop_is_read_once_by_its_target_alone() {
        const B: u64 = 22;
        let mut s = ready(A);
        s.write(A, vec![entry(TEXT, b"copied")]).unwrap();
        s.offer_drag(A, vec![entry(TEXT, b"dragged")]).unwrap();
        assert_eq!(s.bytes(), 6 + 7);
        // No grant yet: nobody reads, the source included.
        assert_eq!(s.read_drop(B, &[]).map(|e| e.data), Err(Refusal::Unauthorized));
        assert_eq!(s.read_drop(A, &[]).map(|e| e.data), Err(Refusal::Unauthorized));
        s.grant_drop(A, B);
        assert_eq!(s.read_drop(A, &[]).map(|e| e.data), Err(Refusal::Unauthorized));
        assert_eq!(s.read_drop(B, &[]).unwrap().data, b"dragged");
        // Once.
        assert_eq!(s.read_drop(B, &[]).map(|e| e.data), Err(Refusal::Unauthorized));
        assert_eq!(s.drag_bytes(), 0);
        // The clipboard was never touched.
        assert_eq!(texts(&s, A, &[]).unwrap(), b"copied");
    }

    #[test]
    fn a_drag_is_offered_only_by_the_focused_view_and_checked() {
        let mut s = ready(A);
        assert_eq!(s.offer_drag(22, vec![entry(TEXT, b"x")]), Err(Refusal::Unauthorized));
        assert_eq!(s.offer_drag(A, vec![]), Err(Refusal::Invalid));
        assert_eq!(s.offer_drag(A, vec![entry("not a type", b"x")]), Err(Refusal::Invalid));
    }

    #[test]
    fn a_grant_for_an_older_offer_or_a_lost_feed_reads_nothing() {
        const B: u64 = 22;
        let mut s = ready(A);
        s.offer_drag(A, vec![entry(TEXT, b"one")]).unwrap();
        // The grant names another source than the offer's.
        s.grant_drop(33, B);
        assert_eq!(s.read_drop(B, &[]).map(|e| e.data), Err(Refusal::Unauthorized));
        // The window manager went away: its grant with it.
        s.grant_drop(A, B);
        s.set_focused(None);
        assert_eq!(s.read_drop(B, &[]).map(|e| e.data), Err(Refusal::Unauthorized));
    }

    #[test]
    fn a_lock_empties_the_drag_slot_too() {
        const B: u64 = 22;
        let mut s = ready(A);
        s.offer_drag(A, vec![entry(TEXT, b"dragged")]).unwrap();
        s.grant_drop(A, B);
        assert!(s.set_active(Some(false)));
        assert_eq!(s.bytes(), 0);
        s.set_active(Some(true));
        assert_eq!(s.read_drop(B, &[]).map(|e| e.data), Err(Refusal::Unauthorized));
    }

    #[test]
    fn essences() {
        assert_eq!(essence("Text/Plain; charset=UTF-8").as_deref(), Some("text/plain"));
        assert_eq!(essence("image/svg+xml").as_deref(), Some("image/svg+xml"));
        for bad in ["text", "/plain", "text/", "te xt/plain", ""] {
            assert_eq!(essence(bad), None, "{bad:?}");
        }
    }
}
