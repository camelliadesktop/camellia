// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! cosmic_gallery_app — Step 1 of the libcosmic app-porting plan
//! ([`LIBCOSMIC_APPS_PLAN.md`]). A single-window libcosmic app that exercises a
//! cross-section of widgets so we can record, on FEMU, which ones render, take
//! input, and — critically — whether their **popups/overlays** appear.
//!
//! The high-signal widgets are `dropdown` (menu) and `tooltip` (hover overlay):
//! both are in-window overlays in iced. libcosmic only routes `dropdown` to a
//! real popup *surface* under `cfg(all(feature = "winit", feature = "wayland",
//! target_os = "linux"))`, which excludes Fuchsia — so here `dropdown` should
//! fall back to the in-window menu. Confirming that at runtime is the whole
//! point of this probe; it decides how much WM-managed popup work (step 3b) we
//! ever need.

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{
    button, checkbox, column, container, dropdown, icon, radio, row, scrollable, slider, text,
    text_input, toggler, tooltip,
};
use cosmic::{Application, Element};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Choice {
    A,
    B,
    C,
}

pub struct Gallery {
    core: Core,
    text_value: String,
    toggler_value: bool,
    checkbox_value: bool,
    slider_value: f32,
    dropdown_selected: Option<usize>,
    dropdown_options: Vec<&'static str>,
    radio_selected: Option<Choice>,
    button_presses: u32,
    notifications_sent: u32,
}

#[derive(Clone, Debug)]
pub enum Message {
    InputChanged(String),
    TogglerToggled(bool),
    CheckboxToggled(bool),
    SliderChanged(f32),
    DropdownSelect(usize),
    RadioSelect(Choice),
    ButtonPressed,
    /// E5: post a notification through `camellia.notifications.Notifier`,
    /// the in-application path (the CLI is the other).
    SendNotification,
}

impl Application for Gallery {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    // W3: the gpu build is a separate app (its own element, storage and
    // library entry), so the two can run side by side for comparison.
    #[cfg(not(any(feature = "gpu", feature = "cpu_gpu")))]
    const APP_ID: &'static str = "org.camelliadesktop.CosmicGallery";
    // W5: "Gallery (GPU)" is the cpu+gpu build (wgpu, else tiny-skia).
    #[cfg(any(feature = "gpu", feature = "cpu_gpu"))]
    const APP_ID: &'static str = "org.camelliadesktop.CosmicGalleryGpu";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        core.set_header_title("Camellia DE Gallery App".to_string());

