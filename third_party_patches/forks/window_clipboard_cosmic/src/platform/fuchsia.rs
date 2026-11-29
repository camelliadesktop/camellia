// Camellia (B36, //src/camellia/documentation/b36_clipboard.md): the
// clipboard on Fuchsia. Transport-free: the process's client runtime
// (`winit_fuchsia_runtime`) installs a `Backend` at start-up that answers
// over `camellia.clipboard`; this file only maps window_clipboard's calls
// onto it. Without one (an app outside Camellia's runtime) every read fails
// and every write is dropped, as on the no-op platform. No primary
// selection.
//
// S6c (s6_trash_recents_dnd.md section 4.3): drag-and-drop within one
// window, made here from the window's own pointer events, which the runtime
// hands to `dnd_pointer` while a drag lasts (on Wayland the compositor makes
// the same events). Nothing crosses the process.

use crate::{dnd::DndProvider, ClipboardProvider};

use dnd::{DndAction, DndDestinationRectangle, DndSurface, Icon, OfferEvent, SourceEvent};
use mime::{AllowedMimeTypes, AsMimeTypes, ClipboardStoreData};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::borrow::Cow;
use std::error::Error;
use std::sync::{Mutex, OnceLock};

/// What a copy is called when it is plain text.
pub const TEXT: &str = "text/plain;charset=utf-8";

/// The process's clipboard transport. `read` returns the first of
/// `accepted` the clipboard holds, as (bytes, MIME type); `write` replaces
/// the clipboard with every representation given. Both are called on the UI
/// thread and must answer (or fail) promptly.
pub trait Backend: Send + Sync {
    fn read(&self, accepted: &[String]) -> Result<(Vec<u8>, String), Box<dyn Error>>;
    fn write(&self, payloads: Vec<(String, Vec<u8>)>) -> Result<(), Box<dyn Error>>;
}

static BACKEND: OnceLock<Box<dyn Backend>> = OnceLock::new();

/// Called once by the client runtime at start-up.
pub fn set_backend(backend: Box<dyn Backend>) {
    let _ = BACKEND.set(backend);
}

fn backend() -> Result<&'static dyn Backend, Box<dyn Error>> {
    BACKEND.get().map(|b| b.as_ref()).ok_or_else(|| Box::new(Unavailable) as Box<dyn Error>)
}

pub struct Clipboard;

pub fn connect<W: HasDisplayHandle + ?Sized>(
    _window: &W,
) -> Result<Clipboard, Box<dyn Error>> {
    Ok(Clipboard)
}

impl ClipboardProvider for Clipboard {
    fn read(&self) -> Result<String, Box<dyn Error>> {
        let (bytes, _) = backend()?.read(&[TEXT.to_string()])?;
        Ok(String::from_utf8(bytes)?)
    }

    fn write(&mut self, contents: String) -> Result<(), Box<dyn Error>> {
        backend()?.write(vec![(TEXT.to_string(), contents.into_bytes())])
    }

    fn read_data<T: 'static>(&self) -> Option<Result<T, Box<dyn Error>>>
    where
        T: AllowedMimeTypes,
    {
        let read = || -> Result<T, Box<dyn Error>> {
            let (bytes, mime) = backend()?.read(&T::allowed())?;
            T::try_from((bytes, mime)).map_err(|_| Box::new(mime::Error) as Box<dyn Error>)
        };
        Some(read())
    }

    fn write_data<T: Send + Sync + 'static>(
        &mut self,
        contents: ClipboardStoreData<T>,
    ) -> Option<Result<(), Box<dyn Error>>>
    where
        T: AsMimeTypes,
    {
        let data = contents.0;
        let payloads: Vec<(String, Vec<u8>)> = data
            .available()
            .iter()
            .filter_map(|m| data.as_bytes(m).map(|b| (m.clone(), b.into_owned())))
            .collect();
        Some(backend().and_then(|b| b.write(payloads)))
    }

    fn read_raw(
        &self,
        allowed: Vec<String>,
    ) -> Option<Result<(Vec<u8>, String), Box<dyn Error>>> {
        Some(backend().and_then(|b| b.read(&allowed)))
    }
}

