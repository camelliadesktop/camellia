// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S6d: drag-and-drop across apps, the app's half
//! (documentation/s6d_cross_app_dnd.md section 4.5).
//!
//! As a source: `window_clipboard`'s Fuchsia platform hands a drag here; a
//! data drag's bytes go to the clipboard's drag slot, then the window
//! manager takes the drag (`WindowSelf.StartDrag`) and answers when it ends.
//! As a target: every window serves a `DragTarget`, which the window manager
//! calls while a drag is over it; the platform turns the calls into the
//! toolkit's drag-and-drop events, and a drop from another app is read from
//! the clipboard's drag slot. Nothing of a payload is logged.

use std::sync::OnceLock;

use fidl_camellia_clipboard as fclip;
use fidl_camellia_window as fwin;
use fidl_fuchsia_mem as fmem;
use futures::TryStreamExt;
use window_clipboard::fuchsia::{self as platform, DndAction, DragEnd, DragRequest, DropPlan};

/// The apps that open the given files (paths in `/files`), for the icon's
/// state over their windows: the Files app knows, from its app library.
type AcceptingApps = Box<dyn Fn(&[String]) -> Vec<String> + Send + Sync>;

static ACCEPTING: OnceLock<AcceptingApps> = OnceLock::new();

/// Drops on the shell: the dock's icons, by the drop-target id each icon's
/// `DndDestination` has (`drag_id`), and the app each opens. A files drag
/// over one is answered with that app, and opens there.
static DROP_APPS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u128, String>>> =
    std::sync::LazyLock::new(Default::default);

/// For a shell surface whose drop targets stand for apps (the dock): the
/// target ids and their apps, replaced whole on each call.
pub fn set_drop_apps(apps: impl IntoIterator<Item = (u128, String)>) {
    *DROP_APPS.lock().unwrap() = apps.into_iter().collect();
}

/// The app a files drop on target `rect` opens in, if it stands for one.
fn drop_app(files: bool, a: &platform::TargetAnswer) -> Option<String> {
    if !files || !a.accepted {
        return None;
    }
    DROP_APPS.lock().unwrap().get(&a.rect?).cloned()
}

/// For an app that opens files in other apps (Files): `open_in(app, paths)`
/// when files are dropped on another app, and which apps open them.
pub fn set_file_drops(
    open_in: impl Fn(String, Vec<String>) + Send + Sync + 'static,
    accepting: impl Fn(&[String]) -> Vec<String> + Send + Sync + 'static,
) {
    platform::set_file_drop_hook(Box::new(open_in));
    let _ = ACCEPTING.set(Box::new(accepting));
}

fn to_fidl(a: DndAction) -> fwin::DragActions {
    let mut out = fwin::DragActions::empty();
    if a.contains(DndAction::Copy) {
        out |= fwin::DragActions::COPY;
    }
    if a.contains(DndAction::Move) {
        out |= fwin::DragActions::MOVE;
    }
    out
}

fn from_fidl(a: fwin::DragActions) -> DndAction {
    let mut out = DndAction::empty();
    if a.contains(fwin::DragActions::COPY) {
        out |= DndAction::Copy;
    }
    if a.contains(fwin::DragActions::MOVE) {
        out |= DndAction::Move;
    }
    out
}

fn buffer(bytes: &[u8]) -> Option<fmem::Buffer> {
    let vmo = zx::Vmo::create(bytes.len() as u64).ok()?;
    vmo.write(bytes, 0).ok()?;
    Some(fmem::Buffer { vmo, size: bytes.len() as u64 })
}

struct Client;

impl platform::DragBackend for Client {
    fn start(&self, request: DragRequest) -> bool {
        if crate::wm_link::gone() {
            return false;
        }
        let source = request.source_koid;
        let Some(view_ref) = crate::clipboard::view_ref_for(source) else {
            log::warn!("S6d: a drag from an unknown window {source}; kept in the window");
            return false;
        };
        let job = move || async move {
            let end = run(request, view_ref).await;
            platform::drag_ended(end);
        };
        match crate::shell::run_on_worker(job) {
            Ok(()) => true,
            Err(e) => {
                log::warn!("S6d: cannot start a drag ({e}); kept in the window");
                false
            }
        }
    }
}

/// A MIME type, not an X11 target name (`UTF8_STRING`), which toolkits
/// written for Linux offer beside the real types; the clipboard takes only
/// MIME types (B36).
fn is_mime(name: &str) -> bool {
    name.split_once('/').is_some_and(|(t, s)| !t.is_empty() && !s.is_empty())
}

