//! Display rendering results on windows.
// Camellia W0b: the X11/DRM device-id helpers are Linux desktop code, used
// only under `wayland_platform`; they are compiled out on Fuchsia.
#[cfg(not(target_os = "fuchsia"))]
pub mod compositor;
// Camellia W3: on Fuchsia the compositor renders into images the embedder
// shares with Flatland (window/fuchsia.rs); there is no wgpu Surface.
#[cfg(target_os = "fuchsia")]
#[path = "window/fuchsia.rs"]
pub mod compositor;
#[cfg(target_os = "fuchsia")]
pub use compositor as fuchsia;
#[cfg(wayland_platform)]
mod wayland;
#[cfg(all(unix, not(target_os = "macos"), not(target_os = "redox"), not(target_os = "fuchsia")))]
mod x11;

pub use compositor::Compositor;
#[cfg(not(target_os = "fuchsia"))]
pub use wgpu::Surface;
#[cfg(target_os = "fuchsia")]
pub use compositor::Surface;

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "redox"), not(target_os = "fuchsia")))]
use rustix::fs::{major, minor};
#[cfg(all(unix, not(target_os = "macos"), not(target_os = "redox"), not(target_os = "fuchsia")))]
use std::{fs::File, io::Read, path::PathBuf};

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "redox"), not(target_os = "fuchsia")))]
fn ids_from_dev(dev: u64) -> Option<(u16, u16)> {
    let path = PathBuf::from(format!(
        "/sys/dev/char/{}:{}/device",
        major(dev),
        minor(dev)
    ));
    let vendor = {
        let path = path.join("vendor");
        let mut file = File::open(&path).ok()?;
        let mut contents = String::new();
        let _ = file.read_to_string(&mut contents).ok()?;
        u16::from_str_radix(contents.trim().trim_start_matches("0x"), 16)
            .ok()?
    };
    let device = {
        let path = path.join("device");
        let mut file = File::open(&path).ok()?;
        let mut contents = String::new();
        let _ = file.read_to_string(&mut contents).ok()?;
        u16::from_str_radix(contents.trim().trim_start_matches("0x"), 16)
            .ok()?
    };

    Some((vendor, device))
}
