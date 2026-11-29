// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B36: the app's half of the clipboard (documentation/b36_clipboard.md
//! §4.4). `window_clipboard`'s Fuchsia platform calls the backend installed
//! here, on the UI thread and synchronously, because iced reads the
//! clipboard synchronously inside a widget's event handling (a Ctrl+V). So
//! each call is a `camellia.clipboard` channel call with a deadline, made on
//! the calling thread: a slow or absent clipboard costs a failed paste,
//! never a hung app.
//!
//! The caller is named by a `ViewRef`: the window that last reported focus,
//! else the main window (a shell surface, the launcher, has the keyboard
//! without ever being told it is focused). The clipboard compares it with
//! who has the keyboard and refuses anyone else.
//!
//! Nothing of a payload is logged.

use std::collections::HashSet;
use std::error::Error;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use fidl_camellia_clipboard as fclip;
use fidl_fuchsia_mem as fmem;
use fidl_fuchsia_ui_views as views;
use window_clipboard::fuchsia::Backend;

/// How long a paste or copy may take before it fails (§4.4).
const DEADLINE: Duration = Duration::from_millis(250);

/// S6d: a duplicate of window `koid`'s `ViewRef`, for the drag's clipboard
/// calls (the drag's source offers; a drop's target reads). SEC2: the
/// runtime's own registry, `views.rs`.
pub(crate) fn view_ref_for(koid: u64) -> Option<views::ViewRef> {
    crate::views::view_ref(koid)
}

/// Which window a clipboard call comes from: the focused one if this process
/// still has it, else the main window.
fn caller_koid(focused: u64, main: u64, known: impl Fn(u64) -> bool) -> Option<u64> {
    [focused, main].into_iter().find(|&k| k != 0 && known(k))
}

fn caller() -> Result<views::ViewRef, Box<dyn Error>> {
    let koid =
        caller_koid(crate::chooser::focused_koid(), crate::views::main_koid(), crate::views::owns)
            .ok_or("no window to paste from")?;
    Ok(crate::views::view_ref(koid).ok_or("the window has gone")?)
}

/// The `camellia.clipboard` client: one channel per process, opened on first
/// use and again after an error.
#[derive(Default)]
struct Client {
    proxy: Mutex<Option<fclip::ClipboardSynchronousProxy>>,
}

impl Client {
    fn call<T>(
        &self,
        f: impl FnOnce(
            &fclip::ClipboardSynchronousProxy,
            zx::MonotonicInstant,
        ) -> Result<T, fidl::Error>,
    ) -> Result<T, Box<dyn Error>> {
        let mut slot = self.proxy.lock().unwrap();
        if slot.is_none() {
            *slot = Some(
                fuchsia_component::client::connect_to_protocol_sync::<fclip::ClipboardMarker>()
                    .map_err(|e| Failure::once("connect", format!("{e:?}")))?,
            );
        }
        let deadline = zx::MonotonicInstant::after(DEADLINE.into());
        match f(slot.as_ref().unwrap(), deadline) {
            Ok(v) => Ok(v),
            Err(e) => {
                // A closed or timed-out channel is opened afresh next time.
                *slot = None;
                Err(Failure::once("transport", format!("{e:?}")))
            }
        }
    }
}

impl Backend for Client {
    fn read(&self, accepted: &[String]) -> Result<(Vec<u8>, String), Box<dyn Error>> {
        let view_ref = caller()?;
        // The protocol's limit; an app listing more keeps its first choices.
        let accepted = &accepted[..accepted.len().min(fclip::MAX_ACCEPTED as usize)];
        let (mime_type, data) = self
            .call(|p, deadline| p.read(view_ref, accepted, deadline))?
            .map_err(|e| Failure::once("read", format!("{e:?}")))?;
        const MAX_CLIPBOARD_BYTES: u64 = 16 * 1024 * 1024;
        if data.size > MAX_CLIPBOARD_BYTES {
            return Err(Failure::once(
                "read",
                format!("payload size {} exceeds {MAX_CLIPBOARD_BYTES}", data.size),
            )
            .into());
        }
        let len = usize::try_from(data.size)
            .map_err(|_| Failure::once("read", format!("invalid payload size {}", data.size)))?;
        let mut bytes = vec![0u8; len];
        data.vmo.read(&mut bytes, 0)?;
        Ok((bytes, mime_type))
    }

    fn write(&self, payloads: Vec<(String, Vec<u8>)>) -> Result<(), Box<dyn Error>> {
        let view_ref = caller()?;
        let payloads = payloads
            .into_iter()
            .map(|(mime_type, bytes)| {
                let vmo = zx::Vmo::create(bytes.len() as u64)?;
                vmo.write(&bytes, 0)?;
                Ok(fclip::Payload {
                    mime_type,
                    data: fmem::Buffer { vmo, size: bytes.len() as u64 },
                })
            })
            .collect::<Result<Vec<_>, zx::Status>>()?;
        self.call(|p, deadline| p.write(view_ref, payloads, deadline))?
            .map_err(|e| Failure::once("write", format!("{e:?}")))?;
        Ok(())
    }
}

/// A failed call, logged once per cause rather than per keystroke (§4.5).
#[derive(Debug)]
struct Failure(String);

impl Failure {
    fn once(what: &'static str, detail: String) -> Box<dyn Error> {
        static SEEN: LazyLock<Mutex<HashSet<String>>> =
            LazyLock::new(|| Mutex::new(HashSet::new()));
        let key = format!("{what}: {detail}");
        if SEEN.lock().unwrap().insert(key.clone()) {
            log::warn!("B36: clipboard {key} (logged once)");
        }
        Box::new(Failure(key))
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "clipboard: {}", self.0)
    }
}

impl Error for Failure {}

/// Install the backend. Once, at bootstrap.
pub(crate) fn install() {
    window_clipboard::fuchsia::set_backend(Box::new(Client::default()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caller_is_the_focused_window_else_the_main_one() {
        let known = |k: u64| [5, 9].contains(&k);
        assert_eq!(caller_koid(9, 5, known), Some(9));
        // Focus never reported (a shell surface): the main window.
        assert_eq!(caller_koid(0, 5, known), Some(5));
        // The focused window has closed: the main window.
        assert_eq!(caller_koid(7, 5, known), Some(5));
        assert_eq!(caller_koid(0, 0, known), None);
    }
}
