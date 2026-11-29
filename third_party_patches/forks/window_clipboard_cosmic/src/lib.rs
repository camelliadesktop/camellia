pub use mime;

#[cfg(all(
    unix,
    not(any(
        target_os = "fuchsia",
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        target_os = "emscripten",
        target_os = "redox"
    ))
))]
#[path = "platform/linux.rs"]
mod platform;

#[cfg(target_os = "windows")]
#[path = "platform/windows.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "platform/macos.rs"]
mod platform;

#[cfg(target_os = "ios")]
#[path = "platform/ios.rs"]
mod platform;

#[cfg(target_os = "android")]
#[path = "platform/android.rs"]
mod platform;

// Camellia (B36): the clipboard over `camellia.clipboard`, answered by the
// client runtime (platform/fuchsia.rs).
#[cfg(target_os = "fuchsia")]
#[path = "platform/fuchsia.rs"]
mod platform;

#[cfg(target_os = "fuchsia")]
pub mod fuchsia {
    pub use crate::platform::{
        dnd_active, dnd_outcome, dnd_pointer, drag_ended, set_backend, set_drag_backend,
        set_file_drop_hook, target_deliver, target_drop, target_enter, target_leave,
        target_motion, targets_of, Backend, DndPointer, DragBackend, DragEnd, DragRequest, DropPlan,
        FileDropHook, TargetAnswer, TEXT,
    };
    pub use ::dnd::DndAction;
}

#[cfg(not(any(
    target_os = "fuchsia",
    all(
        unix,
        not(any(
            target_os = "fuchsia",
            target_os = "macos",
            target_os = "ios",
            target_os = "android",
            target_os = "emscripten",
            target_os = "redox"
        ))
    ),
    target_os = "windows",
    target_os = "macos",
    target_os = "ios",
    target_os = "android"
)))]
#[path = "platform/dummy.rs"]
mod platform;

pub mod dnd;

use mime::ClipboardStoreData;
use raw_window_handle::HasDisplayHandle;
use std::error::Error;

pub type Clipboard = PlatformClipboard<platform::Clipboard>;

pub struct PlatformClipboard<C> {
    raw: C,
}

impl PlatformClipboard<platform::Clipboard> {
    /// Safety: the display handle must be valid for the lifetime of `Clipboard`
    pub unsafe fn connect<W: HasDisplayHandle + ?Sized>(
        window: &W,
    ) -> Result<Self, Box<dyn Error>> {
        Ok(PlatformClipboard {
            raw: platform::connect(window)?,
        })
    }

    pub fn read(&self) -> Result<String, Box<dyn Error>> {
        self.raw.read()
    }

    pub fn write(&mut self, contents: String) -> Result<(), Box<dyn Error>> {
        self.raw.write(contents)
    }
}

impl<C: ClipboardProvider> PlatformClipboard<C> {
    pub fn read_primary(&self) -> Option<Result<String, Box<dyn Error>>> {
        self.raw.read_primary()
    }

    pub fn write_primary(
        &mut self,
        contents: String,
    ) -> Option<Result<(), Box<dyn Error>>> {
        self.raw.write_primary(contents)
    }

    pub fn read_data<T: 'static>(&self) -> Option<Result<T, Box<dyn Error>>>
    where
        T: mime::AllowedMimeTypes,
    {
        self.raw.read_data()
    }

    pub fn write_data<T: Send + Sync + 'static>(
        &mut self,
        contents: ClipboardStoreData<T>,
    ) -> Option<Result<(), Box<dyn Error>>>
    where
        T: mime::AsMimeTypes,
    {
        self.raw.write_data(contents)
    }

    pub fn read_primary_data<T: 'static>(
        &self,
    ) -> Option<Result<T, Box<dyn Error>>>
    where
        T: mime::AllowedMimeTypes,
    {
        self.raw.read_primary_data()
    }

    pub fn read_primary_raw(
        &self,
        allowed: Vec<String>,
    ) -> Option<Result<(Vec<u8>, String), Box<dyn Error>>> {
        self.raw.read_primary_raw(allowed)
    }

    pub fn read_raw(
        &self,
        allowed: Vec<String>,
    ) -> Option<Result<(Vec<u8>, String), Box<dyn Error>>> {
        self.raw.read_raw(allowed)
    }

    pub fn write_primary_data<T: Send + Sync + 'static>(
        &mut self,
        contents: ClipboardStoreData<T>,
    ) -> Option<Result<(), Box<dyn Error>>>
    where
        T: mime::AsMimeTypes,
    {
        self.raw.write_primary_data(contents)
    }
}

pub trait ClipboardProvider {
    fn read(&self) -> Result<String, Box<dyn Error>>;

    fn write(&mut self, contents: String) -> Result<(), Box<dyn Error>>;

    fn read_primary(&self) -> Option<Result<String, Box<dyn Error>>> {
        None
    }

    fn write_primary(
        &mut self,
        _contents: String,
    ) -> Option<Result<(), Box<dyn Error>>> {
        None
    }

    fn read_data<T: 'static>(&self) -> Option<Result<T, Box<dyn Error>>>
    where
        T: mime::AllowedMimeTypes,
    {
        None
    }

    fn write_data<T: Send + Sync + 'static>(
        &mut self,
        _contents: ClipboardStoreData<T>,
    ) -> Option<Result<(), Box<dyn Error>>>
    where
        T: mime::AsMimeTypes,
    {
        None
    }

    fn read_primary_data<T: 'static>(&self) -> Option<Result<T, Box<dyn Error>>>
    where
        T: mime::AllowedMimeTypes,
    {
        None
    }

    fn read_primary_raw(
        &self,
        _allowed: Vec<String>,
    ) -> Option<Result<(Vec<u8>, String), Box<dyn Error>>> {
        None
    }

    fn read_raw(
        &self,
        _allowed: Vec<String>,
    ) -> Option<Result<(Vec<u8>, String), Box<dyn Error>>> {
        None
    }

    fn write_primary_data<T: Send + Sync + 'static>(
        &mut self,
        _contents: ClipboardStoreData<T>,
    ) -> Option<Result<(), Box<dyn Error>>>
    where
        T: mime::AsMimeTypes,
    {
        None
    }
}