impl DndProvider for Clipboard {
    fn init_dnd(&self, tx: Box<dyn dnd::Sender<DndSurface> + Send + Sync + 'static>) {
        DND.lock().unwrap().sender = Some(tx);
    }

    fn start_dnd<D: AsMimeTypes + Send + 'static>(
        &self,
        _internal: bool,
        source_surface: DndSurface,
        icon_surface: Option<Icon>,
        content: D,
        actions: DndAction,
    ) {
        // The content is small (paths, a selection of text): taken whole now,
        // so the drop needs nothing from the source.
        let offers: Vec<(String, Vec<u8>)> = content
            .available()
            .iter()
            .filter_map(|m| content.as_bytes(m).map(|b| (m.to_string(), b.into_owned())))
            .collect();
        let source_koid = koid_of(&source_surface);
        DND.lock().unwrap().start(source_surface, offers.clone(), actions);
        // S6d: the window manager takes the drag when there is one; else it
        // stays in its window (S6c).
        let Some(drag_backend) = DRAG_BACKEND.get() else { return };
        let files = FILE_DROP.get().is_some() && is_files(&offers);
        let icon = match icon_surface {
            Some(Icon::Buffer { data, width, height, .. }) => Some((data, width, height)),
            _ => None,
        };
        let count = if files { uri_list(&offers).len() as u32 } else { 1 };
        let request = DragRequest { source_koid, files, offers, actions, count, icon };
        if drag_backend.start(request) {
            if let Some(drag) = DND.lock().unwrap().drag.as_mut() {
                drag.remote = true;
            }
        }
    }

    fn end_dnd(&self) {
        DND.lock().unwrap().drag = None;
    }

    fn register_dnd_destination(
        &self,
        surface: DndSurface,
        rectangles: Vec<DndDestinationRectangle>,
    ) {
        DND.lock().unwrap().register(surface, rectangles);
    }

    fn set_action(&self, action: DndAction) {
        if let Some(drag) = DND.lock().unwrap().drag.as_mut() {
            drag.action = action;
        }
    }

    fn peek_offer<D: AllowedMimeTypes + 'static>(
        &self,
        mime_type: Option<Cow<'static, str>>,
    ) -> std::io::Result<D> {
        let dnd = DND.lock().unwrap();
        let drag = dnd.drag.as_ref().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "no drag")
        })?;
        let allowed = D::allowed();
        let found = drag.offers.iter().find(|(m, _)| match &mime_type {
            Some(want) => m == want.as_ref(),
            None => allowed.iter().any(|a| a == m),
        });
        let (mime, bytes) = found.ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "no such type")
        })?;
        D::try_from((bytes.clone(), mime.clone())).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "unreadable offer")
        })
    }
}

// --- S6c: drag-and-drop within one window ----------------------------------

/// What the pointer did, as the runtime reports it during a drag.
/// Coordinates are logical, relative to the drag's window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DndPointer {
    Moved { x: f64, y: f64 },
    Released { x: f64, y: f64 },
    /// The pointer left the window, or the drag was abandoned.
    Cancelled,
}

/// The runtime's hook: while a drag lasts, every pointer event of the
/// window goes here and not to the toolkit (on Wayland the compositor holds
/// the pointer for the drag). Returns whether a drag took the event.
pub fn dnd_pointer(event: DndPointer) -> bool {
    let mut dnd = DND.lock().unwrap();
    // S6d: the window manager has the pointer for a drag it took.
    if dnd.drag.as_ref().is_some_and(|d| d.remote) {
        return true;
    }
    dnd.pointer(event)
}

/// How the last drag ended, for the runtime's log (this crate has no
/// logger): the drop target and type, or why there was none.
pub fn dnd_outcome() -> String {
    DND.lock().unwrap().outcome.clone()
}

/// Whether a drag is in progress.
pub fn dnd_active() -> bool {
    DND.lock().unwrap().drag.is_some()
}

