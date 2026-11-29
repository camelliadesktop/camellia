// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! W2 on a real Vulkan device (`documentation/w0_w3a_wgpu_backend.md` §8):
//! the swapchain with no compositor, this test playing Flatland's part.
//!
//! - frames cycle through every image and come back after a release;
//! - the acquire fence a submit returns becomes signalled;
//! - a foreign consumer reads exactly what wgpu rendered, the first time an
//!   image is used and again after it went to the consumer and came back
//!   (the release and acquire ownership transfers, §4.5).

use ash::vk;
use std::sync::Arc;
use wgpu::hal::api::Vulkan;
use wgpu_fuchsia::{AcquireError, GpuContext, GpuSwapchain, SwapchainConfig, SyncMode};

const W: u32 = 64;
const H: u32 = 64;

async fn context() -> Arc<GpuContext> {
    Arc::new(GpuContext::new().await.unwrap_or_else(|e| panic!("{e}")))
}

async fn swapchain(ctx: &Arc<GpuContext>, sync: SyncMode) -> GpuSwapchain {
    GpuSwapchain::new(
        ctx.clone(),
        SwapchainConfig { width: W, height: H, sync, flatland: None, name: "wgpu-fuchsia-test" },
    )
    .await
    .unwrap_or_else(|e| panic!("swapchain: {e:#}"))
}

/// What iced does with a frame: one render pass into its view, submitted.
fn clear(ctx: &GpuContext, view: &wgpu::TextureView, rgba: [u8; 4]) {
    let [r, g, b, a] = rgba.map(|c| c as f64 / 255.0);
    let mut encoder = ctx.device.create_command_encoder(&Default::default());
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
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
    }));
    ctx.queue.submit([encoder.finish()]);
}

/// Flatland's part: take `image` from the foreign family (layout `GENERAL`),
/// copy its first and last pixel out, and give it back as it was. Raw Vulkan
/// on wgpu's queue, with wgpu idle (the test is single-threaded and
/// `CpuWait` has waited).
fn read_as_foreign_consumer(ctx: &GpuContext, image: vk::Image) -> ([u8; 4], [u8; 4]) {
    let d = &ctx.raw.device;
    let queue = unsafe { ctx.device.as_hal::<Vulkan>().unwrap().raw_queue() };
    let family = ctx.raw.queue_family;
    let bytes = (W * H * 4) as u64;
    let range = vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1);
    unsafe {
        let buffer = d
            .create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(bytes)
                    .usage(vk::BufferUsageFlags::TRANSFER_DST),
                None,
            )
            .unwrap();
        let reqs = d.get_buffer_memory_requirements(buffer);
        let props = ctx.raw.instance.get_physical_device_memory_properties(ctx.raw.physical);
        let host = (0..props.memory_type_count)
            .find(|&i| {
                reqs.memory_type_bits & (1 << i) != 0
                    && props.memory_types[i as usize].property_flags.contains(
                        vk::MemoryPropertyFlags::HOST_VISIBLE
                            | vk::MemoryPropertyFlags::HOST_COHERENT,
                    )
            })
            .expect("host-visible memory");
        let memory = d
            .allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(reqs.size)
                    .memory_type_index(host),
                None,
            )
            .unwrap();
        d.bind_buffer_memory(buffer, memory, 0).unwrap();

        let pool = d
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(family),
                None,
            )
            .unwrap();
        let cb = d
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )
            .unwrap()[0];
        d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default()).unwrap();
        let take = vk::ImageMemoryBarrier::default()
            .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
            .old_layout(vk::ImageLayout::GENERAL)
            .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
            .dst_queue_family_index(family)
            .image(image)
            .subresource_range(range);
        d.cmd_pipeline_barrier(
            cb,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[take],
        );
        d.cmd_copy_image_to_buffer(
            cb,
            image,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            buffer,
            &[vk::BufferImageCopy::default()
                .image_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .layer_count(1),
                )
                .image_extent(vk::Extent3D { width: W, height: H, depth: 1 })],
        );
        let give_back = vk::ImageMemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::TRANSFER_READ)
            .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
            .new_layout(vk::ImageLayout::GENERAL)
            .src_queue_family_index(family)
            .dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
            .image(image)
            .subresource_range(range);
        d.cmd_pipeline_barrier(
            cb,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[give_back],
        );
        d.end_command_buffer(cb).unwrap();
        let fence = d.create_fence(&vk::FenceCreateInfo::default(), None).unwrap();
        let cbs = [cb];
        d.queue_submit(queue, &[vk::SubmitInfo::default().command_buffers(&cbs)], fence).unwrap();
        d.wait_for_fences(&[fence], true, 10_000_000_000).expect("read-back fence");

        let ptr = d.map_memory(memory, 0, bytes, vk::MemoryMapFlags::empty()).unwrap() as *const u8;
        let px = |o: usize| [*ptr.add(o), *ptr.add(o + 1), *ptr.add(o + 2), *ptr.add(o + 3)];
        let pixels = (px(0), px(bytes as usize - 4));
        d.unmap_memory(memory);
        d.destroy_fence(fence, None);
        d.destroy_command_pool(pool, None);
        d.destroy_buffer(buffer, None);
        d.free_memory(memory, None);
        pixels
    }
}

