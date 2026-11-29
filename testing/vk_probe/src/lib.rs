// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! W0a: can this device's Vulkan do what the wgpu port needs?
//! (`documentation/w0_w3a_wgpu_backend.md` §7.)
//!
//! Three questions, one test each, on whatever device the Vulkan loader
//! enumerates -- nothing here names a driver:
//!
//! 1. Does the device have the Fuchsia extensions the port uses?
//! 2. Can it render into a sysmem-allocated image imported through
//!    `VK_FUCHSIA_buffer_collection`, with a format sysmem negotiated? (Read
//!    back and checked, so a no-op driver cannot pass.)
//! 3. Can a queue submission signal a `zx::Event` through
//!    `VK_FUCHSIA_external_semaphore`? (Flatland's acquire fence, §4.5.)
//!
//! Every test logs what it found, so a failing leg still reports the device.

use ash::vk;
use fidl::endpoints::{ClientEnd, Proxy, create_endpoints};
use fidl_fuchsia_sysmem2 as fsysmem2;
use fuchsia_component::client::connect_to_protocol;
use std::ffi::CStr;

/// The device extensions the port enables (§4.4, §4.5).
const REQUIRED_DEVICE_EXTENSIONS: [&CStr; 6] = [
    vk::KHR_EXTERNAL_MEMORY_NAME,
    vk::FUCHSIA_EXTERNAL_MEMORY_NAME,
    vk::FUCHSIA_BUFFER_COLLECTION_NAME,
    vk::KHR_EXTERNAL_SEMAPHORE_NAME,
    vk::FUCHSIA_EXTERNAL_SEMAPHORE_NAME,
    vk::EXT_QUEUE_FAMILY_FOREIGN_NAME,
];

/// Format candidates in preference order (§4.4): C0's B8G8R8A8 first.
const FORMATS: [vk::Format; 2] = [vk::Format::B8G8R8A8_UNORM, vk::Format::R8G8B8A8_UNORM];

const IMAGE_COUNT: u32 = 3;
const WIDTH: u32 = 64;
const HEIGHT: u32 = 64;

/// Camellia's accent-ish test colour, chosen so every channel differs (a
/// swapped R/B shows up in the read-back).
const CLEAR_RGBA: [u8; 4] = [0x30, 0x80, 0xD0, 0xFF];