static DND: Mutex<Dnd> = Mutex::new(Dnd {
    sender: None,
    destinations: Vec::new(),
    drag: None,
    outcome: String::new(),
    over_here: None,
});

struct Drag {
    surface: DndSurface,
    /// Every type the source offers, with its bytes.
    offers: Vec<(String, Vec<u8>)>,
    actions: DndAction,
    /// The destination's choice (`set_action`), if it made one.
    action: DndAction,
    /// The destination under the pointer, once the drag has entered.
    over: Option<Option<u128>>,
    /// S6d: the window manager took the drag; this window's pointer events
    /// are not the drag's, and it ends with `drag_ended`.
    remote: bool,
}

struct Dnd {
    sender: Option<Box<dyn dnd::Sender<DndSurface> + Send + Sync>>,
    /// Each window's drop targets, as the toolkit last laid them out.
    destinations: Vec<(DndSurface, Vec<DndDestinationRectangle>)>,
    drag: Option<Drag>,
    outcome: String,
    /// S6d: a drag (from anywhere) over one of this app's windows, as the
    /// window manager reports it.
    over_here: Option<OverHere>,
}

/// S6d: what a window of this app knows of a drag over it.
struct OverHere {
    koid: u64,
    surface: DndSurface,
    mime_types: Vec<String>,
    actions: DndAction,
    same_app: bool,
    /// The drop target under the pointer, and what it would take.
    rect: Option<u128>,
    mime: Option<String>,
    action: DndAction,
}

fn same(a: &DndSurface, b: &DndSurface) -> bool {
    match (a.0.window_handle(), b.0.window_handle()) {
        (Ok(a), Ok(b)) => a.as_raw() == b.as_raw(),
        _ => false,
    }
}

/// The action a destination gets: its preferred one when the source allows
/// it, else copy, else move.
fn choose(rect: &DndDestinationRectangle, source: DndAction) -> DndAction {
    let common = rect.actions & source;
    [rect.preferred, DndAction::Copy, DndAction::Move]
        .into_iter()
        .find(|a| !a.is_empty() && common.contains(*a))
        .unwrap_or(DndAction::empty())
}

/// The type a destination gets: its first that the source offers (any, if it
/// names none).
fn pick<'a>(rect: &DndDestinationRectangle, offers: &'a [(String, Vec<u8>)]) -> Option<&'a (String, Vec<u8>)> {
    if rect.mime_types.is_empty() {
        return offers.first();
    }
    rect.mime_types.iter().find_map(|want| offers.iter().find(|(m, _)| m == want.as_ref()))
}

