// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The process's one wgpu device, opened with the Fuchsia extensions the
//! swapchain needs (`documentation/w0_w3a_wgpu_backend.md` §4.3).
//!
//! Nothing here names a driver: whatever device the platform's Vulkan loader
//! enumerates first with a graphics queue and the extensions below is used.

use ash::vk;
use std::ffi::CStr;
use wgpu::hal::api::Vulkan;

/// The device extensions the swapchain uses (§4.4, §4.5). wgpu-hal enables
/// `VK_KHR_external_memory` and friends on its own for some drivers, not all;
/// asking twice is harmless.
pub const REQUIRED_DEVICE_EXTENSIONS: [&CStr; 6] = [
    vk::KHR_EXTERNAL_MEMORY_NAME,
    vk::FUCHSIA_EXTERNAL_MEMORY_NAME,
    vk::FUCHSIA_BUFFER_COLLECTION_NAME,
    vk::KHR_EXTERNAL_SEMAPHORE_NAME,
    vk::FUCHSIA_EXTERNAL_SEMAPHORE_NAME,
    vk::EXT_QUEUE_FAMILY_FOREIGN_NAME,
];

/// Why no context could be made. The message names what was found, so the
/// one log line a `cpu+gpu` app writes on falling back says why.
#[derive(Debug)]
pub struct ContextError(pub String);

impl std::fmt::Display for ContextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ContextError {}

/// What the device is, for logs and Inspect (`root/render/gpu`).
#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub name: String,
    pub driver: String,
    pub driver_info: String,
    pub device_type: wgpu::DeviceType,
    pub vendor: u32,
    pub device: u32,
}

/// The raw Vulkan handles wgpu opened, for the Fuchsia extension calls wgpu
/// does not make. Clones of wgpu's own function tables: wgpu still owns and
/// destroys the objects.
#[derive(Clone)]
pub struct RawVulkan {
    pub instance: ash::Instance,
    pub device: ash::Device,
    pub physical: vk::PhysicalDevice,
    pub queue_family: u32,
}

/// One per process; shared by every window's swapchain.
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub raw: RawVulkan,
    pub info: DeviceInfo,
    /// The format of every swapchain image (`vulkan_import::FORMATS`): the
    /// first the device can render to with optimal tiling.
    pub format: wgpu::TextureFormat,
    /// Serializes `add_signal_semaphore` + `queue.submit` in `sync.rs` so
    /// concurrent transfers cannot attach a semaphore to the wrong batch.
    pub(crate) submit_lock: std::sync::Mutex<()>,
}

/// W5: which Vulkan devices a context may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevicePolicy {
    /// Hardware GPUs only: a software rasteriser (SwiftShader on FEMU,
    /// lavapipe) is skipped, so a cpu+gpu app renders with tiny-skia, which is
    /// as fast on the CPU and does not go through the emulator's host
    /// renderer (which can abort FEMU on teardown, §13).
    HardwareOnly,
    /// Any device the loader enumerates (the gpu-only build; the GPU test
    /// fixtures, `CAMELLIA_GPU_ALLOW_SOFTWARE=1`).
    AnyDevice,
}

/// W5: what kind of device an adapter is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Hardware,
    /// A software rasteriser, and how it was recognised.
    Software(&'static str),
}

/// SwiftShader's PCI vendor id (Google); it reports it whatever device type
/// the driver in front of it claims (FEMU's goldfish says "virtual GPU").
const SWIFTSHADER_VENDOR: u32 = 0x1AE0;

/// W5: is this adapter a real GPU? A CPU device type is software by
/// definition (lavapipe, SwiftShader on its own); SwiftShader behind a
/// virtual-GPU driver is recognised by its vendor id or its name; a virtual
/// GPU that passes a host's real GPU through (gfxstream on a host GPU) is
/// hardware.
pub fn classify(
    device_type: wgpu::DeviceType,
    vendor: u32,
    name: &str,
    driver: &str,
) -> DeviceKind {
    let text = format!("{name} {driver}").to_lowercase();
    if device_type == wgpu::DeviceType::Cpu {
        DeviceKind::Software("its device type is CPU")
    } else if vendor == SWIFTSHADER_VENDOR {
        DeviceKind::Software("its vendor is SwiftShader (0x1ae0)")
    } else if ["swiftshader", "llvmpipe", "lavapipe", "softpipe"].iter().any(|s| text.contains(s)) {
        DeviceKind::Software("its name is a software rasteriser's")
    } else {
        DeviceKind::Hardware
    }
}

impl GpuContext {
    /// Opens a device with every device allowed (tests, the probe).
    pub async fn new() -> Result<GpuContext, ContextError> {
        Self::with_policy(DevicePolicy::AnyDevice, false).await
    }

