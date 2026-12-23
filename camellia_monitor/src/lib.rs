// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! M1: the System Monitor's model (documentation/m1_system_monitor.md).
//!
//! Pure: each function takes what a platform source answered and returns
//! what a page shows. The app owns the connections, the timers and the
//! `ZX_INFO_TASK_RUNTIME` walk; nothing here touches a handle.
//!
//! - [`classify`]: a moniker is an app's (by app id), the session's, or the
//!   system's (§5.4).
//! - [`snapshot`]: memory_monitor2's snapshot decoded, attributed (Private,
//!   Scaled, Total per principal) and joined with each principal's jobs and
//!   processes, for the CPU walk (§4.1, §4.2).
//! - [`apps`]: the snapshot's app principals summed per app id.
//! - [`cpu`]: per-core busy from `GetCpuStats`; a component's CPU time over
//!   its jobs (§4.2).
//! - [`rate`]: a counter's rate per second, keyed, with restarts read as
//!   no rate rather than a negative one.
//! - [`memory`]: `GetSystemStatistics`' kernel numbers as the breakdown.
//! - [`graphics`], [`disk`], [`network`]: the Inspect readings -- an app
//!   runtime's frames and buffers, Fxfs's usage, netstack's counters -- and
//!   [`selectors`], the ArchiveAccessor selectors that fetch exactly them.
//! - [`ring`]: fixed-size history for the graphs.

camellia_l10n::catalogue!();

pub mod apps;
pub mod classify;
pub mod cpu;
pub mod disk;
pub mod graphics;
pub mod health;
pub mod memory;
pub mod network;
pub mod pressure;
mod property;
pub mod rate;
pub mod ring;
pub mod selectors;
pub mod snapshot;
