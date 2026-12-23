// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! §4.1, §4.3: an app's presents and graphics memory.
//!
//! Presents and the renderer come from its runtime's own Inspect
//! (`winit_fuchsia_runtime`): per window
//! `root/windows/<koid>/present_pipeline/presents_total`, and
//! `root/render/backend` (`wgpu` or `tiny_skia`; absent in a CPU-only build).
//!
//! Graphics memory is sysmem's own account (`bootstrap/sysmem`,
//! `root/sysmem/collections`): each buffer collection's `size_bytes` times
//! its `vmo_count`, charged to the processes that allocated it -- each
//! client's `debug_id`, its process koid, recorded under
//! `collection-at-allocation-*`. Memory attribution charges these pages to
//! sysmem's pool, not to the app (M0.2), so this is the only per-app figure,
//! and it is measured, not estimated from window sizes.
//!
//! What this reads is the apps' own word: a window's counters are its
//! runtime's, and a collection's `debug_id` is what its client told sysmem
//! (`SetDebugClientInfo`), not a kernel fact. An app can only misstate what
//! is shown, never cause anything; every sum saturates, so a hostile
//! counter cannot overflow the monitor (§10.7).

use crate::property::{string_at, uint_at};
use diagnostics_hierarchy::DiagnosticsHierarchy;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Renderer {
    /// tiny-skia, by build (`cpu`) or by fallback (`cpu+gpu` without a
    /// hardware GPU).
    #[default]
    Cpu,
    /// wgpu on a GPU.
    Gpu,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppGraphics {
    pub windows: u32,
    /// Summed over the windows; a counter (its rate is presents per second).
    pub presents_total: u64,
    pub renderer: Renderer,
}

/// One sysmem buffer collection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Collection {
    /// Every buffer: `size_bytes` x `vmo_count`.
    pub bytes: u64,
    /// The process koids of its clients, each once (the compositor's
    /// among them).
    pub clients: Vec<u64>,
}

/// sysmem's collections, from its `root`. A collection not yet allocated
/// (no `size_bytes`) holds nothing and is left out.
pub fn read_sysmem(root: &DiagnosticsHierarchy) -> Vec<Collection> {
    let Some(collections) = root.get_child_by_path(&["sysmem", "collections"]) else {
        return Vec::new();
    };
    collections
        .children
        .iter()
        .filter_map(|c| {
            let size = uint_at(c, &["size_bytes"])?;
            let count = uint_at(c, &["vmo_count"]).unwrap_or(0);
            let mut clients: Vec<u64> =
                c.children.iter().filter_map(|n| uint_at(n, &["debug_id"])).collect();
            clients.sort_unstable();
            clients.dedup();
            Some(Collection { bytes: size.saturating_mul(count), clients })
        })
        .collect()
}

/// Each owner's bytes: a collection counts in full for every owner one of
/// its clients belongs to (`owner_of` a process koid). The compositor's and
/// the window manager's processes have no owner, so a window's buffers
/// count once, for its app.
pub fn by_owner<K: Eq + Hash + Clone>(
    collections: &[Collection],
    owner_of: impl Fn(u64) -> Option<K>,
) -> HashMap<K, u64> {
    let mut out = HashMap::new();
    for c in collections {
        let owners: HashSet<K> = c.clients.iter().filter_map(|&p| owner_of(p)).collect();
        for owner in owners {
            let bytes = out.entry(owner).or_insert(0u64);
            *bytes = bytes.saturating_add(c.bytes);
        }
    }
    out
}