    /// Opens the first device `policy` allows. Fails, never panics: whether
    /// a failure is fatal is the build's choice (`gpu` panics, `cpu+gpu`
    /// falls back; §4.3). Logs every adapter and what was decided about it.
    ///
    /// `validation` enables the Khronos validation layer (the package must
    /// carry it: `//src/lib/vulkan:vulkan_validation_layers`), which checks
    /// every Vulkan call -- wgpu's and this crate's own -- and reports through
    /// wgpu's log. Never `InstanceFlags::DEBUG`, which is a different thing
    /// (see below).
    pub async fn with_policy(
        policy: DevicePolicy,
        validation: bool,
    ) -> Result<GpuContext, ContextError> {
        // Never InstanceFlags::DEBUG (wgpu's default under debug_assertions,
        // which Fuchsia builds have): it makes naga emit `OpSource WGSL`
        // (source language 10), which FEMU's host SwiftShader rejects, and the
        // whole emulator aborts -- one GPU app would take FEMU down.
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            flags: if validation {
                wgpu::InstanceFlags::VALIDATION
            } else {
                wgpu::InstanceFlags::empty()
            },
            ..Default::default()
        });
        if validation {
            log::warn!("wgpu_fuchsia: Vulkan validation layer requested (a debugging build)");
        }
        let adapters = instance.enumerate_adapters(wgpu::Backends::VULKAN).await;
        if adapters.is_empty() {
            return Err(ContextError(
                "the Vulkan loader enumerated no device (is fuchsia.vulkan.loader.Loader \
                 routed, and is there an ICD for this board?)"
                    .into(),
            ));
        }
        let mut rejected = Vec::new();
        for adapter in adapters {
            let info = adapter.get_info();
            let kind = classify(info.device_type, info.vendor, &info.name, &info.driver);
            log::info!(
                "wgpu_fuchsia: adapter '{}' type {:?} vendor {:#06x} device {:#06x} driver '{}': {}",
                info.name,
                info.device_type,
                info.vendor,
                info.device,
                info.driver,
                match &kind {
                    DeviceKind::Hardware => "a hardware GPU".to_string(),
                    DeviceKind::Software(why) => format!("software rendering ({why})"),
                }
            );
            if let (DeviceKind::Software(why), DevicePolicy::HardwareOnly) = (&kind, policy) {
                rejected.push(format!("'{}' is software rendering ({why})", info.name));
                continue;
            }
            match open(&adapter) {
                Ok((device, queue, raw, format)) => {
                    let info = DeviceInfo {
                        name: info.name,
                        driver: info.driver,
                        driver_info: info.driver_info,
                        device_type: info.device_type,
                        vendor: info.vendor,
                        device: info.device,
                    };
                    // wgpu's default for an uncaptured error is to panic, which
                    // would end the whole app (`panic=abort`) on one bad call
                    // from any renderer; log it instead. A lost device ends
                    // rendering; the app's windows go the B27 way.
                    device.on_uncaptured_error(std::sync::Arc::new(|e| {
                        log::error!("wgpu_fuchsia: uncaptured GPU error: {e}");
                    }));
                    device.set_device_lost_callback(|reason, message| {
                        log::error!("wgpu_fuchsia: GPU device lost ({reason:?}): {message}");
                    });
                    log::info!(
                        "wgpu_fuchsia: device '{}' ({:?}), driver '{}' {}, format {format:?}",
                        info.name,
                        info.device_type,
                        info.driver,
                        info.driver_info
                    );
                    return Ok(GpuContext {
                        instance,
                        adapter,
                        device,
                        queue,
                        raw,
                        info,
                        format,
                        submit_lock: std::sync::Mutex::new(()),
                    });
                }
                Err(why) => rejected.push(format!("'{}': {why}", info.name)),
            }
        }
        Err(ContextError(format!("no usable Vulkan device: {}", rejected.join("; "))))
    }

    /// W5: whether the opened device is a real GPU.
    pub fn kind(&self) -> DeviceKind {
        classify(self.info.device_type, self.info.vendor, &self.info.name, &self.info.driver)
    }
}