struct Gpu {
    _entry: ash::Entry,
    instance: ash::Instance,
    physical: vk::PhysicalDevice,
    device: ash::Device,
    queue: vk::Queue,
    queue_family: u32,
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

fn cstrs(props: &[vk::ExtensionProperties]) -> Vec<String> {
    props
        .iter()
        .map(|p| p.extension_name_as_c_str().unwrap_or(c"?").to_string_lossy().into_owned())
        .collect()
}

/// The first physical device with a graphics queue; logs every device seen.
fn instance_and_device(extensions: &[&CStr]) -> Result<Gpu, String> {
    let entry = ash::Entry::linked();
    let app_info = vk::ApplicationInfo::default()
        .application_name(c"camellia vk_probe")
        .api_version(vk::API_VERSION_1_1);
    let instance_exts = [
        vk::KHR_EXTERNAL_MEMORY_CAPABILITIES_NAME.as_ptr(),
        vk::KHR_EXTERNAL_SEMAPHORE_CAPABILITIES_NAME.as_ptr(),
    ];
    let instance = unsafe {
        entry.create_instance(
            &vk::InstanceCreateInfo::default()
                .application_info(&app_info)
                .enabled_extension_names(&instance_exts),
            None,
        )
    }
    .map_err(|e| format!("vkCreateInstance: {e:?}"))?;

    let physicals = unsafe { instance.enumerate_physical_devices() }
        .map_err(|e| format!("vkEnumeratePhysicalDevices: {e:?}"))?;
    log::info!("vk_probe: {} physical device(s)", physicals.len());

    let mut chosen = None;
    for &physical in &physicals {
        let props = unsafe { instance.get_physical_device_properties(physical) };
        let name = props.device_name_as_c_str().unwrap_or(c"?").to_string_lossy().into_owned();
        log::info!(
            "vk_probe: device '{name}' type {} api {}.{}.{} driver_version {:#x} \
             vendor {:#06x} device {:#06x}",
            props.device_type.as_raw(),
            vk::api_version_major(props.api_version),
            vk::api_version_minor(props.api_version),
            vk::api_version_patch(props.api_version),
            props.driver_version,
            props.vendor_id,
            props.device_id,
        );
        let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
        let graphics = families
            .iter()
            .position(|f| f.queue_count > 0 && f.queue_flags.contains(vk::QueueFlags::GRAPHICS));
        if chosen.is_none() {
            if let Some(family) = graphics {
                chosen = Some((physical, family as u32));
            }
        }
    }
    let (physical, queue_family) =
        chosen.ok_or_else(|| "no physical device with a graphics queue".to_string())?;

    let available = unsafe { instance.enumerate_device_extension_properties(physical) }
        .map_err(|e| format!("vkEnumerateDeviceExtensionProperties: {e:?}"))?;
    let available = cstrs(&available);
    log::info!("vk_probe: device extensions: {}", available.join(" "));
    let missing: Vec<String> = extensions
        .iter()
        .map(|e| e.to_string_lossy().into_owned())
        .filter(|e| !available.contains(e))
        .collect();
    if !missing.is_empty() {
        return Err(format!("missing device extensions: {}", missing.join(", ")));
    }

    let priorities = [1.0_f32];
    let queue_infos = [vk::DeviceQueueCreateInfo::default()
        .queue_family_index(queue_family)
        .queue_priorities(&priorities)];
    let ext_ptrs: Vec<_> = extensions.iter().map(|e| e.as_ptr()).collect();
    let device = unsafe {
        instance.create_device(
            physical,
            &vk::DeviceCreateInfo::default()
                .queue_create_infos(&queue_infos)
                .enabled_extension_names(&ext_ptrs),
            None,
        )
    }
    .map_err(|e| format!("vkCreateDevice: {e:?}"))?;
    let queue = unsafe { device.get_device_queue(queue_family, 0) };
    Ok(Gpu { _entry: entry, instance, physical, device, queue, queue_family })
}

fn subresource() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1)
}

/// One-shot command buffer: record with `f`, submit (optionally signalling
/// `signal`), wait on a fence.
fn submit_once(
    gpu: &Gpu,
    signal: Option<vk::Semaphore>,
    f: impl FnOnce(vk::CommandBuffer),
) -> Result<(), String> {
    let d = &gpu.device;
    unsafe {
        let pool = d
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(gpu.queue_family),
                None,
            )
            .map_err(|e| format!("vkCreateCommandPool: {e:?}"))?;
        let cb = d
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )
            .map_err(|e| format!("vkAllocateCommandBuffers: {e:?}"))?[0];
        d.begin_command_buffer(
            cb,
            &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
        )
        .map_err(|e| format!("vkBeginCommandBuffer: {e:?}"))?;
        f(cb);
        d.end_command_buffer(cb).map_err(|e| format!("vkEndCommandBuffer: {e:?}"))?;
        let fence = d
            .create_fence(&vk::FenceCreateInfo::default(), None)
            .map_err(|e| format!("vkCreateFence: {e:?}"))?;
        let cbs = [cb];
        let signals: Vec<vk::Semaphore> = signal.into_iter().collect();
        let submit = [vk::SubmitInfo::default().command_buffers(&cbs).signal_semaphores(&signals)];
        d.queue_submit(gpu.queue, &submit, fence).map_err(|e| format!("vkQueueSubmit: {e:?}"))?;
        let waited = d.wait_for_fences(&[fence], true, 10_000_000_000);
        d.destroy_fence(fence, None);
        d.destroy_command_pool(pool, None);
        waited.map_err(|e| format!("vkWaitForFences: {e:?}"))
    }
}