async fn run(request: DragRequest, view_ref: fidl_fuchsia_ui_views::ViewRef) -> DragEnd {
    let mime_types: Vec<String> =
        request.offers.iter().map(|(m, _)| m.clone()).filter(|m| is_mime(m)).take(16).collect();
    let accepting_apps = if request.files {
        let paths = uri_paths(&request);
        ACCEPTING.get().map(|f| f(&paths)).unwrap_or_default()
    } else {
        Vec::new()
    };
    if !request.files {
        // The bytes go to the clipboard's drag slot, never to the window
        // manager. Without the clipboard a drop elsewhere reads nothing; in
        // this app it still works.
        let payloads: Vec<fclip::Payload> = request
            .offers
            .iter()
            .filter(|(m, _)| is_mime(m))
            .take(fclip::MAX_TYPES as usize)
            .filter_map(|(m, b)| Some(fclip::Payload { mime_type: m.clone(), data: buffer(b)? }))
            .collect();
        match fuchsia_component::client::connect_to_protocol::<fclip::ClipboardMarker>() {
            Ok(clipboard) => {
                let dup = match fuchsia_scenic::duplicate_view_ref(&view_ref) {
                    Ok(v) => v,
                    Err(_) => return DragEnd::Cancelled,
                };
                match clipboard.offer_drag(dup, payloads).await {
                    Ok(Ok(())) => {}
                    other => log::warn!("S6d: the clipboard refused the drag's offer: {other:?}"),
                }
            }
            Err(e) => log::warn!("S6d: no clipboard for the drag's offer ({e:?})"),
        }
    }
    let icon = request.icon.as_ref().and_then(|(data, w, h)| {
        let (w, h) = (*w, *h);
        (w > 0 && h > 0 && w <= fwin::MAX_DRAG_ICON && h <= fwin::MAX_DRAG_ICON).then(|| {
            fwin::DragIcon {
                pixels: buffer(data),
                width: Some(w),
                height: Some(h),
                hotspot: Some(fidl_fuchsia_math::Point { x: w as i32 / 2, y: h as i32 / 2 }),
                ..Default::default()
            }
        })
    });
    let window_self = match crate::wm_link::connect::<fwin::WindowSelfMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("S6d: no window manager for the drag ({e:?})");
            return DragEnd::Cancelled;
        }
    };
    let kind = if request.files { fwin::DragKind::Files } else { fwin::DragKind::Data };
    log::info!("S6d: drag from {} ({kind:?}, {mime_types:?})", request.source_koid);
    let outcome = window_self
        .start_drag(fwin::WindowSelfStartDragRequest {
            // SEC2: the source window, by its `ViewRef`.
            view_ref: crate::views::for_call(request.source_koid, "StartDrag"),
            kind: Some(kind),
            mime_types: Some(mime_types),
            actions: Some(to_fidl(request.actions)),
            count: Some(request.count),
            icon,
            accepting_apps: Some(accepting_apps.into_iter().take(64).collect()),
            ..Default::default()
        })
        .await;
    match outcome {
        Ok(fwin::DragOutcome::DroppedHere(a)) | Ok(fwin::DragOutcome::DroppedOnWindow(a)) => {
            DragEnd::Dropped(from_fidl(a))
        }
        Ok(fwin::DragOutcome::DroppedOnApp(app)) => DragEnd::DroppedOnApp(app),
        Ok(other) => {
            log::info!("S6d: the drag ended without a drop ({other:?})");
            DragEnd::Cancelled
        }
        Err(e) => {
            crate::wm_link::note_error("StartDrag", &e);
            DragEnd::Cancelled
        }
    }
}

/// A files drag's paths (`file:///files/...` URLs, decoded).
fn uri_paths(request: &DragRequest) -> Vec<String> {
    let Some((_, bytes)) = request.offers.iter().find(|(m, _)| m == "text/uri-list") else {
        return Vec::new();
    };
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|l| l.trim().strip_prefix("file://").map(|p| p.replace("%20", " ")))
        .collect()
}

/// Install the source half. Once, at bootstrap.
pub(crate) fn install() {
    platform::set_drag_backend(Box::new(Client));
}

/// Make window `koid` a drop target: the window manager calls it while a
/// drag is over it.
pub(crate) fn register_target(koid: u64) {
    let job = move || async move {
        let window_self = match crate::wm_link::connect::<fwin::WindowSelfMarker>() {
            Ok(p) => p,
            Err(e) => return log::warn!("S6d: no window manager for drop targets ({e:?})"),
        };
        let (client, stream) = fidl::endpoints::create_request_stream::<fwin::DragTargetMarker>();
        let Some(view_ref) = crate::views::for_call(koid, "RegisterDragTarget") else { return };
        if let Err(e) = window_self.register_drag_target(view_ref, client) {
            return crate::wm_link::note_error("RegisterDragTarget", &e);
        }
        if let Err(e) = serve_target(koid, stream).await {
            log::debug!("S6d: window {koid}'s drop target ended: {e:?}");
        }
    };
    if let Err(e) = crate::shell::run_on_worker(job) {
        log::warn!("S6d: cannot make window {koid} a drop target ({e})");
    }
}

