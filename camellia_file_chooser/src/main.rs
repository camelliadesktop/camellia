// Copyright 2026 The Camellia Contributors. All rights reserved.
// SPDX-License-Identifier: GPL-3.0-only

//! The system file chooser (S3.4): cosmic-files' own dialog, drawn for any
//! app over the folders that app hands over with its request, as a modal
//! dialog of the app's window. It holds nothing of its own: no access to the
//! user's files. Of the app that asked it learns only its name, from the
//! window manager, to label the app's folder (s3_file_chooser.md sections
//! 4.7, 4.12, 4.13).

mod picker;
mod request;
mod service;

use fidl_camellia_files as ffiles;

#[fuchsia::main(logging_tags = ["camellia", "camellia_file_chooser"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_file_chooser starting");
    picker::prepare_dirs();
    winit_fuchsia_runtime::serve::<ffiles::FileChooserMarker>(|stream| {
        fuchsia_async::Scope::current().spawn_local(service::serve(stream));
    });
    winit_fuchsia_runtime::bootstrap_windowless().await?;

    // winit must run on the main thread, and cosmic::app::run blocks it. No
    // window of its own: each request opens one, and the picker keeps running
    // with none (a lazy child of the user layer, kept for the session).
    let settings = cosmic::app::Settings::default().no_main_window(true).exit_on_close(false);
    cosmic::app::run::<picker::Picker>(settings, ())
        .map_err(|e| anyhow::anyhow!("the picker's application ended: {e}"))
}
