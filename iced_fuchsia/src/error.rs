// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("Zircon error: {0}")]
    Zircon(#[from] zx::Status),

    #[error("FIDL error: {0}")]
    Fidl(#[from] fidl::Error),

    #[error("Component connect error: {0}")]
    Connect(#[from] anyhow::Error),

    #[error("Buffer collection allocation failed: {0}")]
    BufferAllocation(String),

    #[error("Flatland present credits exhausted")]
    NoPresentCredits,

    #[error("CreateView2 args missing view_creation_token")]
    MissingViewCreationToken,

    #[error("Surface creation failed: {0}")]
    SurfaceCreationFailed(String),
}

pub type Result<T> = std::result::Result<T, Error>;