/// RGBA as the image stores it.
fn stored(format: wgpu::TextureFormat, [r, g, b, a]: [u8; 4]) -> [u8; 4] {
    match format {
        wgpu::TextureFormat::Bgra8Unorm => [b, g, r, a],
        _ => [r, g, b, a],
    }
}

#[fuchsia::test]
async fn frames_cycle_through_every_image() {
    let ctx = context().await;
    let sc = swapchain(&ctx, SyncMode::CpuWait).await;
    assert_eq!(sc.image_count(), 3);
    assert!(matches!(sc.acquire(W + 1, H), Err(AcquireError::Outdated)));

    let mut seen = vec![];
    for _ in 0..6 {
        let frame = sc.acquire(W, H).expect("acquire");
        seen.push(frame.index);
        clear(&ctx, &frame.view, [0, 0, 0, 255]);
        let s = sc.submit(frame).expect("submit");
        assert!(s.acquire_fence.is_none(), "CpuWait presents with no fence");
        assert!(s.cpu_wait.is_some());
        sc.presented(s.index).unwrap();
        sc.released(s.index).unwrap();
    }
    assert_eq!(seen, [0, 1, 2, 0, 1, 2]);

    // Three frames in flight and none released: the fourth must wait.
    let mut held = vec![];
    for _ in 0..3 {
        let frame = sc.acquire(W, H).unwrap();
        clear(&ctx, &frame.view, [0, 0, 0, 255]);
        let s = sc.submit(frame).unwrap();
        sc.presented(s.index).unwrap();
        held.push(s.index);
    }
    assert!(matches!(sc.acquire(W, H), Err(AcquireError::NoFreeImage)));
    sc.released(held[0]).unwrap();
    assert_eq!(sc.acquire(W, H).unwrap().index, held[0]);
}

#[fuchsia::test]
async fn the_acquire_fence_fires() {
    let ctx = context().await;
    let sc = swapchain(&ctx, SyncMode::Semaphore).await;
    for round in 0..4 {
        let frame = sc.acquire(W, H).expect("acquire");
        clear(&ctx, &frame.view, [round * 40, 0, 0, 255]);
        let s = sc.submit(frame).expect("submit");
        assert!(s.cpu_wait.is_none(), "Semaphore mode never waits on the CPU");
        let event = s.acquire_fence.expect("an acquire fence");
        let signalled = event
            .wait_one(
                zx::Signals::EVENT_SIGNALED,
                zx::MonotonicInstant::after(zx::Duration::from_seconds(5)),
            )
            .to_result();
        assert!(signalled.is_ok(), "frame {round}: the acquire fence never fired");
        sc.presented(s.index).unwrap();
        sc.released(s.index).unwrap();
    }
}

#[fuchsia::test]
async fn a_foreign_consumer_reads_what_was_rendered() {
    let ctx = context().await;
    let sc = swapchain(&ctx, SyncMode::CpuWait).await;
    let format = sc.format();
    log::info!("wgpu_fuchsia device test: format {format:?}");
    // Four frames on three images: the fourth reuses image 0, so it goes
    // through the acquire from the foreign family as well as the release.
    let colours = [
        [0x30, 0x80, 0xD0, 0xFF],
        [0xD0, 0x30, 0x80, 0xFF],
        [0x80, 0xD0, 0x30, 0xFF],
        [0x10, 0x20, 0x30, 0xFF],
    ];
    for (n, rgba) in colours.into_iter().enumerate() {
        let frame = sc.acquire(W, H).expect("acquire");
        let index = frame.index;
        assert_eq!(frame.age, if n < 3 { 0 } else { 3 }, "frame {n}");
        clear(&ctx, &frame.view, rgba);
        let s = sc.submit(frame).expect("submit");
        let (first, last) = read_as_foreign_consumer(&ctx, sc.raw_image(index).unwrap());
        log::info!(
            "frame {n} image {index}: read {first:02x?} / {last:02x?}, rendered {rgba:02x?}"
        );
        assert_eq!(first, stored(format, rgba), "frame {n}: first pixel");
        assert_eq!(last, stored(format, rgba), "frame {n}: last pixel");
        sc.presented(s.index).unwrap();
        sc.released(s.index).unwrap();
    }
}

/// W4: a render smaller than the images (a window inside its envelope)
/// fits, draws at the top left, and the rest is whatever the clear left --
/// here the whole image is cleared, so the check is that the acquire is
/// served and the frame reads back; a render larger than the images is
/// refused (the runtime grows the envelope).
#[fuchsia::test]
async fn a_smaller_render_fits_and_a_larger_one_does_not() {
    let ctx = context().await;
    let sc = swapchain(&ctx, SyncMode::CpuWait).await;
    assert!(sc.fits(W / 2, H - 1));
    assert!(!sc.fits(W, H + 1));
    assert!(!sc.fits(0, H));
    assert!(matches!(sc.acquire(W + 1, H), Err(AcquireError::Outdated)));
    let frame = sc.acquire(W / 2, H / 2).expect("a smaller render fits");
    let index = frame.index;
    clear(&ctx, &frame.view, [0x30, 0x80, 0xD0, 0xFF]);
    sc.submit(frame).expect("submit");
    let (first, last) = read_as_foreign_consumer(&ctx, sc.raw_image(index).unwrap());
    assert_eq!(first, stored(sc.format(), [0x30, 0x80, 0xD0, 0xFF]));
    assert_eq!(last, first);
}