/// One sysmem collection of `IMAGE_COUNT` images, negotiated through
/// `VK_FUCHSIA_buffer_collection`, with image 0 created and bound (§4.4).
struct SysmemImage {
    collection: vk::BufferCollectionFUCHSIA,
    image: vk::Image,
    memory: vk::DeviceMemory,
    format: vk::Format,
}

impl SysmemImage {
    async fn import(instance: &ash::Instance, d: &ash::Device) -> SysmemImage {
        let bc = ash::fuchsia::buffer_collection::Device::new(instance, d);
        let bc = bc.fp();

        // sysmem2: one collection, Vulkan its only participant here (Flatland
        // joins through a duplicate in the real swapchain).
        let allocator = connect_to_protocol::<fsysmem2::AllocatorMarker>().expect("sysmem2");
        allocator
            .set_debug_client_info(&fsysmem2::AllocatorSetDebugClientInfoRequest {
                name: Some("camellia-vk-probe".into()),
                id: Some(fuchsia_runtime::process_self().koid().unwrap().raw_koid()),
                ..Default::default()
            })
            .unwrap();
        let (token, token_server) = create_endpoints::<fsysmem2::BufferCollectionTokenMarker>();
        allocator
            .allocate_shared_collection(fsysmem2::AllocatorAllocateSharedCollectionRequest {
                token_request: Some(token_server),
                ..Default::default()
            })
            .unwrap();
        // The driver binds the token on its own sysmem connection: sysmem must
        // have seen it first.
        let token = token.into_proxy();
        token.sync().await.expect("token sync");
        let token: ClientEnd<fsysmem2::BufferCollectionTokenMarker> =
            ClientEnd::new(token.into_channel().unwrap().into_zx_channel());

        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST;
        let image_info = |format| {
            vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(format)
                .extent(vk::Extent3D { width: WIDTH, height: HEIGHT, depth: 1 })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::OPTIMAL)
                .usage(usage)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .initial_layout(vk::ImageLayout::UNDEFINED)
        };
        let srgb = [vk::SysmemColorSpaceFUCHSIA::default()
            .color_space(fidl_fuchsia_images2::ColorSpace::Srgb.into_primitive())];
        let format_constraints: Vec<_> = FORMATS
            .iter()
            .map(|&f| {
                vk::ImageFormatConstraintsInfoFUCHSIA::default()
                    .image_create_info(image_info(f))
                    .required_format_features(
                        vk::FormatFeatureFlags::COLOR_ATTACHMENT
                            | vk::FormatFeatureFlags::TRANSFER_SRC
                            | vk::FormatFeatureFlags::TRANSFER_DST,
                    )
                    .color_spaces(&srgb)
            })
            .collect();
        let constraints = vk::ImageConstraintsInfoFUCHSIA::default()
            .format_constraints(&format_constraints)
            .buffer_collection_constraints(
                vk::BufferCollectionConstraintsInfoFUCHSIA::default()
                    .min_buffer_count(IMAGE_COUNT)
                    .max_buffer_count(IMAGE_COUNT),
            );

