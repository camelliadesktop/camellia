// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Phase A.5 smoke-test app for Camellia. A counter built from real iced
//! widgets: a `text` showing the value, two `button`s for ± 1, all wrapped
//! in a centred `column`. Driven by `iced_fuchsia::run_program`.
//!
//! This is the first Camellia view that exercises the full iced 0.14
//! widget pipeline (iced_widget → iced_runtime → iced_tiny_skia →
//! Fuchsia pixmap → Flatland.Present).

use iced_core::keyboard::{self, Key};
use iced_core::{Alignment, Color, Element, Event, Length, Pixels, Theme};
use iced_widget::{button, column, container, text};

#[derive(Debug, Clone)]
enum Message {
    Increment,
    Decrement,
    Reset,
}

#[derive(Default)]
struct Counter {
    value: i32,
}

impl iced_fuchsia::Program for Counter {
    type Message = Message;

    fn update(&mut self, message: Message) {
        match message {
            Message::Increment => self.value = self.value.saturating_add(1),
            Message::Decrement => self.value = self.value.saturating_sub(1),
            Message::Reset => self.value = 0,
        }
    }

    fn view(&self) -> Element<'_, Message, Theme, iced_tiny_skia::Renderer> {
        let value =
            text(format!("{}", self.value)).size(96).color(Color::from_rgb(0.95, 0.85, 0.40));

        let plus = button(text("+").size(40)).padding(20).on_press(Message::Increment);

        let minus = button(text("-").size(40)).padding(20).on_press(Message::Decrement);

        let reset = button(text("reset").size(20)).padding(12).on_press(Message::Reset);

        let content = column![
            text("Camellia Counter").size(28).color(Color::from_rgb(0.66, 0.63, 0.84)),
            value,
            column![plus, minus, reset].spacing(12).align_x(Alignment::Center),
        ]
        .spacing(24)
        .align_x(Alignment::Center);

        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
    }

    fn theme(&self) -> Theme {
        Theme::Dark
    }

    fn background_color(&self) -> Color {
        Color::from_rgb(0.10, 0.11, 0.15)
    }

    fn default_text_size(&self) -> Pixels {
        Pixels(18.0)
    }

    fn on_event(&self, event: &Event) -> Option<Message> {
        let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
            return None;
        };
        match key.as_ref() {
            Key::Character("+") | Key::Character("=") => Some(Message::Increment),
            Key::Character("-") | Key::Character("_") => Some(Message::Decrement),
            Key::Character("0") => Some(Message::Reset),
            _ => None,
        }
    }
}

#[fuchsia::main(logging_tags = ["camellia", "hello_world_app"])]
async fn main() {
    log::info!("Camellia hello_world_app starting (iced 0.14)");
    if let Err(e) = iced_fuchsia::run_program("camellia-hello-world", Counter::default()).await {
        log::error!("iced_fuchsia::run_program exited with error: {e:?}");
    }
}
