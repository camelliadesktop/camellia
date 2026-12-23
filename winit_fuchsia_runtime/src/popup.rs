// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A8 phase 3: the client half of the popup view class.
//!
//! **This needs no fork edit.** Phase 2 built winit's `create_window` to claim
//! a *pending* koid first and consult the spawner only when the queue is empty
//! -- an ordering chosen so the bootstrap window kept its old path, and one
//! that happens to be exactly the seam a popup needs. The runtime mints the
//! view by whichever protocol it likes (`CreatePopup` here rather than
//! `CreateToplevel`), calls `register_window`, and the application's next
//! `window::open` claims it. winit learns nothing about positioners.
//!
//! So an application opens a menu with two adjacent statements in one message
//! arm:
//!
//! ```ignore
//! Message::ShowMenu { anchor } => {
//!     winit_fuchsia_runtime::popup::open(parent_koid, positioner)?;
//!     window::open(settings).map(...)
//! }
//! ```
//!
//! **The pending queue is untyped and FIFO**, so the pairing is adjacency and
//! nothing else: a `window::open` that is not the one this registration was
//! made for would claim the popup's koid and get a popup where it asked for a
//! window. That is guaranteed by construction inside one single-threaded
//! message handler, and typing the queue is the fix if it is ever not.

use fidl_camellia_window as fwin;
use futures::TryStreamExt;
use futures::channel::mpsc;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// The runtime's channel, so [`open`] can reach it from the winit thread.
static RUNTIME_TX: OnceLock<mpsc::UnboundedSender<crate::window_loop::RuntimeMessage>> =
    OnceLock::new();

/// Live `Popup` proxies, by the popup's own koid.
///
/// **Held for their lifetime, deliberately.** The protocol makes the channel
/// the popup's lifetime in both directions -- dropping it here would destroy
/// the popup the instant it was created, which is the failure this map exists
/// to prevent.
fn proxies() -> &'static Mutex<HashMap<u64, fwin::PopupProxy>> {
    static P: OnceLock<Mutex<HashMap<u64, fwin::PopupProxy>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Every koid this process has ever minted as a popup, until its window is
/// torn down.
///
/// Deliberately **outlives the proxy**. `OnDismissed` drops the proxy as soon
/// as the fade lands, but the close that follows arrives after that -- so
/// without this the teardown path could no longer tell a popup from a window
/// and sent the popup's koid down `WindowSelf.DismissSelf`, which the window
/// manager answered with "not a live window". Harmless, and a round trip and a
/// wrong log line for nothing.
fn known_popups() -> &'static Mutex<HashSet<u64>> {
    static K: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
    K.get_or_init(|| Mutex::new(HashSet::new()))
}

/// The last positioner each live popup was placed with, in **logical**
/// units, so an autosize request can re-send it with only the size changed.
fn placements() -> &'static Mutex<HashMap<u64, Positioner>> {
    static P: OnceLock<Mutex<HashMap<u64, Positioner>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Autosize (E4 §14): the toolkit measured this popup's content and asked
/// for a window of that size (`Window::request_surface_size`). Re-place the
/// popup with its last positioner at the new size -- the xdg configure
/// round trip. A request equal to the last one is a no-op, which is the
/// loop guard the iced runtime's own check (against the *current* window
/// size) does not quite give.
pub(crate) fn resize(popup_koid: u64, width: f32, height: f32) -> Result<(), String> {
    // Ceiling, not rounding: a content height of 319.3 logical rounded to
    // 319 becomes a viewport a fraction short, and a scrollable inside
    // shows a bar for the missing third of a pixel.
    let (w, h) = (width.ceil().max(1.0) as u32, height.ceil().max(1.0) as u32);
    let next = {
        let map = placements().lock().unwrap();
        let last =
            map.get(&popup_koid).ok_or_else(|| format!("no placement for popup {popup_koid}"))?;
        if last.width == w && last.height == h {
            return Ok(());
        }
        Positioner { width: w, height: h, ..*last }
    };
    log::info!("A8: popup {popup_koid} autosizes to {w}x{h}");
    reposition(popup_koid, next)
}

