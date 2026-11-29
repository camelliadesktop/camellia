// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S3.5: libcosmic's `examples/open-dialog`, unmodified, on Camellia
//! (s3_file_chooser.md section 4.13). Its `Open` button asks
//! `cosmic::dialog::file_chooser`, which on Fuchsia is the system's picker
//! over the app's own folders; it then reads the file it was given with
//! `tokio::fs`. This file only does what the example's `main` cannot know
//! to: start the runtime first.

// The example's source as it is upstream. Its own `main` is not called.
#[path = "../../../../third_party/rust_crates/forks/libcosmic/examples/open-dialog/src/main.rs"]
#[allow(dead_code)]
#[rustfmt::skip] // libcosmic's code: never reformatted (STYLE.md).
mod open_dialog;

#[fuchsia::main(logging_tags = ["open_dialog"])]
async fn main() -> Result<(), anyhow::Error> {
    winit_fuchsia_runtime::bootstrap().await?;
    // The example's settings.
    let settings = cosmic::app::Settings::default().size(cosmic::iced::Size::new(1024.0, 768.0));
    cosmic::app::run::<open_dialog::App>(settings, ())?;
    Ok(())
}