impl Dnd {
    fn send(&self, event: dnd::DndEvent<DndSurface>) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(event);
        }
    }

    fn start(&mut self, surface: DndSurface, offers: Vec<(String, Vec<u8>)>, actions: DndAction) {
        self.drag = Some(Drag {
            surface,
            offers,
            actions,
            action: DndAction::empty(),
            over: None,
            remote: false,
        });
    }

    fn register(&mut self, surface: DndSurface, rectangles: Vec<DndDestinationRectangle>) {
        self.destinations.retain(|(s, _)| !same(s, &surface));
        if !rectangles.is_empty() {
            self.destinations.push((surface, rectangles));
        }
    }

    /// The innermost drop target under (x, y): the smallest that holds the
    /// point (a folder's row inside the folder view that is a target too),
    /// whatever order the toolkit lists them in.
    fn under(&self, surface: &DndSurface, x: f64, y: f64) -> Option<&DndDestinationRectangle> {
        let (_, rects) = self.destinations.iter().find(|(s, _)| same(s, surface))?;
        rects
            .iter()
            .filter(|r| {
                let b = &r.rectangle;
                x >= b.x && y >= b.y && x < b.x + b.width && y < b.y + b.height
            })
            .min_by(|a, b| {
                let area = |r: &DndDestinationRectangle| r.rectangle.width * r.rectangle.height;
                area(a).total_cmp(&area(b))
            })
    }

    fn pointer(&mut self, event: DndPointer) -> bool {
        let Some(drag) = self.drag.as_ref() else { return false };
        let surface = drag.surface.clone();
        let mimes: Vec<String> = drag.offers.iter().map(|(m, _)| m.clone()).collect();
        let source_actions = drag.actions;
        let was = drag.over;
        match event {
            DndPointer::Moved { x, y } => {
                let rect = self.under(&surface, x, y).cloned();
                let id = rect.as_ref().map(|r| r.id);
                if was == Some(id) {
                    self.send(dnd::DndEvent::Offer(id, OfferEvent::Motion { x, y }));
                    return true;
                }
                if let Some(Some(old)) = was {
                    self.send(dnd::DndEvent::Offer(Some(old), OfferEvent::LeaveDestination));
                }
                self.send(dnd::DndEvent::Offer(
                    id,
                    OfferEvent::Enter { x, y, mime_types: mimes, surface },
                ));
                let accepted = rect.as_ref().and_then(|r| {
                    let action = choose(r, source_actions);
                    let mime = pick(r, &self.drag.as_ref().unwrap().offers).map(|(m, _)| m.clone());
                    (!action.is_empty() && mime.is_some()).then_some((action, mime))
                });
                match accepted {
                    Some((action, mime)) => {
                        self.send(dnd::DndEvent::Offer(id, OfferEvent::SelectedAction(action)));
                        self.send(dnd::DndEvent::Source(SourceEvent::Action(action)));
                        self.send(dnd::DndEvent::Source(SourceEvent::Mime(mime)));
                        self.drag.as_mut().unwrap().action = action;
                    }
                    None => self.send(dnd::DndEvent::Source(SourceEvent::Mime(None))),
                }
                self.drag.as_mut().unwrap().over = Some(id);
            }
            DndPointer::Released { x, y } => {
                // A release where no move came first lands where it is.
                if was.is_none() {
                    self.pointer(DndPointer::Moved { x, y });
                }
                let drag = self.drag.take().unwrap();
                let id = drag.over.flatten();
                let rect = id.and_then(|_| self.under(&drag.surface, x, y).cloned());
                let data = rect.as_ref().and_then(|r| pick(r, &drag.offers)).cloned();
                let targets = self
                    .destinations
                    .iter()
                    .find(|(s, _)| same(s, &drag.surface))
                    .map_or(0, |(_, r)| r.len());
                let offered: Vec<&str> = drag.offers.iter().map(|(m, _)| m.as_str()).collect();
                self.outcome = match (&id, &rect, &data) {
                    _ if self.sender.is_none() => "cancelled: no event sender".into(),
                    (None, _, _) => format!("cancelled: no drop target under ({x:.0}, {y:.0}) of {targets}"),
                    (_, Some(r), None) => format!(
                        "cancelled: target takes {:?}, the drag offers {offered:?}",
                        r.mime_types
                    ),
                    _ if drag.action.is_empty() => format!(
                        "cancelled: no common action (source {:?})",
                        drag.actions
                    ),
                    (Some(id), _, Some((m, _))) => format!("dropped on {id} as {m} ({:?})", drag.action),
                    _ => "cancelled".into(),
                };
                match (id, data) {
                    (Some(id), Some((mime_type, data))) if !drag.action.is_empty() => {
                        self.send(dnd::DndEvent::Offer(Some(id), OfferEvent::Drop));
                        self.send(dnd::DndEvent::Offer(Some(id), OfferEvent::Data { data, mime_type }));
                        self.send(dnd::DndEvent::Source(SourceEvent::Dropped));
                        self.send(dnd::DndEvent::Source(SourceEvent::Finished));
                        self.send(dnd::DndEvent::Offer(None, OfferEvent::Leave));
                    }
                    _ => {
                        if let Some(id) = id {
                            self.send(dnd::DndEvent::Offer(Some(id), OfferEvent::LeaveDestination));
                        }
                        self.send(dnd::DndEvent::Source(SourceEvent::Cancelled));
                        self.send(dnd::DndEvent::Offer(None, OfferEvent::Leave));
                    }
                }
            }
            DndPointer::Cancelled => {
                let drag = self.drag.take().unwrap();
                if let Some(Some(id)) = drag.over {
                    self.send(dnd::DndEvent::Offer(Some(id), OfferEvent::LeaveDestination));
                }
                self.send(dnd::DndEvent::Source(SourceEvent::Cancelled));
                if drag.over.is_some() {
                    self.send(dnd::DndEvent::Offer(None, OfferEvent::Leave));
                }
            }
        }
        true
    }
}

