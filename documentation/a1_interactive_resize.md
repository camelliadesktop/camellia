# Design Document: A1 — Throttle/defer interactive resize

This document defines the architecture and design for the deferred/throttled interactive window resize mechanism in `camellia_wm`.

## 1. Goals & Non-Goals

### Goals
- Eliminate sysmem buffer reallocation storms on client applications (like `cosmic_hello` or others using the winit/softbuffer stack) during drag-to-resize operations.
- Prevent system-wide crashes in `sysmem.cm` (due to `vkBindImageMemory ErrorOutOfHostMemory` / `Heap.AllocateVmo` failure).
- Provide immediate, smooth visual feedback during a resize drag by scaling the client's last rendered frame dynamically via the GPU/Flatland.
- Commit the real window size exactly once upon pointer release (grab end).

### Non-Goals
- Support aspect ratio locking (this is deferred to future annotations work).
- Support live CPU re-rasterization of the client's content at 60 fps during the drag (this is what caused the performance crash).

## 2. Architecture & Topology

The window manager (`camellia_wm`) holds the parent view and coordinates the placement of child viewports. Currently, during a pointer drag:
1. Pointer events are interpose-captured by the WM's root view.
2. The WM updates the window model (in `Workspace`).
3. The WM calls `layout_tiles` which updates the Flatland viewport properties (logical size) and translation.
4. The client receives `ParentViewportWatcher.GetLayout()` and reallocates sysmem buffer collections to match the new size.

With the new architecture:
- During the drag, the WM keeps the child's viewport properties at the **start size** (from before the grab began).
- The WM computes the scale factors: `scale_x = width_current / width_start` and `scale_y = height_current / height_start`.
- The WM calls Flatland `SetScale` on the viewport's transform node with the computed scale factors.
- The WM calls Flatland `SetTranslation` with the current position.
- Upon release (grab end), the WM sets the scale back to `(1.0, 1.0)` and sets `ViewportProperties` to the final layout size.

```
+---------------+      PointerMove      +-------------+
| Pointer Pump  | --------------------> | CamelliaWm  |
+---------------+                       +-------------+
                                               |
                                               | Checks Grab::Resize state
                                               v
                                    +--------------------+
                                    | Flatland session   |
                                    | - SetScale         |
                                    | - SetTranslation   |
                                    +--------------------+
```

## 3. API & Protocol (FIDL) Design

No new FIDL protocols are defined. We use the existing `fuchsia.ui.composition.Flatland` protocol. Specifically, we utilize:
- `SetScale(TransformId, VecF)` to scale the viewport transform dynamically.
- `SetTranslation(TransformId, Vec)` to update translation.
- `SetViewportProperties(ContentId, ViewportProperties)` to update size.

## 4. Performance Impact Assessment

- **Memory Allocation:** Zero dynamic heap or VMO allocations occur on the drag-resize path. The client's sysmem buffers are not reallocated.
- **IPC Frequency:** Scenic commands (`SetScale`, `SetTranslation`) are enqueued via the existing present-credit loop, ensuring frame-coalesced updates (at most one present per frame).
- **CPU Overhead:** The resizing feedback is performed via GPU-accelerated scaling in Scenic, leaving CPU usage minimal.

## 5. Security Threat Model & Sandboxing

No modifications to the sandboxing profile or component manifest (`camellia_wm.cml`) are required. The security boundaries are unchanged: the WM remains the input interposer and has control over the child viewports.
