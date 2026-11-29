# Design & Architecture: Direct VMO Rendering

This document details the architecture and implementation of the Direct VMO Rendering pipeline in the Camellia shell environment.

## 1. Goals & Non-Goals

### Goals
* **Zero-Copy presentation:** Eliminate the CPU pixel copying overhead when the window width's stride has no padding (the common case).
* **Graceful Fallback:** Maintain support for row-by-row CPU-based copy when the negotiated Sysmem stride contains padding, avoiding diagonal stretching or skewing.
* **Minimal API Intrusion:** Avoid changing the public `softbuffer` or `winit` APIs used by client applications.

### Non-Goals
* **GPU Rasterization:** We are not changing the software rasterizer (`tiny-skia` or `softbuffer`) to a Vulkan-based GPU rasterizer.
* **Compositor Repainting:** The window manager's SSD decorations are out of scope.

---

## 2. Architecture & Topology

The `winit_fuchsia_runtime` acts as the bridge between the client winit thread and Scenic Flatland. We decouple the rendering buffer allocation from the presentation callback by introducing a **Direct Buffer Provider** interface in the `softbuffer` registration.

### Dataflow Diagram

```
 +-------------------------------------------------------------------+
 |                      Winit Main Thread (Client)                    |
 |                                                                   |
 |  +--------------------+                   +--------------------+  |
 |  |    libcosmic/iced  |                   |  softbuffer Backend|  |
 |  |  (CPU Rasterizer)  |                   |    (fuchsia.rs)    |  |
 |  +---------+----------+                   +---------+----------+  |
 |            |                                        |             |
 |            | 1. buffer_mut()                        |             |
 |            +--------------------------------------->+             |
 |            |                                        |             |
 |            | 2. request next VMO buffer pointer     |             |
 |            |    via FuchsiaViewRegistry             |             |
 |            |<---------------------------------------+             |
 |            |                                        |             |
 |            | 3. Returns slice (&mut [u32])          |             |
 |            |    * Pointing to VMO (Zero-Copy)       |             |
 |            |    * Or fallback heap Vec              |             |
 |            |<---------------------------------------+             |
 |            |                                        |             |
 |            | 4. present()                           |             |
 |            +--------------------------------------->+             |
 |                                                     |             |
 |                                                     v 5. Send req |
 +-----------------------------------------------------|-------------+
                                                       |
                                                       v
 +-----------------------------------------------------|-------------+
 |                     Worker Thread (Runtime)         |             |
 |                                                     |             |
 |            +----------------------------------------+             |
 |            |                                                      |
 |            v                                                      |
 |  +--------------------+                                           |
 |  |   Flatland Queue   |=======> Flatland.Present()                |
 |  +--------------------+                                           |
 +-------------------------------------------------------------------+
```

---

## 3. API & Protocol Design

### Registry Protocol
Instead of registering a simple `PresentFn` callback:
```rust
pub type PresentFn = Arc<dyn Fn(&[u32], u32, u32) + Send + Sync>;
```
We define `register_view_with_provider` in `softbuffer` which takes:
```rust
pub type BufferProviderFn = Arc<dyn Fn(u32, u32) -> Result<FuchsiaBufferInfo, String> + Send + Sync>;
```
Where `FuchsiaBufferInfo` is:
```rust
pub struct FuchsiaBufferInfo {
    pub ptr: *mut u32,
    pub stride_bytes: usize,
    pub index: usize,
}
```

---

## 4. Performance Impact Assessment

* **Heap Allocations:** Zero heap allocations on the frame hot-path when stride is aligned.
* **IPC Frequency:** No new Zircon channels or IPC protocols are introduced. All state synchronization is done inside the process heap/memory space.
* **CPU copy reduction:** In Zero-Copy mode, CPU copy instructions are completely avoided.

---

## 5. Security Threat Model & Sandboxing

* **Privilege Separation:** The client application runs in its own sandbox and only holds capability to map the Sysmem VMOs returned by `Allocator`.
* **VMO Isolation:** The VMOs are shared solely between the client and Scenic. No other component can access the frame content.