        let mut collection = vk::BufferCollectionFUCHSIA::null();
        let create = vk::BufferCollectionCreateInfoFUCHSIA::default()
            .collection_token(token.into_channel().into_raw());
        unsafe {
            (bc.create_buffer_collection_fuchsia)(
                d.handle(),
                &create,
                std::ptr::null(),
                &mut collection,
            )
            .result()
            .expect("vkCreateBufferCollectionFUCHSIA");
            (bc.set_buffer_collection_image_constraints_fuchsia)(
                d.handle(),
                collection,
                &constraints,
            )
            .result()
            .expect("vkSetBufferCollectionImageConstraintsFUCHSIA");
        }
        let mut props = vk::BufferCollectionPropertiesFUCHSIA::default();
        unsafe {
            (bc.get_buffer_collection_properties_fuchsia)(d.handle(), collection, &mut props)
                .result()
                .expect("vkGetBufferCollectionPropertiesFUCHSIA");
        }
        let chosen = FORMATS[props.create_info_index as usize];
        log::info!(
            "vk_probe: sysmem allocated {} buffer(s); format {} (constraint {}); \
             sysmem pixel format {:#x}; format features {:#x}; memory types {:#b}",
            props.buffer_count,
            chosen.as_raw(),
            props.create_info_index,
            props.sysmem_pixel_format,
            props.format_features.as_raw(),
            props.memory_type_bits,
        );
        assert_eq!(props.buffer_count, IMAGE_COUNT);

        // Image 0: import, clear, copy to a host-visible buffer, check.
        let mut image_ci =
            vk::BufferCollectionImageCreateInfoFUCHSIA::default().collection(collection).index(0);
        let image = unsafe { d.create_image(&image_info(chosen).push_next(&mut image_ci), None) }
            .expect("vkCreateImage");
        let reqs = unsafe { d.get_image_memory_requirements(image) };
        let type_bits = reqs.memory_type_bits & props.memory_type_bits;
        assert_ne!(type_bits, 0, "no memory type both the image and the collection accept");
        let mut import =
            vk::ImportMemoryBufferCollectionFUCHSIA::default().collection(collection).index(0);
        let memory = unsafe {
            d.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(reqs.size)
                    .memory_type_index(type_bits.trailing_zeros())
                    .push_next(&mut import),
                None,
            )
        }
        .expect("vkAllocateMemory (buffer collection import)");
        unsafe { d.bind_image_memory(image, memory, 0) }.expect("vkBindImageMemory");
        SysmemImage { collection, image, memory, format: chosen }
    }

    /// Frees the image (unless wgpu owns it now) and the collection.
    unsafe fn destroy(&self, instance: &ash::Instance, d: &ash::Device, image_too: bool) {
        let bc = ash::fuchsia::buffer_collection::Device::new(instance, d);
        unsafe {
            if image_too {
                d.destroy_image(self.image, None);
                d.free_memory(self.memory, None);
            }
            (bc.fp().destroy_buffer_collection_fuchsia)(
                d.handle(),
                self.collection,
                std::ptr::null(),
            );
        }
    }
}

#[fuchsia::test]
async fn device_has_the_fuchsia_extensions() {
    let gpu = instance_and_device(&REQUIRED_DEVICE_EXTENSIONS).unwrap_or_else(|e| panic!("{e}"));
    let props = unsafe { gpu.instance.get_physical_device_properties(gpu.physical) };
    for format in FORMATS {
        let fp =
            unsafe { gpu.instance.get_physical_device_format_properties(gpu.physical, format) };
        log::info!(
            "vk_probe: format {} optimal features {:#x}",
            format.as_raw(),
            fp.optimal_tiling_features.as_raw()
        );
    }
    log::info!("vk_probe: limits.maxImageDimension2D = {}", props.limits.max_image_dimension2_d);
}