/// Opens `adapter` with the Fuchsia extensions, or says why not.
fn open(
    adapter: &wgpu::Adapter,
) -> Result<(wgpu::Device, wgpu::Queue, RawVulkan, wgpu::TextureFormat), String> {
    // Safety: the hal adapter is used only within this call, while `adapter`
    // lives.
    let hal_adapter = unsafe { adapter.as_hal::<Vulkan>() }.ok_or("not a Vulkan adapter")?;
    let instance = hal_adapter.shared_instance().raw_instance();
    let physical = hal_adapter.raw_physical_device();
    let available = unsafe { instance.enumerate_device_extension_properties(physical) }
        .map_err(|e| format!("vkEnumerateDeviceExtensionProperties: {}", e.as_raw()))?;
    let missing: Vec<String> = REQUIRED_DEVICE_EXTENSIONS
        .iter()
        .filter(|want| !available.iter().any(|p| p.extension_name_as_c_str() == Ok(**want)))
        .map(|e| e.to_string_lossy().into_owned())
        .collect();
    if !missing.is_empty() {
        return Err(format!("missing device extensions {}", missing.join(", ")));
    }
    let format = crate::vulkan_import::FORMATS
        .iter()
        .find(|(vk_format, _)| {
            let props =
                unsafe { instance.get_physical_device_format_properties(physical, *vk_format) };
            props.optimal_tiling_features.contains(
                vk::FormatFeatureFlags::COLOR_ATTACHMENT | vk::FormatFeatureFlags::TRANSFER_SRC,
            )
        })
        .map(|(_, f)| *f)
        .ok_or("no swapchain format the device can render to")?;

    let features = wgpu::Features::empty();
    let open = unsafe {
        hal_adapter.open_with_callback(
            features,
            &wgpu::MemoryHints::default(),
            Some(Box::new(|args| {
                for ext in REQUIRED_DEVICE_EXTENSIONS {
                    if !args.extensions.contains(&ext) {
                        args.extensions.push(ext);
                    }
                }
            })),
        )
    }
    .map_err(|e| format!("open_with_callback: {e}"))?;
    drop(hal_adapter);

    let (device, queue) = unsafe {
        adapter.create_device_from_hal(
            open,
            &wgpu::DeviceDescriptor {
                label: Some("camellia"),
                required_features: features,
                // What the adapter has, so iced gets the device's real
                // texture size limit (4K windows on the NUC).
                required_limits: adapter.limits(),
                ..Default::default()
            },
        )
    }
    .map_err(|e| format!("create_device_from_hal: {e}"))?;

    let raw = {
        let hal_device = unsafe { device.as_hal::<Vulkan>() }.ok_or("not a Vulkan device")?;
        RawVulkan {
            instance: hal_device.shared_instance().raw_instance().clone(),
            device: hal_device.raw_device().clone(),
            physical: hal_device.raw_physical_device(),
            queue_family: hal_device.queue_family_index(),
        }
    };
    Ok((device, queue, raw, format))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::DeviceType;

    #[test]
    fn femu_swiftshader_is_software_whatever_type_it_claims() {
        // What FEMU's goldfish ICD reports (W3: "VirtualGpu").
        let femu = classify(
            DeviceType::VirtualGpu,
            0x1AE0,
            "SwiftShader Device (Subzero)",
            "SwiftShader driver",
        );
        assert!(matches!(femu, DeviceKind::Software(_)));
        assert!(matches!(
            classify(DeviceType::Cpu, 0x1AE0, "SwiftShader Device (Subzero)", ""),
            DeviceKind::Software(_)
        ));
    }

    #[test]
    fn lavapipe_is_software() {
        // Mesa's lavapipe: a CPU device, vendor VK_VENDOR_ID_MESA.
        assert!(matches!(
            classify(DeviceType::Cpu, 0x10005, "llvmpipe (LLVM 17.0.0, 256 bits)", "llvmpipe"),
            DeviceKind::Software(_)
        ));
        // Even if a driver mislabelled its type, the name gives it away.
        assert!(matches!(
            classify(DeviceType::IntegratedGpu, 0x10005, "llvmpipe", ""),
            DeviceKind::Software(_)
        ));
    }

    #[test]
    fn real_gpus_are_hardware() {
        // Intel Iris Xe (the NUC11), Arm Mali (VIM3), a passed-through host GPU.
        assert_eq!(
            classify(
                DeviceType::IntegratedGpu,
                0x8086,
                "Intel(R) Xe Graphics (TGL GT2)",
                "Intel open-source Mesa driver"
            ),
            DeviceKind::Hardware
        );
        assert_eq!(
            classify(DeviceType::IntegratedGpu, 0x13B5, "Mali-G52", "Mali"),
            DeviceKind::Hardware
        );
        assert_eq!(
            classify(DeviceType::VirtualGpu, 0x10DE, "virtio-gpu (NVIDIA host)", ""),
            DeviceKind::Hardware
        );
        assert_eq!(
            classify(DeviceType::DiscreteGpu, 0x1002, "AMD Radeon", "radv"),
            DeviceKind::Hardware
        );
    }
}
