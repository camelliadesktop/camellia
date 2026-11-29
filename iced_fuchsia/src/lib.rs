// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `iced_fuchsia` — the permanent Fuchsia backend for iced.
//!
//! Apps implement [`Program`] (a tiny `update` + `view` pair) and call
//! [`run_program`] from a `#[fuchsia::main]` entry point. The crate owns
//! the Flatland session, sysmem buffer collection, input plumbing, and
//! `Present()` flow; iced widgets render through `iced_tiny_skia::Renderer`
//! straight into a sysmem buffer, which is then presented (B32).
//!
//! See `README.md` in this directory for status and limits.

// softbuffer is kept as a direct dep so the Fuchsia backend fork (see
// //third_party/rust_crates/forks/softbuffer) stays validated against
// every change to iced_fuchsia. iced 0.14 drives `iced_tiny_skia::Renderer`
// through our own compositor (not through softbuffer); the softbuffer
// path is reserved for future callers that need to share a Flatland
// surface across multiple iced views.
use softbuffer as _;

pub mod compositor;
pub mod error;
pub mod event_loop;
pub mod fonts;
pub mod iced_input;
pub mod input;
pub mod program;
pub mod surface;
pub mod window;

pub use error::{Error, Result};
pub use event_loop::Message;
pub use iced_input::{IcedInputState, to_iced_events};
pub use input::{InputMessage, KeyPhase, Modifiers, TouchPhase};
pub use program::{Program, run_program};
