// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! About Camellia: logo, overview, and live Fuchsia build version / date.

camellia_l10n::catalogue!();

use camellia_l10n::fl;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::futures::channel::oneshot;
use cosmic::iced::{Alignment, Length, Size};
use cosmic::widget::{column, container, icon, scrollable, settings, text};
use cosmic::{Application, Element};
use fidl_fuchsia_buildinfo as buildinfo;
use fuchsia_component::client::connect_to_protocol;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct BuildDetails {
    version: Option<String>,
    build_date: Option<String>,
    product: Option<String>,
    board: Option<String>,
}

impl BuildDetails {
    fn from_fidl(info: buildinfo::BuildInfo) -> Self {
        let non_empty = |s: Option<String>| s.filter(|v| !v.trim().is_empty());
        let version = non_empty(info.product_version).or_else(|| non_empty(info.version));
        let build_date = non_empty(info.latest_commit_date).map(|d| format_build_date(&d));
        Self {
            version,
            build_date,
            product: non_empty(info.product_config),
            board: non_empty(info.board_config),
        }
    }

    fn platform_label(&self) -> String {
        match (&self.product, &self.board) {
            (Some(p), Some(b)) => format!("Fuchsia ({p} · {b})"),
            (Some(p), None) => format!("Fuchsia ({p} · {})", std::env::consts::ARCH),
            (None, Some(b)) => format!("Fuchsia ({b})"),
            (None, None) => format!("Fuchsia ({})", std::env::consts::ARCH),
        }
    }
}

/// Trim an ISO-8601 timestamp (e.g. `2026-11-29T12:34:56+00:00`) down to its
/// readable date (`2026-11-29`), leaving other formats intact.
fn format_build_date(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((date, _)) = trimmed.split_once('T') {
        if date.len() == 10 {
            return date.to_string();
        }
    }
    trimmed.to_string()
}

fn fetch_build_info() -> Task<Message> {
    let (tx, rx) = oneshot::channel();
    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let details = match connect_to_protocol::<buildinfo::ProviderMarker>() {
            Ok(provider) => match provider.get_build_info().await {
                Ok(info) => BuildDetails::from_fidl(info),
                Err(e) => {
                    log::info!("camellia_about: GetBuildInfo unavailable ({e})");
                    BuildDetails::default()
                }
            },
            Err(e) => {
                log::info!("camellia_about: buildinfo.Provider unavailable ({e})");
                BuildDetails::default()
            }
        };
        let _ = tx.send(details);
    });
    if let Err(e) = started {
        log::warn!("camellia_about: could not schedule buildinfo lookup: {e}");
        return Task::none();
    }
    Task::future(
        async move { cosmic::Action::App(Message::BuildInfo(rx.await.unwrap_or_default())) },
    )
}

#[derive(Clone, Debug)]
enum Message {
    BuildInfo(BuildDetails),
}

const CAMELLIA_BUILD_DATE_PATH: &str = "/pkg/data/camellia_build_date.txt";

fn read_camellia_build_date() -> String {
    std::fs::read_to_string(CAMELLIA_BUILD_DATE_PATH)
        .ok()
        .map(|s| format_build_date(&s))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fl!("unavailable"))
}

struct AboutApp {
    core: Core,
    build: BuildDetails,
    camellia_build_date: String,
}

impl Application for AboutApp {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;

    const APP_ID: &'static str = "org.camelliadesktop.About";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        core.set_header_title(fl!("about-camellia"));
        (
            Self {
                core,
                build: BuildDetails::default(),
                camellia_build_date: read_camellia_build_date(),
            },
            fetch_build_info(),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::BuildInfo(details) => self.build = details,
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let version = self.build.version.clone().unwrap_or_else(|| fl!("alpha"));
        let build_date = self.build.build_date.clone().unwrap_or_else(|| fl!("unavailable"));

        let hero = column::with_capacity(5)
            .align_x(Alignment::Center)
            .spacing(spacing.space_xxs)
            .width(Length::Fill)
            .push(icon::from_name("camellia-logo").size(96))
            .push(text::title2("Camellia"))
            .push(text::caption(fl!("tagline")))
            .push(
                container(text::body(fl!("intro")).align_x(Alignment::Center))
                    .padding([spacing.space_xxs, spacing.space_s]),
            )
            .push(
                container(text::body(fl!("desktop")).align_x(Alignment::Center))
                    .padding([0, spacing.space_s]),
            );

        let system = settings::section()
            .title(fl!("system"))
            .add(settings::item("Camellia", text::body(fl!("alpha"))))
            .add(settings::item(fl!("camellia-build-date"), text::body(&self.camellia_build_date)))
            .add(settings::item(fl!("fuchsia-version"), text::body(version)))
            .add(settings::item(fl!("fuchsia-build-date"), text::body(build_date)))
            .add(settings::item(fl!("platform"), text::body(self.build.platform_label())));

        let project = settings::section()
            .title(fl!("project"))
            .add(settings::item(fl!("website"), text::body("camelliadesktop.org")))
            .add(settings::item(fl!("licence"), text::body(fl!("licence-value"))));

        // G4b: the credits live in NOTICE, which lists every open-source
        // project Camellia relies on and its licence.
        let open_source = settings::section().title(fl!("open-source")).add(
            container(text::body(format!(
                "{}\n\n{}",
                fl!("credits", link = NOTICE),
                fl!("thanks")
            )))
            .padding([spacing.space_xxs, spacing.space_xxs]),
        );

        let body = column::with_capacity(4)
            .spacing(spacing.space_m)
            .width(Length::Fill)
            .push(hero)
            .push(system)
            .push(project)
            .push(open_source);

        scrollable(container(body).padding([spacing.space_m, spacing.space_l]).width(Length::Fill))
            .into()
    }
}

/// G4b: where the credits are.
const NOTICE: &str = "github.com/camelliadesktop/camellia/blob/main/NOTICE";

#[fuchsia::main(logging_tags = ["camellia", "camellia_about"])]
async fn main() -> anyhow::Result<()> {
    log::info!("camellia_about starting");
    winit_fuchsia_runtime::bootstrap().await?;
    let settings = Settings::default().size(Size::new(460.0, 520.0));
    cosmic::app::run::<AboutApp>(settings, ())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_iso_commit_date() {
        assert_eq!(format_build_date("2026-11-29T12:34:56+00:00"), "2026-11-29");
        assert_eq!(format_build_date("2026-11-29"), "2026-11-29");
    }

    #[test]
    fn prefers_product_version_over_build_version() {
        let details = BuildDetails::from_fidl(buildinfo::BuildInfo {
            product_version: Some("0.1.0-alpha".into()),
            version: Some("2026-11-29T00:00:00+00:00".into()),
            latest_commit_date: Some("2026-11-29T10:00:00+00:00".into()),
            product_config: Some("workbench_eng".into()),
            board_config: Some("x64".into()),
            ..Default::default()
        });
        assert_eq!(details.version.as_deref(), Some("0.1.0-alpha"));
        assert_eq!(details.build_date.as_deref(), Some("2026-11-29"));
        assert_eq!(details.platform_label(), "Fuchsia (workbench_eng · x64)");
    }
}
