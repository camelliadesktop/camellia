// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Turns a sysmem token into wgpu textures (§4.4 steps 3-5), the sequence
//! Flutter's `vulkan_surface.cc` uses, on sysmem2:
//! `vkCreateBufferCollectionFUCHSIA` -> image constraints -> properties ->
//! per index `vkCreateImage` + imported `vkAllocateMemory` ->
//! `texture_from_raw(External)` -> `create_texture_from_hal`.

use crate::context::GpuContext;
use anyhow::{Context as _, anyhow};
use ash::vk;
use fidl::endpoints::ClientEnd;
use fidl_fuchsia_sysmem2 as fsysmem2;
use wgpu::hal::api::Vulkan;

/// The formats a swapchain can have, in the order a context prefers them:
/// `R8G8B8A8` first (Flutter's only choice on Fuchsia, so the one every
/// Fuchsia driver and Flatland are known to agree on; FEMU's goldfish picks
/// it too), then `B8G8R8A8` (C0's CPU-path format). A context fixes one at
/// start, because iced's pipelines are built for one format; every swapchain
/// then asks sysmem for exactly that.
pub const FORMATS: [(vk::Format, wgpu::TextureFormat); 2] = [
    (vk::Format::R8G8B8A8_UNORM, wgpu::TextureFormat::Rgba8Unorm),
    (vk::Format::B8G8R8A8_UNORM, wgpu::TextureFormat::Bgra8Unorm),
];

/// The Vulkan format of a swapchain format.
pub fn vk_format(format: wgpu::TextureFormat) -> Option<vk::Format> {
    FORMATS.iter().find(|(_, f)| *f == format).map(|(v, _)| *v)
}

/// The memory type to import into: the first both the image and the
/// collection accept, device-local preferred.
pub fn memory_type(allowed: u32, device_local: impl Fn(u32) -> bool) -> Option<u32> {
    let candidates = (0..32).filter(|i| allowed & (1 << i) != 0);
    candidates.clone().find(|&i| device_local(i)).or_else(|| candidates.min())
}

/// Vulkan usage of every image. wgpu is told only `RENDER_ATTACHMENT` (see
/// `swapchain.rs`: it pins the layout wgpu believes the image is in);
/// `TRANSFER_SRC` is for read-back by tests and screenshots outside wgpu.
const VK_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | vk::ImageUsageFlags::TRANSFER_SRC.as_raw(),
);

/// One imported image.
pub struct Image {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub raw: vk::Image,
    /// M1: the bytes of the collection's buffer this image is bound to
    /// (`vkGetImageMemoryRequirements`, the size imported), for the
    /// runtime's per-window `buffer_bytes`.
    pub bytes: u64,
}

/// The collection and its images. Dropping it frees them, once wgpu is done.
pub struct ImportedCollection {
    pub images: Vec<Image>,
    pub format: wgpu::TextureFormat,
    pub width: u32,
    pub height: u32,
    collection: vk::BufferCollectionFUCHSIA,
    raw: crate::context::RawVulkan,
    device: wgpu::Device,
}

fn image_info(format: vk::Format, width: u32, height: u32) -> vk::ImageCreateInfo<'static> {
    vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(vk::Extent3D { width, height, depth: 1 })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(VK_USAGE)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED)
}

