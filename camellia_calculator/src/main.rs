// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Calculator, a libcosmic application on Camellia. The model is in `app.rs`.

mod app;
mod config;
mod entry;
mod i18n;
mod sums;

#[fuchsia::main(logging_tags = ["camellia", "camellia_calculator"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_calculator starting");
    // Before anything draws: the window, the theme, the fonts and the scale.
    winit_fuchsia_runtime::bootstrap().await?;
    i18n::init(&i18n_embed::DesktopLanguageRequester::requested_languages());

    let settings = cosmic::app::Settings::default()
        .size_limits(cosmic::iced::Limits::NONE.min_width(300.0).min_height(540.0))
        .size(cosmic::iced::Size::new(360.0, 660.0));
    cosmic::app::run::<app::AppModel>(settings, ())?;
    Ok(())
}