/// Whether this koid is one of our popups. A popup is dismissed through
/// `Popup.Dismiss`, never through the window path.
pub(crate) fn is_popup(koid: u64) -> bool {
    known_popups().lock().unwrap().contains(&koid)
}

/// Forget a popup entirely, once its window has actually been torn down.
pub(crate) fn forget_popup(koid: u64) {
    known_popups().lock().unwrap().remove(&koid);
}

/// Popups whose dismissal this process has already asked the window manager
/// for and is waiting on. A popup is in here for the length of its fade, which
/// is exactly the window in which its view must stay alive.
fn dismissing() -> &'static Mutex<HashSet<u64>> {
    static D: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Ask the window manager to fade this popup out, rather than tearing its view
/// down now.
///
/// Returns `true` when the caller must **keep the window alive**: the request
/// is on its way and the teardown belongs to `OnDismissed`. `false` means
/// there is nothing to wait for -- no popup, a dead channel, or a dismissal
/// already in flight -- so the caller should close it the old way.
///
/// The already-asked case answering `false` is what makes the deferral
/// self-limiting: the second close request for the same popup always tears it
/// down, so neither a slow window manager nor a lost reply can strand a view.
pub(crate) fn request_dismiss(koid: u64) -> bool {
    let mut pending = dismissing().lock().unwrap();
    if pending.contains(&koid) {
        return false;
    }
    let map = proxies().lock().unwrap();
    let Some(proxy) = map.get(&koid) else { return false };
    if let Err(e) = proxy.dismiss() {
        log::warn!("A8: Dismiss failed for popup {koid}: {e}");
        return false;
    }
    pending.insert(koid);
    true
}

pub(crate) fn register_runtime(tx: mpsc::UnboundedSender<crate::window_loop::RuntimeMessage>) {
    let _ = RUNTIME_TX.set(tx);
}

pub(crate) fn keep_proxy(koid: u64, proxy: fwin::PopupProxy) {
    proxies().lock().unwrap().insert(koid, proxy);
    known_popups().lock().unwrap().insert(koid);
}

pub(crate) fn forget_proxy(koid: u64) {
    proxies().lock().unwrap().remove(&koid);
    placements().lock().unwrap().remove(&koid);
    dismissing().lock().unwrap().remove(&koid);
}

/// Ask the window manager to re-place a live popup: its anchor moved, or its
/// content resized. Cheaper and less flickery than closing and reopening, and
/// what an autosizing menu is built on.
pub fn reposition(popup_koid: u64, positioner: Positioner) -> Result<(), String> {
    placements().lock().unwrap().insert(popup_koid, positioner);
    let positioner = positioner.to_device(crate::ui_scale());
    let map = proxies().lock().unwrap();
    let proxy = map.get(&popup_koid).ok_or_else(|| format!("no live popup {popup_koid}"))?;
    proxy.reposition(&positioner.to_fidl()).map_err(|e| format!("Reposition failed: {e}"))
}

/// The gap between a bar and a menu hanging off it, in **logical** pixels.
///
/// A theme value since G3 (`Chrome.bar_menu_gap`, a Camellia extension --
/// libcosmic hard-codes 4 in `applet::get_popup_settings`), read live so a
/// popup opened after a theme change hangs at the new gap. One value for the
/// panel and every applet, because two menus under one bar at two heights
/// read as a mistake. Logical, so [`Positioner::to_device`] scales it with
/// everything else. 6 until a theme says otherwise.
pub fn bar_menu_gap() -> i32 {
    crate::theme::bar_menu_gap()
}

/// Where a popup attaches to its parent's anchor rectangle, and which of its
/// own corners meets that point. xdg_positioner's nine values, because that is
/// the vocabulary libcosmic's own applet code is written against.
pub use fwin::PopupAnchor as Anchor;
pub use fwin::PopupGravity as Gravity;