impl ImportedCollection {
    /// Sets Vulkan's constraints on the collection behind `token`, waits for
    /// sysmem to allocate (with every other participant's constraints) and
    /// imports `count` images of `width` x `height`.
    ///
    /// Blocks the calling thread in `vkGetBufferCollectionPropertiesFUCHSIA`
    /// until sysmem has allocated: call it after every other participant
    /// (Flatland) has been registered, which `sysmem::shared_collection`
    /// does.
    pub fn new(
        ctx: &GpuContext,
        token: ClientEnd<fsysmem2::BufferCollectionTokenMarker>,
        width: u32,
        height: u32,
        count: u32,
        format: wgpu::TextureFormat,
    ) -> Result<ImportedCollection, anyhow::Error> {
        if width == 0 || height == 0 || count == 0 {
            return Err(anyhow!(
                "invalid swapchain dimensions {width}x{height} (count={count}); must be non-zero"
            ));
        }
        let vk_format =
            vk_format(format).ok_or_else(|| anyhow!("{format:?} is not a swapchain format"))?;
        let raw = ctx.raw.clone();
        let d = &raw.device;
        let bc = ash::fuchsia::buffer_collection::Device::new(&raw.instance, d);
        let bc = bc.fp();

        let mut collection = vk::BufferCollectionFUCHSIA::null();
        let token_channel = token.into_channel();
        let create = vk::BufferCollectionCreateInfoFUCHSIA::default()
            .collection_token(token_channel.raw_handle());
        unsafe {
            (bc.create_buffer_collection_fuchsia)(
                d.handle(),
                &create,
                std::ptr::null(),
                &mut collection,
            )
            .result()
            .map_err(|e| anyhow!("vkCreateBufferCollectionFUCHSIA: {}", e.as_raw()))?;
        }
        // Per VK_FUCHSIA_buffer_collection, Vulkan takes ownership of the
        // token handle only on VK_SUCCESS; on error `token_channel` drops and
        // closes it so Flatland's side of the collection does not hang.
        let _ = token_channel.into_raw();
        // From here on the collection is ours to destroy, whatever fails.
        let mut this = ImportedCollection {
            images: Vec::with_capacity(count as usize),
            format,
            width,
            height,
            collection,
            raw: raw.clone(),
            device: ctx.device.clone(),
        };

        let srgb = [vk::SysmemColorSpaceFUCHSIA::default()
            .color_space(fidl_fuchsia_images2::ColorSpace::Srgb.into_primitive())];
        let format_constraints = [vk::ImageFormatConstraintsInfoFUCHSIA::default()
            .image_create_info(image_info(vk_format, width, height))
            .required_format_features(
                vk::FormatFeatureFlags::COLOR_ATTACHMENT | vk::FormatFeatureFlags::TRANSFER_SRC,
            )
            .color_spaces(&srgb)];
        let constraints = vk::ImageConstraintsInfoFUCHSIA::default()
            .format_constraints(&format_constraints)
            .buffer_collection_constraints(
                vk::BufferCollectionConstraintsInfoFUCHSIA::default().min_buffer_count(count),
            );
        let mut props = vk::BufferCollectionPropertiesFUCHSIA::default();
        unsafe {
            (bc.set_buffer_collection_image_constraints_fuchsia)(
                d.handle(),
                collection,
                &constraints,
            )
            .result()
            .map_err(|e| anyhow!("vkSetBufferCollectionImageConstraintsFUCHSIA: {}", e.as_raw()))?;
            (bc.get_buffer_collection_properties_fuchsia)(d.handle(), collection, &mut props)
                .result()
                .map_err(|e| anyhow!("vkGetBufferCollectionPropertiesFUCHSIA: {}", e.as_raw()))?;
        }
        log::info!(
            "wgpu_fuchsia: {width}x{height}, {} image(s) of {format:?} (sysmem pixel format {:#x})",
            props.buffer_count,
            props.sysmem_pixel_format,
        );
        if props.buffer_count < count {
            return Err(anyhow!("sysmem allocated {} image(s), {count} asked", props.buffer_count));
        }

        let mem_props = unsafe { raw.instance.get_physical_device_memory_properties(raw.physical) };
        for index in 0..count {
            let image = this
                .import(&mem_props, props.memory_type_bits, vk_format, format, index)
                .with_context(|| format!("image {index}"))?;
            this.images.push(image);
        }
        Ok(this)
    }