/// §4.4: sysmem allocates, Vulkan imports, the GPU writes, we read it back.
#[fuchsia::test]
async fn renders_into_a_sysmem_image() {
    let gpu = instance_and_device(&REQUIRED_DEVICE_EXTENSIONS).unwrap_or_else(|e| panic!("{e}"));
    let d = &gpu.device;
    let sysmem = SysmemImage::import(&gpu.instance, d).await;
    let (image, chosen) = (sysmem.image, sysmem.format);

    let bytes = (WIDTH * HEIGHT * 4) as u64;
    let readback = unsafe {
        d.create_buffer(
            &vk::BufferCreateInfo::default().size(bytes).usage(vk::BufferUsageFlags::TRANSFER_DST),
            None,
        )
    }
    .expect("vkCreateBuffer");
    let breqs = unsafe { d.get_buffer_memory_requirements(readback) };
    let mem_props = unsafe { gpu.instance.get_physical_device_memory_properties(gpu.physical) };
    let host = (0..mem_props.memory_type_count)
        .find(|&i| {
            breqs.memory_type_bits & (1 << i) != 0
                && mem_props.memory_types[i as usize].property_flags.contains(
                    vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
                )
        })
        .expect("a host-visible coherent memory type");
    let bmem = unsafe {
        d.allocate_memory(
            &vk::MemoryAllocateInfo::default().allocation_size(breqs.size).memory_type_index(host),
            None,
        )
    }
    .expect("vkAllocateMemory (read-back)");
    unsafe { d.bind_buffer_memory(readback, bmem, 0) }.expect("vkBindBufferMemory");

    let [r, g, b, a] = CLEAR_RGBA.map(|c| c as f32 / 255.0);
    submit_once(&gpu, None, |cb| unsafe {
        // Owned by the foreign consumer (Flatland) between frames: acquire
        // from QUEUE_FAMILY_FOREIGN, as the platform's own example does.
        let to_dst = vk::ImageMemoryBarrier::default()
            .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
            .dst_queue_family_index(gpu.queue_family)
            .image(image)
            .subresource_range(subresource());
        d.cmd_pipeline_barrier(
            cb,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[to_dst],
        );
        d.cmd_clear_color_image(
            cb,
            image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &vk::ClearColorValue { float32: [r, g, b, a] },
            &[subresource()],
        );
        let to_src = vk::ImageMemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
            .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(subresource());
        d.cmd_pipeline_barrier(
            cb,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[to_src],
        );
        d.cmd_copy_image_to_buffer(
            cb,
            image,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            readback,
            &[vk::BufferImageCopy::default()
                .image_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .layer_count(1),
                )
                .image_extent(vk::Extent3D { width: WIDTH, height: HEIGHT, depth: 1 })],
        );
        // Hand back to the foreign consumer, as a real frame would.
        let release = vk::ImageMemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::TRANSFER_READ)
            .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
            .new_layout(vk::ImageLayout::GENERAL)
            .src_queue_family_index(gpu.queue_family)
            .dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
            .image(image)
            .subresource_range(subresource());
        d.cmd_pipeline_barrier(
            cb,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[release],
        );
    })
    .unwrap_or_else(|e| panic!("{e}"));

    let pixel = unsafe {
        let ptr = d.map_memory(bmem, 0, bytes, vk::MemoryMapFlags::empty()).expect("vkMapMemory")
            as *const u8;
        let first = std::slice::from_raw_parts(ptr, 4).to_vec();
        let last = std::slice::from_raw_parts(ptr.add(bytes as usize - 4), 4).to_vec();
        d.unmap_memory(bmem);
        assert_eq!(first, last, "image not uniformly cleared");
        first
    };
    let expected = match chosen {
        vk::Format::B8G8R8A8_UNORM => [CLEAR_RGBA[2], CLEAR_RGBA[1], CLEAR_RGBA[0], CLEAR_RGBA[3]],
        _ => CLEAR_RGBA,
    };
    log::info!(
        "vk_probe: read back {pixel:02x?}, expected {expected:02x?} (format {})",
        chosen.as_raw()
    );
    assert_eq!(pixel, expected);

    unsafe {
        d.destroy_buffer(readback, None);
        d.free_memory(bmem, None);
        sysmem.destroy(&gpu.instance, d, true);
    }
}