        let gallery = Gallery {
            core,
            text_value: String::new(),
            toggler_value: false,
            checkbox_value: false,
            slider_value: 50.0,
            dropdown_selected: Some(0),
            dropdown_options: vec!["Option 1", "Option 2", "Option 3", "Option 4"],
            radio_selected: Some(Choice::A),
            button_presses: 0,
            notifications_sent: 0,
        };
        (gallery, Task::none())
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match &msg {
            Message::InputChanged(_) | Message::SliderChanged(_) => {}
            _ => log::info!("gallery update: {msg:?}"),
        }
        match msg {
            Message::InputChanged(value) => self.text_value = value,
            Message::TogglerToggled(v) => self.toggler_value = v,
            Message::CheckboxToggled(v) => self.checkbox_value = v,
            Message::SliderChanged(v) => self.slider_value = v,
            Message::DropdownSelect(i) => self.dropdown_selected = Some(i),
            Message::RadioSelect(c) => self.radio_selected = Some(c),
            Message::ButtonPressed => self.button_presses += 1,
            Message::SendNotification => {
                self.notifications_sent += 1;
                let n = self.notifications_sent;
                // E2a's rule: the proxy lives on the runtime's fasync worker;
                // the application only asks. Fire and forget -- the toast is
                // the answer.
                let r = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
                    use fidl_camellia_notifications as fnotif;
                    let notifier = match fuchsia_component::client::connect_to_protocol::<
                        fnotif::NotifierMarker,
                    >() {
                        Ok(p) => p,
                        Err(e) => {
                            log::warn!("E5: Notifier is not routed: {e:?}");
                            return;
                        }
                    };
                    let notification = fnotif::Notification {
                        summary: Some(format!("Test notification {n}")),
                        body: Some("Sent from the widget gallery.".into()),
                        app_name: Some("Widget Gallery".into()),
                        app_icon: Some("applications-graphics-symbolic".into()),
                        actions: Some(vec![fnotif::Action {
                            key: Some("default".into()),
                            label: Some("Open".into()),
                            ..Default::default()
                        }]),
                        ..Default::default()
                    };
                    match notifier.notify(&notification).await {
                        Ok(Ok(id)) => log::info!("E5: posted notification #{id}"),
                        Ok(Err(e)) => log::warn!("E5: Notify refused: {e:?}"),
                        Err(e) => log::warn!("E5: Notify failed: {e:?}"),
                    }
                });
                if let Err(e) = r {
                    log::warn!("E5: could not reach the runtime worker: {e}");
                }
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let body = column![
            text("Camellia — libcosmic widget gallery").size(28),
            // named icons — each resolves through libcosmic's bundle.rs Fuchsia
            // path to /icons/<name>.svg, served by the camellia_icons package
            // (the routed `icons` directory). If these render, the shared icon
            // package works end-to-end.
            text("icons (from camellia_icons)").size(16),
            row![
                icon::from_name("edit-copy-symbolic").size(24),
                icon::from_name("window-close-symbolic").size(24),
                icon::from_name("go-next-symbolic").size(24),
                icon::from_name("pan-down-symbolic").size(24),
                icon::from_name("system-search-symbolic").size(24),
                icon::from_name("list-add-symbolic").size(24),
            ]
            .spacing(16),
            // K2 font probe: Latin + CJK + emoji in one run. These glyphs come
            // from Noto Sans CJK / Noto Color Emoji, fetched at start-up from
            // fuchsia.fonts.Provider by camellia_fonts and registered with
            // cosmic-text by winit_fuchsia_runtime::fonts. If any of them
            // render as tofu boxes, the font stack is not reaching the app.
            text("fonts (from fuchsia.fonts.Provider)").size(16),
            text("Latin ABC \u{4f60}\u{597d}\u{4e16}\u{754c} \u{3053}\u{3093}\u{306b}\u{3061}\u{306f} \u{1f600}\u{1f389}")
                .size(22),
            // Monospace probe. The two lines below carry the same characters,
            // so in a real fixed-pitch face they align column-for-column and
            // the "iiii" / "MMMM" runs are the same width; in a proportional
            // fallback they visibly do not.
            //
            // Line 1 asks for "Roboto Mono" by name -- the family K2's
            // FontPlan actually fetches, so this is the direct test that the
            // monospace entry landed in cosmic-text's database.
            //
            // Line 3 asks via `cosmic::font::mono()`, i.e. whatever the
            // toolkit's FontConfig names -- libcosmic's default is
            // "Noto Sans Mono". Since K4e that face (with Open Sans and Fira
            // Sans) is served by camellia_font_server -- the same file libcosmic
            // used to embed in every binary -- so line 3 resolves by name to
            // it, and lines 1-2 resolve by name to Roboto Mono: two different
            // mono faces, both matched properly, neither relying on fallback.
            // The surrounding proportional text is Open Sans, libcosmic's
            // default interface family, from the same server.
            text("monospace").size(16),
            // Sized for an eye test: at 18px the two mono faces are hard to
            // tell apart, which is why the log line in
            // winit_fuchsia_runtime::fonts reports the families each file
            // registered under. At 34px the differences are obvious --
            // compare the `M` splay, the `l` tail and the `0`.
            text("MMMM iiii 0123 |  Roboto Mono")
                .size(34)
                .font(cosmic::iced::Font::with_name("Roboto Mono")),
            text("WWWW llll 4567 |  Roboto Mono")
                .size(34)
                .font(cosmic::iced::Font::with_name("Roboto Mono")),
            text("MMMM iiii 0123 |  cosmic::font::mono")
                .size(34)
                .font(cosmic::font::mono()),
            // text_input: keyboard + clipboard target (clipboard is a no-op today)
            text("text_input").size(16),
            text_input("Type here", self.text_value.as_str()).on_input(Message::InputChanged),
            // button
            text("button").size(16),
            button::standard(format!("Pressed {} times", self.button_presses))
                .on_press(Message::ButtonPressed),
            // E5: the in-application notification path.
            text("notification").size(16),
            button::standard("Send test notification").on_press(Message::SendNotification),
            // toggler
            text("toggler").size(16),
            toggler(self.toggler_value).on_toggle(Message::TogglerToggled),
            // checkbox
            text("checkbox").size(16),
            checkbox(self.checkbox_value)
                .label("Checkbox")
                .on_toggle(Message::CheckboxToggled),
            // slider
            text("slider").size(16),
            slider(0.0..=100.0, self.slider_value, Message::SliderChanged)
                .width(Length::Fixed(280.0)),
            // radio group
            text("radio").size(16),
            radio("Choice A", Choice::A, self.radio_selected, Message::RadioSelect),
            radio("Choice B", Choice::B, self.radio_selected, Message::RadioSelect),
            radio("Choice C", Choice::C, self.radio_selected, Message::RadioSelect),
            // dropdown — THE popup/overlay probe
            text("dropdown (popup probe)").size(16),
            dropdown(
                &self.dropdown_options,
                self.dropdown_selected,
                Message::DropdownSelect,
            ),
            // tooltip — hover overlay probe
            text("tooltip (hover overlay probe)").size(16),
            tooltip(
                button::standard("Hover me"),
                text("This is a tooltip overlay"),
                cosmic::widget::tooltip::Position::Bottom,
            ),
        ]
        .spacing(12)
        .padding(24)
        .align_x(Alignment::Start);

        container(scrollable(body)).width(Length::Fill).height(Length::Fill).into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "cosmic_gallery_app"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("cosmic_gallery_app starting");
    winit_fuchsia_runtime::bootstrap().await?;

    // A normal landscape app window. The WM's preferred-geometry registration
    // (A3) picks this up, so it is also what the window is restored to.
    let settings = Settings::default().size(cosmic::iced::Size::new(1000.0, 720.0));
    cosmic::app::run::<Gallery>(settings, ())?;
    Ok(())
}