    fn import(
        &self,
        mem_props: &vk::PhysicalDeviceMemoryProperties,
        collection_types: u32,
        vk_format: vk::Format,
        format: wgpu::TextureFormat,
        index: u32,
    ) -> Result<Image, anyhow::Error> {
        let d = &self.raw.device;
        let mut image_ci = vk::BufferCollectionImageCreateInfoFUCHSIA::default()
            .collection(self.collection)
            .index(index);
        let image = unsafe {
            d.create_image(
                &image_info(vk_format, self.width, self.height).push_next(&mut image_ci),
                None,
            )
        }
        .map_err(|e| anyhow!("vkCreateImage: {}", e.as_raw()))?;
        let reqs = unsafe { d.get_image_memory_requirements(image) };
        let Some(type_index) = memory_type(reqs.memory_type_bits & collection_types, |i| {
            mem_props.memory_types[i as usize]
                .property_flags
                .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
        }) else {
            unsafe { d.destroy_image(image, None) };
            return Err(anyhow!("no memory type both the image and the collection accept"));
        };
        let mut import = vk::ImportMemoryBufferCollectionFUCHSIA::default()
            .collection(self.collection)
            .index(index);
        let memory = match unsafe {
            d.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(reqs.size)
                    .memory_type_index(type_index)
                    .push_next(&mut import),
                None,
            )
        } {
            Ok(m) => m,
            Err(e) => {
                unsafe { d.destroy_image(image, None) };
                return Err(anyhow!("vkAllocateMemory (collection import): {}", e.as_raw()));
            }
        };
        if let Err(e) = unsafe { d.bind_image_memory(image, memory, 0) } {
            unsafe {
                d.destroy_image(image, None);
                d.free_memory(memory, None);
            }
            return Err(anyhow!("vkBindImageMemory: {}", e.as_raw()));
        }

        let size =
            wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 };
        let label = format!("camellia swapchain image {index}");
        // wgpu-hal does not own the image or its memory (External); the drop
        // callback frees them once wgpu has finished with the texture.
        let dev = d.clone();
        let texture = unsafe {
            let hal_device =
                self.device.as_hal::<Vulkan>().ok_or_else(|| anyhow!("not a Vulkan device"))?;
            let hal_texture = hal_device.texture_from_raw(
                image,
                &wgpu::hal::TextureDescriptor {
                    label: Some(&label),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUses::COLOR_TARGET,
                    memory_flags: wgpu::hal::MemoryFlags::empty(),
                    view_formats: vec![],
                },
                Some(Box::new(move || {
                    dev.destroy_image(image, None);
                    dev.free_memory(memory, None);
                })),
                wgpu::hal::vulkan::TextureMemory::External,
            );
            drop(hal_device);
            self.device.create_texture_from_hal::<Vulkan>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some(&label),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                },
            )
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Ok(Image { texture, view, raw: image, bytes: reqs.size })
    }
}

impl Drop for ImportedCollection {
    fn drop(&mut self) {
        // Idle first. wgpu frees a texture (through its drop callback) once
        // no submission *it tracks* uses it, but the ownership transfers in
        // `sync.rs` reach the raw images from raw-only encoders wgpu does not
        // track: dropping the textures first could free an image under an
        // in-flight transfer.
        let _ = self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        self.images.clear();
        // And again, for whatever the textures' last tracked use was.
        let _ = self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        let bc = ash::fuchsia::buffer_collection::Device::new(&self.raw.instance, &self.raw.device);
        unsafe {
            (bc.fp().destroy_buffer_collection_fuchsia)(
                self.raw.device.handle(),
                self.collection,
                std::ptr::null(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swapchain_formats_map_to_vulkan() {
        assert_eq!(FORMATS[0].1, wgpu::TextureFormat::Rgba8Unorm, "Flutter's format first");
        assert_eq!(vk_format(wgpu::TextureFormat::Rgba8Unorm), Some(vk::Format::R8G8B8A8_UNORM));
        assert_eq!(vk_format(wgpu::TextureFormat::Bgra8Unorm), Some(vk::Format::B8G8R8A8_UNORM));
        assert_eq!(vk_format(wgpu::TextureFormat::Rgba8UnormSrgb), None);
    }

    #[test]
    fn device_local_memory_is_preferred() {
        // Types 1 and 3 allowed; 3 is device-local.
        assert_eq!(memory_type(0b1010, |i| i == 3), Some(3));
        // None device-local: the lowest allowed.
        assert_eq!(memory_type(0b1010, |_| false), Some(1));
        assert_eq!(memory_type(0, |_| true), None);
    }
}