async fn serve_target(
    koid: u64,
    mut stream: fwin::DragTargetRequestStream,
) -> Result<(), fidl::Error> {
    // The window manager speaks the view's coordinates; the toolkit's are
    // logical.
    let logical = |v: f64| v / f64::from(crate::ui_scale()).max(0.01);
    // For the log: a target's answer is logged when it changes.
    let mut last_accepted = false;
    // Whether the drag over this window carries files (drops on the shell).
    let mut files = false;
    while let Some(request) = stream.try_next().await? {
        match request {
            fwin::DragTargetRequest::Enter {
                x,
                y,
                kind,
                mime_types,
                actions,
                same_app,
                responder,
            } => {
                files = kind == fwin::DragKind::Files;
                let a = platform::target_enter(
                    koid,
                    logical(x),
                    logical(y),
                    mime_types,
                    from_fidl(actions),
                    same_app,
                );
                log::info!(
                    "S6d: a drag over window {koid} ({}) at ({:.0}, {:.0}): {}; targets {}",
                    if same_app { "this app's" } else { "another app's" },
                    logical(x),
                    logical(y),
                    if a.accepted { "a target takes it" } else { "nothing here takes it" },
                    platform::targets_of(koid)
                );
                last_accepted = a.accepted;
                responder.send(a.accepted, to_fidl(a.action), drop_app(files, &a).as_deref())?;
            }
            fwin::DragTargetRequest::Motion { x, y, responder } => {
                let a = platform::target_motion(koid, logical(x), logical(y));
                if a.accepted != last_accepted {
                    last_accepted = a.accepted;
                    log::info!(
                        "S6d: at ({:.0}, {:.0}) in window {koid}: {}",
                        logical(x),
                        logical(y),
                        if a.accepted { "a target takes it" } else { "nothing takes it" }
                    );
                }
                responder.send(a.accepted, to_fidl(a.action), drop_app(files, &a).as_deref())?;
            }
            fwin::DragTargetRequest::Leave { .. } => platform::target_leave(koid),
            fwin::DragTargetRequest::Drop { x, y, responder } => {
                let taken = match platform::target_drop(koid, logical(x), logical(y)) {
                    DropPlan::Refuse => false,
                    DropPlan::Delivered => true,
                    DropPlan::Read(mime) => {
                        let data = read_drop(koid, &mime).await;
                        platform::target_deliver(koid, data)
                    }
                };
                log::info!(
                    "S6d: a drop on window {koid} {}",
                    if taken { "taken" } else { "refused" }
                );
                responder.send(taken)?;
            }
        }
    }
    Ok(())
}

/// The drop's bytes from the clipboard's drag slot (this window is the one
/// the window manager named).
async fn read_drop(koid: u64, mime: &str) -> Option<(Vec<u8>, String)> {
    let view_ref = crate::clipboard::view_ref_for(koid)?;
    let clipboard =
        fuchsia_component::client::connect_to_protocol::<fclip::ClipboardMarker>().ok()?;
    match clipboard.read_drop(view_ref, &[mime.to_string()]).await {
        Ok(Ok((mime_type, data))) => {
            const MAX_DROP_BYTES: u64 = 16 * 1024 * 1024;
            if data.size > MAX_DROP_BYTES {
                log::warn!(
                    "S6d: drop payload size {} exceeds {MAX_DROP_BYTES}; rejecting",
                    data.size
                );
                return None;
            }
            let len = usize::try_from(data.size).ok()?;
            let mut bytes = vec![0u8; len];
            data.vmo.read(&mut bytes, 0).ok()?;
            Some((bytes, mime_type))
        }
        other => {
            log::warn!("S6d: reading the drop failed: {:?}", other.map(|r| r.map(|_| ())));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_drag_over_a_dock_icon_names_its_app() {
        set_drop_apps([(7u128, "org.edit".to_string())]);
        let over = |rect| platform::TargetAnswer { accepted: true, action: DndAction::Copy, rect };
        assert_eq!(drop_app(true, &over(Some(7))).as_deref(), Some("org.edit"));
        // Not a files drag, not an icon, or nothing taking it: no app.
        assert_eq!(drop_app(false, &over(Some(7))), None);
        assert_eq!(drop_app(true, &over(Some(8))), None);
        assert_eq!(drop_app(true, &over(None)), None);
        let refused =
            platform::TargetAnswer { accepted: false, action: DndAction::empty(), rect: Some(7) };
        assert_eq!(drop_app(true, &refused), None);
        set_drop_apps([]);
    }

    #[test]
    fn x11_names_are_not_offered() {
        assert!(is_mime("text/plain;charset=utf-8"));
        assert!(is_mime("text/uri-list"));
        for name in ["UTF8_STRING", "STRING", "TEXT", "/plain", "text/"] {
            assert!(!is_mime(name), "{name}");
        }
    }
}