/// One app's reading from every Inspect tree its moniker returned (a
/// component that hands its `/svc` to another files that one's trees under
/// its own moniker too: the browser and Chromium).
pub fn read_app<'a>(roots: impl IntoIterator<Item = &'a DiagnosticsHierarchy>) -> AppGraphics {
    let mut out = AppGraphics::default();
    for root in roots {
        if let Some(windows) = root.get_child("windows") {
            for window in &windows.children {
                // An app's own counters, so anything: saturate, never panic.
                out.windows = out.windows.saturating_add(1);
                out.presents_total = out.presents_total.saturating_add(
                    uint_at(window, &["present_pipeline", "presents_total"]).unwrap_or_default(),
                );
            }
        }
        if string_at(root, &["render", "backend"]) == Some("wgpu") {
            out.renderer = Renderer::Gpu;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use diagnostics_hierarchy::hierarchy;

    #[test]
    fn windows_are_summed_and_the_renderer_read() {
        let app = hierarchy! {
            root: {
                windows: {
                    "60064": {
                        present_pipeline: { presents_total: 6u64 },
                        buffer_pool: { buffer_bytes: 9_437_184u64, pool_size: 3u64 },
                    },
                    "60100": {
                        present_pipeline: { presents_total: 4u64 },
                        // Parked and released.
                        buffer_pool: { buffer_bytes: 0u64, pool_size: 0u64 },
                    },
                },
                render: { backend: "wgpu" },
            }
        };
        assert_eq!(
            read_app([&app]),
            AppGraphics { windows: 2, presents_total: 10, renderer: Renderer::Gpu }
        );
    }

    #[test]
    fn a_cpu_build_an_older_runtime_and_a_second_tree() {
        // The panel on FEMU: a CPU build publishes no `render` node.
        let panel = hierarchy! {
            root: { windows: { "55683": { present_pipeline: { presents_total: 17u64 } } } }
        };
        let fallback = hierarchy! { root: { render: { backend: "tiny_skia" } } };
        let other = hierarchy! { root: { something_else: { x: 1u64 } } };
        let g = read_app([&panel, &fallback, &other]);
        assert_eq!(g.windows, 1);
        assert_eq!(g.presents_total, 17);
        assert_eq!(g.renderer, Renderer::Cpu);
        assert_eq!(read_app([]), AppGraphics::default());
    }

    /// FEMU's sysmem, 2026-12-19, cut down: the greeter's window (its
    /// process 40486, Scenic's 31027), Scenic's own render target, and a
    /// collection still being negotiated.
    fn sysmem() -> DiagnosticsHierarchy {
        hierarchy! {
            root: {
                sysmem: {
                    collections: {
                        "logical-collection-204": {
                            name: "WinitFuchsiaSurface",
                            size_bytes: 10_485_760u64,
                            vmo_count: 3u64,
                            "collection-253": { channel_koid: 42004u64 },
                            "collection-at-allocation-272": {
                                debug_id: 40486u64,
                                debug_name: "camellia_greeter.cm",
                            },
                            "collection-at-allocation-273": {
                                debug_id: 31027u64,
                                debug_name: "scenic.cm ScenicAllocator",
                            },
                            "collection-at-allocation-274": {
                                debug_id: 31027u64,
                                debug_name: "scenic.cm-goldfish",
                            },
                            "parent_vmo-42195": { koid: 42195u64 },
                        },
                        "logical-collection-10": {
                            name: "FlatlandRenderTargetMemory-1",
                            size_bytes: 8_294_400u64,
                            vmo_count: 2u64,
                            "collection-at-allocation-11": { debug_id: 31027u64 },
                        },
                        "logical-collection-500": {
                            "collection-501": { channel_koid: 1u64 },
                        },
                    },
                },
            }
        }
    }

    #[test]
    fn sysmem_collections_are_read_with_their_clients() {
        let mut c = read_sysmem(&sysmem());
        c.sort_by_key(|c| c.bytes);
        assert_eq!(
            c,
            [
                Collection { bytes: 16_588_800, clients: vec![31027] },
                Collection { bytes: 31_457_280, clients: vec![31027, 40486] },
            ]
        );
        assert!(read_sysmem(&hierarchy! { root: { other: {} } }).is_empty());
    }

    #[test]
    fn hostile_counters_saturate_rather_than_overflow() {
        let app = hierarchy! {
            root: {
                windows: {
                    "1": { present_pipeline: { presents_total: u64::MAX } },
                    "2": { present_pipeline: { presents_total: u64::MAX } },
                },
            }
        };
        assert_eq!(read_app([&app, &app]).presents_total, u64::MAX);
        let c = [
            Collection { bytes: u64::MAX, clients: vec![1] },
            Collection { bytes: u64::MAX, clients: vec![1] },
        ];
        assert_eq!(by_owner(&c, |_| Some("app")).get("app"), Some(&u64::MAX));
        let s = hierarchy! {
            root: { sysmem: { collections: {
                "c": { size_bytes: u64::MAX, vmo_count: u64::MAX },
            } } }
        };
        assert_eq!(read_sysmem(&s)[0].bytes, u64::MAX);
    }

    #[test]
    fn a_collection_counts_once_for_each_app_among_its_clients() {
        let mut c = read_sysmem(&sysmem());
        // Two apps sharing a collection (a picture passed between them).
        c.push(Collection { bytes: 100, clients: vec![40486, 50000, 50001] });
        let owner = |p: u64| match p {
            40486 => Some("greeter"),
            50000 | 50001 => Some("viewer"),
            _ => None,
        };
        let by = by_owner(&c, owner);
        assert_eq!(by.get("greeter"), Some(&(31_457_280 + 100)));
        assert_eq!(by.get("viewer"), Some(&100), "two processes of one app: once");
        assert_eq!(by.len(), 2, "Scenic's own render target is nobody's");
    }
}