/// How a popup is placed relative to its parent surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Positioner {
    /// In the **parent surface's own** coordinates -- for a menu, the bounds
    /// of the button that opened it.
    pub anchor_x: u32,
    pub anchor_y: u32,
    pub anchor_width: u32,
    pub anchor_height: u32,
    pub width: u32,
    pub height: u32,
    pub anchor: Anchor,
    pub gravity: Gravity,
    pub offset_x: i32,
    pub offset_y: i32,
    /// E5: a toast rather than a menu -- survives an outside press, Escape
    /// and a workspace switch. Read by the window manager at `open`; a
    /// `reposition` leaves it as it was.
    pub sticky: bool,
}

impl Positioner {
    /// A menu under a button: anchored to the button's bottom-left corner,
    /// growing down and to the right, flipping and sliding to stay on screen.
    pub fn menu_under(button: (u32, u32, u32, u32), size: (u32, u32)) -> Self {
        Self {
            anchor_x: button.0,
            anchor_y: button.1,
            anchor_width: button.2,
            anchor_height: button.3,
            width: size.0,
            height: size.1,
            anchor: Anchor::BottomLeft,
            gravity: Gravity::BottomRight,
            offset_x: 0,
            offset_y: 0,
            sticky: false,
        }
    }

    /// Scale every length from logical to device pixels. Rounded rather than
    /// truncated, so a rect does not creep upward by a fraction of a pixel per
    /// axis.
    fn to_device(self, scale: f32) -> Self {
        if !scale.is_finite() || scale <= 0.0 || (scale - 1.0).abs() < f32::EPSILON {
            return self;
        }
        let px = |v: u32| (v as f32 * scale).round() as u32;
        let ipx = |v: i32| (v as f32 * scale).round() as i32;
        Self {
            anchor_x: px(self.anchor_x),
            anchor_y: px(self.anchor_y),
            anchor_width: px(self.anchor_width),
            anchor_height: px(self.anchor_height),
            width: px(self.width),
            height: px(self.height),
            offset_x: ipx(self.offset_x),
            offset_y: ipx(self.offset_y),
            ..self
        }
    }

    fn to_fidl(self) -> fwin::Positioner {
        fwin::Positioner {
            anchor_rect: Some(fidl_fuchsia_math::RectU {
                x: self.anchor_x,
                y: self.anchor_y,
                width: self.anchor_width,
                height: self.anchor_height,
            }),
            size: Some(fidl_fuchsia_math::SizeU { width: self.width, height: self.height }),
            anchor: Some(self.anchor),
            gravity: Some(self.gravity),
            offset: Some(fidl_fuchsia_math::Vec_ { x: self.offset_x, y: self.offset_y }),
            // Left unset on purpose: the window manager's default is the menu
            // policy (flip, then slide, then give up height), which is what
            // every caller so far wants and what libcosmic's own menus assume.
            constraint_adjustment: None,
            sticky: Some(self.sticky),
            ..Default::default()
        }
    }
}

/// The libcosmic-shaped popup call (E4 §15): what `cosmic::iced::platform_
/// specific::shell::commands::popup::get_popup(SctkPopupSettings)` is on
/// Wayland, minus the sctk types that cannot exist here. An application
/// picks a `window::Id`, describes the placement, and gets a `Task`; it
/// then renders the popup in `view_window(id)` and closes it with
/// [`destroy_popup`], exactly as a cosmic-applet does.
#[derive(Clone, Debug)]
pub struct PopupSettings {
    /// The surface the popup hangs off: the application's own window (or
    /// another of its popups, for a submenu).
    pub parent: cosmic::iced::window::Id,
    /// The popup's own id, chosen by the caller (`window::Id::unique()`),
    /// which is what `view_window` and [`destroy_popup`] are keyed by.
    pub id: cosmic::iced::window::Id,
    /// Where it goes, in the parent's logical coordinates. `width`/`height`
    /// are the size it opens at; with `autosize` in its view the content
    /// corrects them (E4 §14). `(0, 0)` opens at one pixel and lets autosize
    /// do the rest, which is `SctkPositioner { size: None }`.
    pub positioner: Positioner,
    /// Everything else iced's `window::Settings` carries; `size`,
    /// `decorations`, `resizable` and `exit_on_close_request` are the
    /// popup's and overwritten.
    pub window: cosmic::iced::window::Settings,
}

