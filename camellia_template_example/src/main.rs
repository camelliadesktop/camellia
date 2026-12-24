// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Template Example, a libcosmic application on Camellia. The model is in `app.rs`.

mod app;
mod config;
mod i18n;

#[fuchsia::main(logging_tags = ["camellia", "camellia_template_example"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_template_example starting");
    // Before anything draws: the window, the theme, the fonts and the scale.
    winit_fuchsia_runtime::bootstrap().await?;
    i18n::init(&i18n_embed::DesktopLanguageRequester::requested_languages());

    let settings = cosmic::app::Settings::default()
        .size_limits(cosmic::iced::Limits::NONE.min_width(360.0).min_height(180.0));
    cosmic::app::run::<app::AppModel>(settings, ())?;
    Ok(())
}