/// §4.5: a submit signals a semaphore imported from a `zx::Event`; the event,
/// which is what Flatland waits on, must become signalled.
#[fuchsia::test]
async fn submit_signals_a_zircon_event() {
    let gpu = instance_and_device(&REQUIRED_DEVICE_EXTENSIONS).unwrap_or_else(|e| panic!("{e}"));
    let d = &gpu.device;
    let ext = ash::fuchsia::external_semaphore::Device::new(&gpu.instance, d);

    let event = zx::Event::create();
    let dup = event.duplicate_handle(zx::Rights::SAME_RIGHTS).unwrap();
    let semaphore =
        unsafe { d.create_semaphore(&vk::SemaphoreCreateInfo::default(), None) }.unwrap();
    let import = vk::ImportSemaphoreZirconHandleInfoFUCHSIA::default()
        .semaphore(semaphore)
        .handle_type(vk::ExternalSemaphoreHandleTypeFlags::ZIRCON_EVENT_FUCHSIA)
        .zircon_handle(dup.into_raw());
    unsafe {
        (ext.fp().import_semaphore_zircon_handle_fuchsia)(d.handle(), &import)
            .result()
            .expect("vkImportSemaphoreZirconHandleFUCHSIA");
    }

    assert!(
        event
            .wait_one(zx::Signals::EVENT_SIGNALED, zx::MonotonicInstant::INFINITE_PAST)
            .to_result()
            .is_err(),
        "event signalled before the submit"
    );
    submit_once(&gpu, Some(semaphore), |_| {}).unwrap_or_else(|e| panic!("{e}"));
    let signalled = event
        .wait_one(
            zx::Signals::EVENT_SIGNALED,
            zx::MonotonicInstant::after(zx::Duration::from_seconds(5)),
        )
        .to_result();
    log::info!("vk_probe: external semaphore -> zx::Event: {signalled:?}");
    assert!(signalled.is_ok(), "the submit did not signal the zx::Event");
    unsafe { d.destroy_semaphore(semaphore, None) };
}