impl PopupSettings {
    pub fn new(
        parent: cosmic::iced::window::Id,
        id: cosmic::iced::window::Id,
        positioner: Positioner,
    ) -> Self {
        Self { parent, id, positioner, window: cosmic::iced::window::Settings::default() }
    }
}

/// Create a popup: `get_popup` as a libcosmic application knows it.
///
/// Resolves the parent window's view-ref koid through iced's own window
/// handle (the only place an application's `window::Id` meets a Fuchsia
/// koid), asks the window manager for the popup ([`open`]), and opens the
/// iced window under the caller's `id` -- the two adjacent statements A8
/// §17.1 describes, now inside one `Task` so no caller can put anything
/// between them. A failure is logged and the task completes with nothing:
/// the application sees no `Opened` for that id, as on Wayland when the
/// compositor refuses a popup.
/// SEC3 §7: the koid of the view of one of this process's windows (a
/// popup's, say), for [`crate::shell::Request::EmbedApplet`]'s `window`.
pub fn window_koid(id: cosmic::iced::window::Id) -> cosmic::iced::Task<Option<u64>> {
    use cosmic::iced::runtime::window::raw_window_handle::RawWindowHandle;
    cosmic::iced::runtime::window::run_with_handle(id, |handle| match handle.as_raw() {
        RawWindowHandle::Fuchsia(f) => Some(f.view_ref_koid),
        _ => None,
    })
}

pub fn get_popup<M: Send + 'static>(settings: PopupSettings) -> cosmic::iced::Task<M> {
    use cosmic::iced::runtime::window::raw_window_handle::RawWindowHandle;
    let PopupSettings { parent, id, positioner, window } = settings;
    let size = (positioner.width.max(1), positioner.height.max(1));
    let positioner = Positioner { width: size.0, height: size.1, ..positioner };
    cosmic::iced::runtime::window::run_with_handle(parent, |handle| match handle.as_raw() {
        RawWindowHandle::Fuchsia(f) => Some(f.view_ref_koid),
        _ => None,
    })
    .then(move |koid: Option<u64>| {
        let Some(koid) = koid else {
            log::warn!("A8: get_popup: the parent's window handle is not a Fuchsia one");
            return cosmic::iced::Task::none();
        };
        if let Err(e) = open(koid, positioner) {
            log::warn!("A8: get_popup: CreatePopup failed: {e}");
            return cosmic::iced::Task::none();
        }
        let settings = cosmic::iced::window::Settings {
            size: cosmic::iced::Size::new(size.0 as f32, size.1 as f32),
            decorations: false,
            // A popup is never resized by its user. Without this the fork's
            // iced gave it the CSD resize border, and a press -- typically the
            // first, while the surface size was still stale -- became a
            // refused `StartResize` instead of a click (T5a).
            resizable: false,
            // M1 §10.7: a dismissal the window manager makes reaches the app
            // as `CloseRequested`, after the runtime has torn the view down.
            // iced forgets a window only on `window::Action::Close`, so with
            // this off, a popup the app did not close itself stayed in
            // iced's window list, its view rebuilt on every update, for the
            // process's life. On, iced closes it and the app hears `Closed`.
            exit_on_close_request: true,
            ..window.clone()
        };
        cosmic::iced::runtime::task::oneshot(move |channel| {
            cosmic::iced::runtime::Action::Window(cosmic::iced::runtime::window::Action::Open(
                id, settings, channel,
            ))
        })
        .then(|_: cosmic::iced::window::Id| cosmic::iced::Task::none())
    })
}

/// Close a popup: `destroy_popup` as a libcosmic application knows it. The
/// runtime turns the window's close into `Popup.Dismiss`, and the window
/// manager answers with a `Closed` for the id once the fade has landed.
pub fn destroy_popup<M: Send + 'static>(id: cosmic::iced::window::Id) -> cosmic::iced::Task<M> {
    cosmic::iced::window::close(id)
}