// --- S6d: drags the window manager carries across apps -------------------

/// A drag handed to the window manager (`camellia.window.WindowSelf.StartDrag`).
pub struct DragRequest {
    /// The source window (its `ViewRef`'s koid).
    pub source_koid: u64,
    /// Files from the user's files (a `text/uri-list` of `file:///files/...`
    /// from an app that opens files elsewhere): dropped on another app they
    /// open there, and no bytes move.
    pub files: bool,
    /// Every type with its bytes (offered to the clipboard's drag slot for a
    /// data drag).
    pub offers: Vec<(String, Vec<u8>)>,
    pub actions: DndAction,
    pub count: u32,
    /// The toolkit's drag image: premultiplied ARGB8888, little-endian (BGRA
    /// bytes), `width * height`.
    pub icon: Option<(std::sync::Arc<Vec<u8>>, u32, u32)>,
}

/// The runtime's half of a cross-app drag.
pub trait DragBackend: Send + Sync {
    /// Hand the drag to the window manager; `false` when there is none (the
    /// drag then stays in its window). Its end comes back as `drag_ended`.
    fn start(&self, request: DragRequest) -> bool;
}

static DRAG_BACKEND: OnceLock<Box<dyn DragBackend>> = OnceLock::new();

/// Called once by the client runtime at start-up.
pub fn set_drag_backend(backend: Box<dyn DragBackend>) {
    let _ = DRAG_BACKEND.set(backend);
}

/// What a file drop on another app does: `(app id, the file paths)`. An app
/// that installs it (the Files app, which holds Open With) can drag files
/// out of itself.
pub type FileDropHook = Box<dyn Fn(String, Vec<String>) + Send + Sync>;

static FILE_DROP: OnceLock<FileDropHook> = OnceLock::new();

/// Called by an app that opens files in other apps (Files).
pub fn set_file_drop_hook(hook: FileDropHook) {
    let _ = FILE_DROP.set(hook);
}

/// How the window manager says a drag ended.
#[derive(Debug, Clone, PartialEq)]
pub enum DragEnd {
    Cancelled,
    /// Dropped in this app, or on another app's window that took the data.
    Dropped(DndAction),
    /// Files dropped on another app: they open there.
    DroppedOnApp(String),
}

/// The runtime, when `StartDrag` answers: the source's events.
pub fn drag_ended(end: DragEnd) {
    let mut dnd = DND.lock().unwrap();
    let Some(drag) = dnd.drag.take() else { return };
    match end {
        DragEnd::Dropped(action) => {
            dnd.outcome = format!("dropped ({action:?})");
            dnd.send(dnd::DndEvent::Source(SourceEvent::Action(action)));
            dnd.send(dnd::DndEvent::Source(SourceEvent::Dropped));
            dnd.send(dnd::DndEvent::Source(SourceEvent::Finished));
        }
        DragEnd::DroppedOnApp(app) => {
            // Nothing moves here: the files open in the other app.
            dnd.outcome = format!("files opened in {app}");
            dnd.send(dnd::DndEvent::Source(SourceEvent::Cancelled));
            drop(dnd);
            if let Some(hook) = FILE_DROP.get() {
                hook(app, uri_list(&drag.offers));
            }
        }
        DragEnd::Cancelled => {
            dnd.outcome = "cancelled".into();
            dnd.send(dnd::DndEvent::Source(SourceEvent::Cancelled));
        }
    }
}