/// W0c: wgpu on this device. wgpu creates the instance (ash loads the
/// platform's `libvulkan.so`); the device gets the Fuchsia extensions through
/// wgpu-hal's `open_with_callback` (no fork, §4.2); a sysmem image is wrapped
/// with `create_texture_from_hal`; a WGSL triangle (naga -> SPIR-V) is drawn
/// over a clear and read back: a corner must be the clear colour, the centre
/// the triangle's.
#[fuchsia::test]
async fn wgpu_draws_into_a_sysmem_image() {
    use wgpu::hal::api::Vulkan;

    // iced_wgpu is the consumer this all exists for; reference it so the
    // probe also proves it builds for Fuchsia.
    let _ = iced_wgpu::Settings::default();

    // Never InstanceFlags::DEBUG (wgpu's default under debug_assertions, which
    // Fuchsia builds have): it makes naga emit `OpSource WGSL` (source language
    // 10), which FEMU's host SwiftShader rejects -- and the emulator aborts.
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        flags: wgpu::InstanceFlags::empty(),
        ..Default::default()
    });
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions::default())
        .await
        .unwrap_or_else(|e| panic!("no wgpu adapter: {e}"));
    let info = adapter.get_info();
    log::info!(
        "vk_probe: wgpu adapter '{}' driver '{}' ({}) type {:?}",
        info.name,
        info.driver,
        info.driver_info,
        info.device_type
    );

    let features = wgpu::Features::empty();
    let open = unsafe {
        let hal_adapter = adapter.as_hal::<Vulkan>().expect("a Vulkan adapter");
        hal_adapter
            .open_with_callback(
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
            .expect("open_with_callback")
    };
    let (device, queue) = unsafe {
        adapter.create_device_from_hal(
            open,
            &wgpu::DeviceDescriptor {
                required_features: features,
                required_limits: wgpu::Limits::downlevel_defaults(),
                ..Default::default()
            },
        )
    }
    .expect("create_device_from_hal");

    // The raw handles wgpu opened, for the Fuchsia extension calls.
    let (ash_instance, ash_device) = unsafe {
        let hal_device = device.as_hal::<Vulkan>().expect("a Vulkan device");
        (hal_device.shared_instance().raw_instance().clone(), hal_device.raw_device().clone())
    };
    let sysmem = SysmemImage::import(&ash_instance, &ash_device).await;
    let format = match sysmem.format {
        vk::Format::B8G8R8A8_UNORM => wgpu::TextureFormat::Bgra8Unorm,
        _ => wgpu::TextureFormat::Rgba8Unorm,
    };
    let size = wgpu::Extent3d { width: WIDTH, height: HEIGHT, depth_or_array_layers: 1 };

    // wgpu-hal does not own the image or its memory (External); the drop
    // callback frees them once wgpu is done.
    let (img, mem, dev) = (sysmem.image, sysmem.memory, ash_device.clone());
    let texture = unsafe {
        let hal_device = device.as_hal::<Vulkan>().unwrap();
        let hal_texture = hal_device.texture_from_raw(
            sysmem.image,
            &wgpu::hal::TextureDescriptor {
                label: Some("sysmem image 0"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUses::COLOR_TARGET | wgpu::TextureUses::COPY_SRC,
                memory_flags: wgpu::hal::MemoryFlags::empty(),
                view_formats: vec![],
            },
            Some(Box::new(move || {
                dev.destroy_image(img, None);
                dev.free_memory(mem, None);
            })),
            wgpu::hal::vulkan::TextureMemory::External,
        );
        drop(hal_device);
        device.create_texture_from_hal::<Vulkan>(
            hal_texture,
            &wgpu::TextureDescriptor {
                label: Some("sysmem image 0"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
        )
    };
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("triangle"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                let p = array(vec2(0.0, 0.8), vec2(-0.8, -0.8), vec2(0.8, -0.8));
                return vec4(p[i], 0.0, 1.0);
            }
            @fragment fn fs() -> @location(0) vec4<f32> {
                return vec4(1.0, 0.5, 0.0, 1.0);
            }
            "#
            .into(),
        ),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("triangle"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        multiview_mask: None,
        cache: None,
    });

    // 64 px * 4 B = 256 B rows: already COPY_BYTES_PER_ROW_ALIGNMENT.
    let bytes = (WIDTH * HEIGHT * 4) as u64;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read-back"),
        size: bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let [r, g, b, a] = CLEAR_RGBA.map(|c| c as f64 / 255.0);
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("triangle"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(WIDTH * 4),
                rows_per_image: Some(HEIGHT),
            },
        },
        size,
    );
    let submission = queue.submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("map_async"));
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .expect("device.poll");

    let px = |data: &[u8], x: u32, y: u32| {
        let o = ((y * WIDTH + x) * 4) as usize;
        let p = [data[o], data[o + 1], data[o + 2], data[o + 3]];
        match format {
            wgpu::TextureFormat::Bgra8Unorm => [p[2], p[1], p[0], p[3]],
            _ => p,
        }
    };
    let (corner, centre) = {
        let data = readback.slice(..).get_mapped_range();
        (px(&data, 0, 0), px(&data, WIDTH / 2, HEIGHT / 2))
    };
    readback.unmap();
    log::info!(
        "vk_probe: wgpu {format:?}: corner {corner:02x?} (clear {CLEAR_RGBA:02x?}), \
         centre {centre:02x?} (triangle [ff, 80, 00, ff])"
    );
    assert_eq!(corner, CLEAR_RGBA, "the clear did not land");
    // 0.5 -> 0x7f or 0x80 depending on the rounding.
    assert!(
        centre[0] == 0xff
            && (0x7f..=0x80).contains(&centre[1])
            && centre[2] == 0
            && centre[3] == 0xff,
        "the triangle did not land: {centre:02x?}"
    );

    drop(view);
    drop(texture);
    device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).ok();
    unsafe { sysmem.destroy(&ash_instance, &ash_device, false) };
}