/// Open a popup anchored to one of this application's own surfaces.
///
/// Blocks the calling (winit) thread on a round trip to the runtime, exactly
/// as spawning a toplevel does, and returns the popup's view-ref koid. The
/// **next** `create_window` claims it.
///
/// **The `Positioner` is in the toolkit's logical coordinates**, and this is
/// where they are converted. `camellia.window` speaks device pixels -- the
/// window manager places surfaces in display coordinates -- while every
/// measurement an application can make (`container::visible_bounds`, a widget
/// layout, `Settings::size`) is logical, divided by G1's scale. Passing one
/// for the other put E2's system menu visibly below its own button at
/// `factor = 1.2`, and would have been invisible at 1.0.
///
/// Converting here rather than at each call site is the point: an application
/// has no natural access to device pixels, so making that the wire's unit
/// would put the same multiplication in every caller, to be forgotten once.
pub fn open(parent_koid: u64, positioner: Positioner) -> Result<u64, String> {
    let logical = positioner;
    let positioner = positioner.to_device(crate::ui_scale());
    let tx = RUNTIME_TX.get().ok_or("the Camellia runtime is not running")?;
    let (rtx, rrx) = std::sync::mpsc::channel();
    tx.unbounded_send(crate::window_loop::RuntimeMessage::CreatePopup {
        parent_koid,
        positioner: positioner.to_fidl(),
        reply: rtx,
    })
    .map_err(|e| format!("runtime loop is gone: {e}"))?;
    // Bounded for the same reason the toplevel spawn is: a wedged runtime
    // should surface as a failed popup, not a hung application.
    let koid = rrx
        .recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| "timed out waiting for the window manager".to_string())??;
    placements().lock().unwrap().insert(koid, logical);
    Ok(koid)
}

/// Watch for the window manager dismissing this popup.
///
/// A dismissal is delivered to the application as an ordinary
/// `WindowEvent::CloseRequested`, so a popup closes through the app's existing
/// close handling rather than through a second mechanism it has to know about.
/// The window manager closes the channel straight after the event, which is
/// what makes a dismissal impossible to miss.
pub(crate) fn watch_dismissal(koid: u64, events: fwin::PopupEventStream) {
    // DEBT14: outlives the popup's window (it tears the view down after the
    // fade), so the runtime's `windows` scope owns it.
    crate::scope::windows().spawn_local(async move {
        let mut events = events;
        loop {
            match events.try_next().await {
                Ok(Some(fwin::PopupEvent::OnDismissed { .. })) => {
                    // Asked for by us (`request_dismiss`) or decided by the
                    // window manager. Either way the popup is off the screen
                    // by now -- this event is sent when the fade *lands* -- so
                    // the proxy is dropped here rather than at the stream's
                    // end, which makes a close racing in behind it tear the
                    // window down instead of waiting for a second fade.
                    let ours = dismissing().lock().unwrap().contains(&koid);
                    log::info!(
                        "A8: popup {koid} dismissed ({})",
                        if ours { "at our own request" } else { "by the window manager" }
                    );
                    forget_proxy(koid);
                    if !ours {
                        // The application has not closed this window yet, so
                        // tell it to. A popup opened with
                        // `exit_on_close_request` (every `get_popup`, every
                        // applet's) is then closed by iced itself, which the
                        // app hears as `Closed`; one without it must call
                        // `window::close` on this `CloseRequested`, or iced
                        // keeps the window (M1 §10.7). When the request was
                        // ours it closed the window already; that is what
                        // started this.
                        winit_fuchsia::inject_window_event(
                            koid,
                            winit_core::event::WindowEvent::CloseRequested,
                        );
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }
        forget_proxy(koid);
        // The view has been kept alive across the fade; take it down now. A
        // no-op for a window the application has already closed.
        if let Some(tx) = RUNTIME_TX.get() {
            let _ = tx.unbounded_send(crate::window_loop::RuntimeMessage::CloseWindow { koid });
        }
    });
}