fn koid_of(surface: &DndSurface) -> u64 {
    match surface.0.window_handle().map(|h| h.as_raw()) {
        Ok(raw_window_handle::RawWindowHandle::Fuchsia(h)) => h.view_ref_koid,
        _ => 0,
    }
}

/// The paths of a `text/uri-list` offer of `file://` URLs.
fn uri_list(offers: &[(String, Vec<u8>)]) -> Vec<String> {
    let Some((_, bytes)) = offers.iter().find(|(m, _)| m == "text/uri-list") else {
        return Vec::new();
    };
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("file://"))
        .map(percent_decode)
        .collect()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let (Some(h), Some(l)) = (hex(b.get(i + 1)), hex(b.get(i + 2))) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(c: Option<&u8>) -> Option<u8> {
    match c? {
        c @ b'0'..=b'9' => Some(c - b'0'),
        c @ b'a'..=b'f' => Some(c - b'a' + 10),
        c @ b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Whether an offer is files in the user's files.
fn is_files(offers: &[(String, Vec<u8>)]) -> bool {
    let paths = uri_list(offers);
    !paths.is_empty() && paths.iter().all(|p| p.starts_with("/files/"))
}

/// What the window manager is told about a drop target here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetAnswer {
    pub accepted: bool,
    pub action: DndAction,
    /// The drop target under the pointer (its toolkit id), if any.
    pub rect: Option<u128>,
}

/// How a drop here gets its data.
#[derive(Debug, Clone, PartialEq)]
pub enum DropPlan {
    /// No target takes it.
    Refuse,
    /// Delivered already, from this app's own drag.
    Delivered,
    /// The runtime reads this type from the clipboard's drag slot, then calls
    /// `target_deliver`.
    Read(String),
}

impl Dnd {
    /// S6d: point the drag at the target under (x, y) of the window, and
    /// say what it would take.
    fn aim(&mut self, x: f64, y: f64, enter: bool) -> TargetAnswer {
        let Some(here) = self.over_here.as_ref() else {
            return TargetAnswer { accepted: false, action: DndAction::empty(), rect: None };
        };
        let surface = here.surface.clone();
        let (mimes, actions, old) = (here.mime_types.clone(), here.actions, here.rect);
        let rect = self.under(&surface, x, y).cloned();
        let id = rect.as_ref().map(|r| r.id);
        let mime = rect.as_ref().and_then(|r| {
            if r.mime_types.is_empty() {
                mimes.first().cloned()
            } else {
                r.mime_types.iter().find(|w| mimes.iter().any(|m| m == w.as_ref())).map(|w| w.to_string())
            }
        });
        let action = rect.as_ref().map_or(DndAction::empty(), |r| choose(r, actions));
        if enter || id != old {
            if !enter {
                if let Some(old) = old {
                    self.send(dnd::DndEvent::Offer(Some(old), OfferEvent::LeaveDestination));
                }
            }
            self.send(dnd::DndEvent::Offer(
                id,
                OfferEvent::Enter { x, y, mime_types: mimes, surface },
            ));
            if id.is_some() && mime.is_some() && !action.is_empty() {
                self.send(dnd::DndEvent::Offer(id, OfferEvent::SelectedAction(action)));
            }
        } else {
            self.send(dnd::DndEvent::Offer(id, OfferEvent::Motion { x, y }));
        }
        let here = self.over_here.as_mut().unwrap();
        here.rect = id;
        here.mime = mime.clone();
        here.action = action;
        TargetAnswer { accepted: id.is_some() && mime.is_some() && !action.is_empty(), action, rect: id }
    }
}

/// The window manager: a drag came over window `koid` (coordinates logical,
/// in the window).
pub fn target_enter(
    koid: u64,
    x: f64,
    y: f64,
    mime_types: Vec<String>,
    actions: DndAction,
    same_app: bool,
) -> TargetAnswer {
    let mut dnd = DND.lock().unwrap();
    let surface = dnd.destinations.iter().find(|(s, _)| koid_of(s) == koid).map(|(s, _)| s.clone());
    let Some(surface) = surface else {
        dnd.over_here = None;
        return TargetAnswer { accepted: false, action: DndAction::empty(), rect: None };
    };
    dnd.over_here = Some(OverHere {
        koid,
        surface,
        mime_types,
        actions,
        same_app,
        rect: None,
        mime: None,
        action: DndAction::empty(),
    });
    dnd.aim(x, y, true)
}

/// A window's drop targets, described for the runtime's log.
pub fn targets_of(koid: u64) -> String {
    let dnd = DND.lock().unwrap();
    match dnd.destinations.iter().find(|(s, _)| koid_of(s) == koid) {
        None => "none registered".into(),
        Some((_, rects)) => rects
            .iter()
            .map(|r| {
                let b = &r.rectangle;
                format!("[{:.0},{:.0} {:.0}x{:.0} {:?}]", b.x, b.y, b.width, b.height, r.actions)
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

pub fn target_motion(koid: u64, x: f64, y: f64) -> TargetAnswer {
    let mut dnd = DND.lock().unwrap();
    if dnd.over_here.as_ref().map(|h| h.koid) != Some(koid) {
        return TargetAnswer { accepted: false, action: DndAction::empty(), rect: None };
    }
    dnd.aim(x, y, false)
}

pub fn target_leave(koid: u64) {
    let mut dnd = DND.lock().unwrap();
    if dnd.over_here.as_ref().map(|h| h.koid) != Some(koid) {
        return;
    }
    let here = dnd.over_here.take().unwrap();
    if let Some(id) = here.rect {
        dnd.send(dnd::DndEvent::Offer(Some(id), OfferEvent::LeaveDestination));
    }
    dnd.send(dnd::DndEvent::Offer(None, OfferEvent::Leave));
}

/// The drop on window `koid`. A drag from this app delivers its own bytes
/// here and now; one from another app is read by the runtime.
pub fn target_drop(koid: u64, x: f64, y: f64) -> DropPlan {
    let mut dnd = DND.lock().unwrap();
    if dnd.over_here.as_ref().map(|h| h.koid) != Some(koid) {
        return DropPlan::Refuse;
    }
    let answer = dnd.aim(x, y, false);
    let here = dnd.over_here.as_ref().unwrap();
    let (Some(id), Some(mime)) = (here.rect, here.mime.clone()) else {
        drop(dnd);
        target_leave(koid);
        return DropPlan::Refuse;
    };
    if !answer.accepted {
        drop(dnd);
        target_leave(koid);
        return DropPlan::Refuse;
    }
    dnd.send(dnd::DndEvent::Offer(Some(id), OfferEvent::Drop));
    if !here.same_app {
        return DropPlan::Read(mime);
    }
    let data = dnd
        .drag
        .as_ref()
        .and_then(|d| d.offers.iter().find(|(m, _)| *m == mime).map(|(_, b)| b.clone()));
    match data {
        Some(data) => {
            dnd.send(dnd::DndEvent::Offer(Some(id), OfferEvent::Data { data, mime_type: mime }));
            dnd.over_here = None;
            dnd.send(dnd::DndEvent::Offer(None, OfferEvent::Leave));
            DropPlan::Delivered
        }
        None => {
            drop(dnd);
            target_leave(koid);
            DropPlan::Refuse
        }
    }
}

/// The runtime read a drop's data (`None`: it could not).
pub fn target_deliver(koid: u64, data: Option<(Vec<u8>, String)>) -> bool {
    let mut dnd = DND.lock().unwrap();
    let Some(here) = dnd.over_here.take().filter(|h| h.koid == koid) else { return false };
    let taken = match (here.rect, data) {
        (Some(id), Some((data, mime_type))) => {
            dnd.send(dnd::DndEvent::Offer(Some(id), OfferEvent::Data { data, mime_type }));
            true
        }
        _ => false,
    };
    dnd.send(dnd::DndEvent::Offer(None, OfferEvent::Leave));
    taken
}

/// No backend installed (not running under Camellia's runtime).
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("no clipboard in this process")]
struct Unavailable;
