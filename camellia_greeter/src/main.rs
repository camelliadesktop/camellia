// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_greeter` (U5) -- the greeter and the lock screen.
//!
//! A full-screen overlay shell surface the window manager shows exactly while
//! nobody is logged in or the session is locked (the curtain), forwarding it
//! every key. First boot sets up the administrator account and shows its
//! recovery key once; then it logs a user in, recovers a forgotten
//! passphrase, or unlocks the locked session. It talks only to
//! `camellia.accounts` (`Greeter`, `Session`), which only it is offered.
//! See //src/camellia/documentation/u5_greeter_lock.md.

mod flow;
mod service;

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::core::widget::Id;
use cosmic::iced::{Alignment, Length, Subscription};
use cosmic::widget::{button, column, container, text};
use cosmic::{Application, Element};
use fidl_camellia_accounts::AccountError;
use flow::{Account, PolicyName, Screen, Session};
use service::{Command, Event};
use std::time::{Duration, Instant};
use winit_fuchsia_runtime::shell::ShellEvent;

const CARD_WIDTH: f32 = 440.0;
/// F7: the height of the band holding Restart and Shut Down (and of the
/// empty band above the card that balances it).
const POWER_BAND: f32 = 72.0;

/// The field that takes the focus on `screen` (`flow::Form`, one id per
/// screen).
fn first_field(screen: &Screen) -> Id {
    Id::new(screen.form().first_field)
}

/// The confirmation field on `screen` (`flow::Form`).
fn again_field(screen: &Screen) -> Id {
    Id::new(screen.form().again_field.unwrap_or("camellia-greeter-none-again"))
}

pub struct Greeter {
    core: Core,
    session: Session,
    accounts: Vec<Account>,
    screen: Screen,
    name: String,
    first: String,
    second: String,
    recovery: String,
    /// What went wrong, or what to do next.
    message: Option<String>,
    /// The policy's verdict on `first`, for the `seq` it answers.
    policy: Option<Result<(), AccountError>>,
    seq: u64,
    busy: bool,
    retry_at: Option<Instant>,
    /// Between a new recovery key and its confirmation: the passphrase to
    /// log in with afterwards.
    pending_login: Option<String>,
    /// U7: the admin's temporary passphrase, from the login it was refused
    /// for until the account has chosen its own.
    temporary: Option<String>,
    /// F7: a Restart or Shut Down is in flight, or was accepted and the
    /// device has not gone down yet. Disables only the two power buttons:
    /// never `busy`, which would block logging in if the device never went.
    powering: bool,
    /// F3: the power button was pressed: the band asks "Shut down now?".
    confirming_power: bool,
}

#[derive(Clone)]
pub enum Message {
    Service(Event),
    Shell(ShellEvent),
    Name(String),
    First(String),
    Second(String),
    Recovery(String),
    Pick(usize),
    Submit,
    Back,
    Forgot,
    Saved,
    Tick,
    /// Escape: start the passphrase again, still focused (a text input
    /// otherwise drops the focus, and what is typed next goes nowhere).
    Escape,
    /// F7: Restart (`true`) or Shut Down, with nobody logged in.
    Power(bool),
    /// F3: the power button's question answered: shut down (`true`) or not.
    PowerConfirm(bool),
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Service(e) => f.debug_tuple("Service").field(e).finish(),
            Self::Shell(e) => f.debug_tuple("Shell").field(e).finish(),
            Self::Name(n) => f.debug_tuple("Name").field(n).finish(),
            Self::First(_) => f.write_str("First(<redacted>)"),
            Self::Second(_) => f.write_str("Second(<redacted>)"),
            Self::Recovery(_) => f.write_str("Recovery(<redacted>)"),
            Self::Pick(i) => f.debug_tuple("Pick").field(i).finish(),
            Self::Submit => f.write_str("Submit"),
            Self::Back => f.write_str("Back"),
            Self::Forgot => f.write_str("Forgot"),
            Self::Saved => f.write_str("Saved"),
            Self::Tick => f.write_str("Tick"),
            Self::Escape => f.write_str("Escape"),
            Self::Power(r) => f.debug_tuple("Power").field(r).finish(),
            Self::PowerConfirm(b) => f.debug_tuple("PowerConfirm").field(b).finish(),
        }
    }
}

fn wipe_opt(slot: &mut Option<String>) {
    if let Some(mut s) = slot.take() {
        service::wipe_string(&mut s);
    }
}

impl Drop for Greeter {
    fn drop(&mut self) {
        service::wipe_string(&mut self.first);
        service::wipe_string(&mut self.second);
        service::wipe_string(&mut self.recovery);
        wipe_opt(&mut self.pending_login);
        wipe_opt(&mut self.temporary);
        if let Screen::RecoveryKey { key, .. } = &mut self.screen {
            service::wipe_string(key);
        }
    }
}

impl Greeter {
    /// Clear every field. On hide and on each new screen, so nothing typed
    /// outlives the screen it was typed into.
    fn clear(&mut self) {
        self.name.clear();
        for field in [&mut self.first, &mut self.second, &mut self.recovery] {
            service::wipe_string(field);
        }
        self.message = None;
        self.policy = None;
        self.busy = false;
    }

    fn go(&mut self, screen: Screen) -> Task<Message> {
        if screen == self.screen {
            return Task::none();
        }
        log::info!("U5: greeter screen {}", screen_name(&screen));
        publish_screen(&screen);
        let keep_message = matches!(screen, Screen::RecoveryKey { .. });
        let message = self.message.take();
        self.clear();
        if keep_message {
            self.message = message;
        }
        if !matches!(screen, Screen::RecoveryKey { .. }) {
            wipe_opt(&mut self.pending_login);
        }
        if matches!(screen, Screen::Hidden) {
            self.retry_at = None;
            // Someone logged in after all: the device did not go down.
            self.powering = false;
        }
        if !matches!(screen, Screen::FirstPassphrase(_)) {
            wipe_opt(&mut self.temporary);
        }
        if let Screen::RecoveryKey { key, .. } = &mut self.screen {
            service::wipe_string(key);
        }
        self.screen = screen;
        cosmic::widget::text_input::focus(first_field(&self.screen))
    }

    fn follow(&mut self) -> Task<Message> {
        // A form whose request is in flight stays put (`flow::Form`).
        if self.busy && self.screen.form().holds_while_busy {
            return Task::none();
        }
        let next = flow::next(&self.session, &self.accounts, &self.screen);
        self.go(next)
    }

    fn check_policy(&mut self) {
        self.seq += 1;
        self.policy = None;
        if self.first.is_empty() {
            return;
        }
        let name = match self.screen.form().policy_name {
            PolicyName::Typed => self.name.clone(),
            PolicyName::Account => match self.screen.account() {
                Some(a) => a.name.clone(),
                None => return,
            },
            PolicyName::None => return,
        };
        service::send(Command::Check { seq: self.seq, name, passphrase: self.first.clone() });
    }

    fn failed(&mut self, error: AccountError, id: Option<String>) {
        self.busy = false;
        service::wipe_string(&mut self.first);
        service::wipe_string(&mut self.second);
        wipe_opt(&mut self.temporary);
        self.message = Some(flow::message(error).to_string());
        if matches!(error, AccountError::WrongCredential | AccountError::Throttled) {
            if let Some(id) = id {
                service::send(Command::Attempts { id });
            }
        }
    }

    fn throttled(&self) -> Option<u64> {
        let at = self.retry_at?;
        let left = at.saturating_duration_since(Instant::now());
        (!left.is_zero()).then(|| left.as_secs().max(1))
    }

    fn submit(&mut self) -> Task<Message> {
        if self.busy || self.throttled().is_some() {
            return Task::none();
        }
        // U7: Enter on a form with a confirmation field still empty moves
        // there, so the keyboard alone fills the form.
        if self.screen.form().again_field.is_some()
            && !self.first.is_empty()
            && self.second.is_empty()
        {
            return cosmic::widget::text_input::focus(again_field(&self.screen));
        }
        // The forms submit exactly when their Continue is enabled
        // (`flow::can_continue`).
        match self.screen.clone() {
            Screen::Setup => {
                if self.name.trim().is_empty() {
                    self.message = Some(flow::message(AccountError::InvalidName).into());
                } else if self.form_complete() {
                    self.busy = true;
                    // Kept now, not from the reply: the fields may be gone
                    // by then.
                    self.pending_login = Some(self.first.clone());
                    service::send(Command::CreateFirst {
                        name: self.name.trim().to_string(),
                        passphrase: self.first.clone(),
                    });
                }
            }
            Screen::Passphrase(a) if !self.first.is_empty() => {
                self.busy = true;
                // U7: kept in case it is an admin's temporary passphrase.
                self.temporary = Some(self.first.clone());
                service::send(Command::Login { id: a.id, passphrase: self.first.clone() });
            }
            Screen::FirstPassphrase(a) if self.form_complete() => {
                let Some(temporary) = self.temporary.clone() else { return Task::none() };
                self.busy = true;
                self.pending_login = Some(self.first.clone());
                service::send(Command::SetFirst {
                    id: a.id,
                    temporary,
                    passphrase: self.first.clone(),
                });
            }
            Screen::Unlock(_) if !self.first.is_empty() => {
                self.busy = true;
                service::send(Command::Unlock { passphrase: self.first.clone() });
            }
            Screen::Recover(a) if self.form_complete() => {
                self.busy = true;
                self.pending_login = Some(self.first.clone());
                service::send(Command::Recover {
                    id: a.id,
                    key: self.recovery.clone(),
                    passphrase: self.first.clone(),
                });
            }
            Screen::RecoveryKey { .. } => return self.saved(),
            _ => {}
        }
        Task::none()
    }

    /// A new recovery key for `id`: shown once, keeping the passphrase just
    /// set to log in with after "I have saved it".
    fn show_key(&mut self, key: String, id: String) -> Task<Message> {
        let pending = self.pending_login.take();
        let task = self.go(Screen::RecoveryKey { key, id });
        self.pending_login = pending;
        task
    }

    /// "I have saved it": log in with the passphrase just set.
    fn saved(&mut self) -> Task<Message> {
        if self.busy {
            return Task::none();
        }
        let (Screen::RecoveryKey { id, .. }, Some(passphrase)) =
            (&self.screen, self.pending_login.clone())
        else {
            return Task::none();
        };
        self.busy = true;
        service::send(Command::Login { id: id.clone(), passphrase });
        Task::none()
    }

    fn on_event(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Accounts(accounts) => {
                self.accounts = accounts;
                return self.follow();
            }
            Event::Session(session) => {
                self.session = session;
                return self.follow();
            }
            // The passphrase kept at submit logs the account in once the key
            // is confirmed saved.
            Event::Created(Ok((id, key))) => return self.show_key(key, id),
            Event::Recovered(Ok(key)) => {
                let Screen::Recover(a) = self.screen.clone() else { return Task::none() };
                return self.show_key(key, a.id);
            }
            Event::FirstSet(Ok(key)) => {
                let Screen::FirstPassphrase(a) = self.screen.clone() else { return Task::none() };
                return self.show_key(key, a.id);
            }
            Event::FirstSet(Err(e)) => {
                wipe_opt(&mut self.pending_login);
                let id = match &self.screen {
                    Screen::FirstPassphrase(a) => Some(a.id.clone()),
                    _ => None,
                };
                self.failed(e, id);
            }
            Event::Created(Err(e)) => {
                wipe_opt(&mut self.pending_login);
                self.failed(e, None);
            }
            Event::Recovered(Err(e)) => {
                wipe_opt(&mut self.pending_login);
                let id = match &self.screen {
                    Screen::Recover(a) => Some(a.id.clone()),
                    _ => None,
                };
                service::wipe_string(&mut self.recovery);
                self.failed(e, id);
            }
            // U7: the admin's temporary passphrase, right: the account
            // chooses its own before anything else.
            Event::LoggedIn(Err(AccountError::MustChangePassphrase)) => {
                let Screen::Passphrase(a) = self.screen.clone() else { return Task::none() };
                let temporary = self.temporary.take();
                let task = self.go(Screen::FirstPassphrase(a));
                self.temporary = temporary;
                return task;
            }
            Event::LoggedIn(result) | Event::Unlocked(result) => match result {
                // The session state follows and hides the greeter.
                Ok(()) => {
                    self.busy = false;
                    wipe_opt(&mut self.temporary);
                    wipe_opt(&mut self.pending_login);
                }
                Err(e) => {
                    let id = match &self.screen {
                        Screen::Passphrase(a) | Screen::Unlock(a) => Some(a.id.clone()),
                        Screen::RecoveryKey { id, .. } => Some(id.clone()),
                        _ => None,
                    };
                    self.failed(e, id);
                }
            },
            Event::Checked { seq, result } if seq == self.seq => self.policy = Some(result),
            Event::Checked { .. } => {}
            Event::Attempts(seconds) => {
                self.retry_at =
                    (seconds > 0).then(|| Instant::now() + Duration::from_secs(seconds));
            }
            // Accepted: the device is going down; the buttons stay off until
            // it does (logging in still works if it never does).
            Event::Power(Ok(())) => {}
            Event::Power(Err(e)) => {
                log::warn!("F7: the greeter's power request was refused: {e:?}");
                self.powering = false;
                self.message = Some("The computer could not restart or shut down.".into());
            }
            Event::PowerButton => {
                // Where the band offers Shut Down at all (f7: never over a
                // recovery key not yet saved).
                if flow::shows_power(&self.screen) && !self.busy && !self.powering {
                    log::info!("F3: the power button; asking whether to shut down");
                    self.confirming_power = true;
                }
            }
            Event::Unavailable(why) => {
                log::warn!("U5: the accounts daemon is not reachable: {why}");
                self.message = Some("Accounts are not available. Try again shortly.".into());
            }
        }
        Task::none()
    }

    fn card<'a>(
        &'a self,
        title: impl Into<std::borrow::Cow<'a, str>> + 'a,
        body: Vec<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let mut col = column::with_capacity(body.len() + 2).spacing(14).width(Length::Fill);
        col = col.push(text::title3(title));
        for element in body {
            col = col.push(element);
        }
        if let Some(seconds) = self.throttled() {
            col = col.push(text::body(flow::wait_text(seconds)));
        } else if let Some(m) = &self.message {
            col = col.push(text::body(m.as_str()));
        }
        container(col)
            .padding(28)
            .width(Length::Fixed(CARD_WIDTH))
            .class(cosmic::style::Container::Card)
            .into()
    }

    fn secret<'a>(
        &self,
        placeholder: &'a str,
        value: &'a str,
        on: fn(String) -> Message,
        first: bool,
    ) -> Element<'a, Message> {
        let mut input = cosmic::widget::secure_input(placeholder, value, None, true).on_input(on);
        if first {
            input = input.id(first_field(&self.screen));
        }
        input.width(Length::Fill).into()
    }

    /// The confirmation field, with its own id so Enter can move to it.
    fn again<'a>(&self, value: &'a str) -> Element<'a, Message> {
        cosmic::widget::secure_input("The same passphrase again", value, None, true)
            .on_input(Message::Second)
            .id(again_field(&self.screen))
            .width(Length::Fill)
            .into()
    }

    /// The form's Continue: enabled only when `flow::can_continue` says the
    /// form can be submitted, and nothing is in flight or throttled.
    fn continue_button(&self) -> Element<'static, Message> {
        let ready = !self.busy && self.throttled().is_none() && self.form_complete();
        button::suggested("Continue").on_press_maybe(ready.then_some(Message::Submit)).into()
    }

    fn form_complete(&self) -> bool {
        flow::can_continue(
            &self.screen,
            &self.name,
            &self.recovery,
            &self.first,
            &self.second,
            matches!(self.policy, Some(Ok(()))),
        )
    }

    fn policy_line(&self) -> Option<Element<'_, Message>> {
        if self.first.is_empty() {
            return None;
        }
        let text_of = match self.policy {
            Some(Err(e)) => flow::message(e),
            Some(Ok(())) if !self.second.is_empty() && self.first != self.second => {
                "The passphrases differ."
            }
            Some(Ok(())) => "A good passphrase.",
            None => "Checking...",
        };
        Some(text::caption(text_of).into())
    }
}

fn screen_name(screen: &Screen) -> &'static str {
    match screen {
        Screen::Hidden => "hidden",
        Screen::Setup => "setup",
        Screen::RecoveryKey { .. } => "recovery-key",
        Screen::Users => "users",
        Screen::Passphrase(_) => "passphrase",
        Screen::Recover(_) => "recover",
        Screen::FirstPassphrase(_) => "first-passphrase",
        Screen::Unlock(_) => "unlock",
    }
}

impl Application for Greeter {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.Greeter";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        core.window.show_headerbar = false;
        core.window.content_container = false;
        core.window.sharp_corners = true;
        core.window.show_maximize = false;
        core.window.show_minimize = false;
        core.window.show_close = false;
        core.window.use_template = false;
        core.window.border_padding = Some(0);
        service::start();
        let greeter = Greeter {
            core,
            session: Session::Unknown,
            accounts: Vec::new(),
            screen: Screen::Hidden,
            name: String::new(),
            first: String::new(),
            second: String::new(),
            recovery: String::new(),
            message: None,
            policy: None,
            seq: 0,
            busy: false,
            retry_at: None,
            pending_login: None,
            temporary: None,
            powering: false,
            confirming_power: false,
        };
        (
            greeter,
            Task::future(async {
                if let Err(e) = winit_fuchsia_runtime::shell::request(
                    winit_fuchsia_runtime::shell::Request::WatchShellVisible,
                ) {
                    log::warn!("U5: could not watch visibility: {e}");
                }
                cosmic::Action::None
            }),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Service(event) => return self.on_event(event),
            Message::Shell(ShellEvent::ShellVisible(true)) => {
                return cosmic::widget::text_input::focus(first_field(&self.screen));
            }
            Message::Shell(_) => {}
            Message::Name(name) => {
                self.name = name;
                self.check_policy();
            }
            Message::First(value) => {
                self.first = value;
                self.message = None;
                self.check_policy();
            }
            Message::Second(value) => self.second = value,
            Message::Recovery(value) => self.recovery = value,
            Message::Pick(index) => {
                if let Some(account) = self.accounts.get(index).cloned() {
                    return self.go(Screen::Passphrase(account));
                }
            }
            Message::Submit => return self.submit(),
            Message::Back => {
                if self.busy {
                    return Task::none();
                }
                let target = match &self.screen {
                    Screen::Recover(a) => Screen::Passphrase(a.clone()),
                    Screen::RecoveryKey { id, .. } => {
                        if let Some(a) = self.accounts.iter().find(|a| a.id == *id).cloned() {
                            Screen::Passphrase(a)
                        } else if self.accounts.len() == 1 {
                            Screen::Passphrase(self.accounts[0].clone())
                        } else {
                            Screen::Users
                        }
                    }
                    _ => Screen::Users,
                };
                return self.go(target);
            }
            Message::Forgot => {
                if self.busy {
                    return Task::none();
                }
                if let Screen::Passphrase(a) = self.screen.clone() {
                    return self.go(Screen::Recover(a));
                }
            }
            Message::Saved => return self.saved(),
            Message::Power(restart) => {
                // Not while a login is in flight: a restart then would end
                // the session the login is starting.
                if !self.busy && !self.powering && flow::shows_power(&self.screen) {
                    self.powering = true;
                    service::send(Command::Power { restart });
                }
            }
            Message::PowerConfirm(shut_down) => {
                self.confirming_power = false;
                if shut_down {
                    return self.update(Message::Power(false));
                }
            }
            Message::Escape if self.confirming_power => self.confirming_power = false,
            Message::Escape => {
                if matches!(self.screen, Screen::Passphrase(_) | Screen::Unlock(_)) {
                    service::wipe_string(&mut self.first);
                    self.message = None;
                }
                return cosmic::widget::text_input::focus(first_field(&self.screen));
            }
            Message::Tick => {
                if self.retry_at.is_some_and(|at| Instant::now() >= at) {
                    self.retry_at = None;
                    self.message = None;
                }
            }
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        use cosmic::iced::keyboard::key::Named;
        use cosmic::iced::keyboard::{Event as KeyEvent, Key};
        let mut subs = vec![
            Subscription::run(service::events).map(Message::Service),
            Subscription::run(winit_fuchsia_runtime::shell::events).map(Message::Shell),
            cosmic::iced::event::listen_with(|event, _, _| match event {
                cosmic::iced::Event::Keyboard(KeyEvent::KeyPressed {
                    key: Key::Named(Named::Enter),
                    ..
                }) => Some(Message::Submit),
                cosmic::iced::Event::Keyboard(KeyEvent::KeyPressed {
                    key: Key::Named(Named::Escape),
                    ..
                }) => Some(Message::Escape),
                _ => None,
            }),
        ];
        if self.retry_at.is_some() {
            subs.push(cosmic::iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick));
        }
        Subscription::batch(subs)
    }

    fn view(&self) -> Element<'_, Message> {
        let content: Element<'_, Message> = match &self.screen {
            Screen::Hidden => {
                cosmic::widget::Space::new().width(Length::Fill).height(Length::Fill).into()
            }
            Screen::Setup => {
                let mut body = vec![
                    text::body("Create the administrator account for this computer.").into(),
                    cosmic::widget::text_input("Your name", &self.name)
                        .id(first_field(&self.screen))
                        .on_input(Message::Name)
                        .width(Length::Fill)
                        .into(),
                    self.secret(
                        "Passphrase (12 characters or more)",
                        &self.first,
                        Message::First,
                        false,
                    ),
                    self.again(&self.second),
                ];
                if let Some(line) = self.policy_line() {
                    body.push(line);
                }
                body.push(self.continue_button().into());
                self.card("Welcome to Camellia", body)
            }
            Screen::RecoveryKey { key, .. } => {
                let mut actions = cosmic::widget::row::with_capacity(2).spacing(12);
                actions = actions.push(
                    button::suggested("I have saved it")
                        .on_press_maybe((!self.busy).then_some(Message::Saved)),
                );
                if self.message.is_some() {
                    actions = actions.push(
                        button::text("Sign in manually")
                            .on_press_maybe((!self.busy).then_some(Message::Back)),
                    );
                }
                self.card(
                    "Your recovery key",
                    vec![
                        text::body(
                            "If you forget your passphrase, this key is the only way back into \
                             your files. Write it down and keep it somewhere safe. It is shown \
                             once.",
                        )
                        .into(),
                        text::title3(key.as_str()).font(cosmic::font::mono()).into(),
                        actions.into(),
                    ],
                )
            }
            Screen::Users => {
                let mut list = column::with_capacity(self.accounts.len()).spacing(6);
                for (i, account) in self.accounts.iter().enumerate() {
                    // U7: initials beside each name.
                    let label = cosmic::widget::row::with_capacity(2)
                        .spacing(12)
                        .align_y(Alignment::Center)
                        .push(avatar_badge(&account.name, &account.id))
                        .push(text::body(account.name.as_str()));
                    list = list.push(
                        button::custom(label)
                            .class(cosmic::theme::Button::Standard)
                            .on_press(Message::Pick(i))
                            .width(Length::Fill),
                    );
                }
                self.card("Choose an account", vec![list.into()])
            }
            Screen::Passphrase(a) => {
                let mut body = vec![self.secret("Passphrase", &self.first, Message::First, true)];
                let mut actions = cosmic::widget::row::with_capacity(2).spacing(12);
                if self.accounts.len() > 1 {
                    actions = actions.push(
                        button::text("Other account")
                            .on_press_maybe((!self.busy).then_some(Message::Back)),
                    );
                }
                actions = actions.push(
                    button::text("Forgot passphrase?")
                        .on_press_maybe((!self.busy).then_some(Message::Forgot)),
                );
                body.push(actions.into());
                self.card(a.name.as_str(), body)
            }
            Screen::Recover(a) => {
                let mut body = vec![
                    text::body("Enter your recovery key and choose a new passphrase.").into(),
                    cosmic::widget::text_input("Recovery key", &self.recovery)
                        .id(first_field(&self.screen))
                        .on_input(Message::Recovery)
                        .width(Length::Fill)
                        .into(),
                    self.secret("New passphrase", &self.first, Message::First, false),
                    self.again(&self.second),
                ];
                if let Some(line) = self.policy_line() {
                    body.push(line);
                }
                body.push(
                    cosmic::widget::row::with_capacity(2)
                        .spacing(12)
                        .push(
                            button::text("Back")
                                .on_press_maybe((!self.busy).then_some(Message::Back)),
                        )
                        .push(self.continue_button())
                        .into(),
                );
                self.card(a.name.as_str(), body)
            }
            Screen::FirstPassphrase(a) => {
                let mut body = vec![
                    text::body(
                        "Choose your own passphrase. The one you were given stops working, \
                         and you will be shown your recovery key.",
                    )
                    .into(),
                    self.secret(
                        "Your passphrase (12 characters or more)",
                        &self.first,
                        Message::First,
                        true,
                    ),
                    self.again(&self.second),
                ];
                if let Some(line) = self.policy_line() {
                    body.push(line);
                }
                body.push(self.continue_button().into());
                self.card(format!("Welcome, {}", a.name), body)
            }
            Screen::Unlock(a) => self.card(
                a.name.as_str(),
                vec![
                    text::body("This computer is locked.").into(),
                    self.secret("Passphrase", &self.first, Message::First, true),
                ],
            ),
        };
        // F7: Restart and Shut Down in the bottom-right corner while nobody
        // is logged in; an empty band of the same height on top keeps the
        // card centred on the display.
        let band = |inner: Element<'static, Message>| {
            container(inner).width(Length::Fill).height(Length::Fixed(POWER_BAND)).padding(16)
        };
        let power: Element<'_, Message> = if self.confirming_power
            && flow::shows_power(&self.screen)
        {
            // F3: the power button asks before powering off.
            band(
                cosmic::widget::row::with_capacity(4)
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .push(cosmic::widget::Space::new().width(Length::Fill))
                    .push(text::body("Shut down now?"))
                    .push(button::text("Cancel").on_press(Message::PowerConfirm(false)))
                    .push(
                        button::destructive("Shut Down")
                            .leading_icon(cosmic::widget::icon::from_name(
                                "system-shutdown-symbolic",
                            ))
                            .on_press(Message::PowerConfirm(true)),
                    )
                    .into(),
            )
            .into()
        } else if flow::shows_power(&self.screen) {
            let action = |icon: &'static str, label: &'static str, restart: bool| {
                let mut b = button::text(label).leading_icon(cosmic::widget::icon::from_name(icon));
                if !self.busy && !self.powering {
                    b = b.on_press(Message::Power(restart));
                }
                b
            };
            band(
                cosmic::widget::row::with_capacity(3)
                    .spacing(8)
                    .push(cosmic::widget::Space::new().width(Length::Fill))
                    .push(action("system-reboot-symbolic", "Restart", true))
                    .push(action("system-shutdown-symbolic", "Shut Down", false))
                    .into(),
            )
            .into()
        } else {
            band(cosmic::widget::Space::new().into()).into()
        };
        // Opaque, full screen: nothing of the session shows through.
        container(
            column::with_capacity(3)
                .push(band(cosmic::widget::Space::new().into()))
                .push(
                    container(content)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center),
                )
                .push(power),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .class(opaque())
        .into()
    }
}

/// `root/greeter/screen`: what the greeter shows, for a test to wait on
/// before it types (keys sent to a screen not yet built go nowhere).
fn publish_screen(screen: &Screen) {
    static SCREEN: std::sync::OnceLock<fuchsia_inspect::StringProperty> =
        std::sync::OnceLock::new();
    let property = SCREEN.get_or_init(|| {
        let root = fuchsia_inspect::component::inspector().root();
        let node = root.create_child("greeter");
        let property = node.create_string("screen", "hidden");
        root.record(node);
        property
    });
    fuchsia_inspect::Property::set(property, screen_name(screen));
}

/// U7: an account's initials on its colour (`camellia_session_client::avatar`).
fn avatar_badge<'a>(name: &str, id: &str) -> Element<'a, Message> {
    const SIZE: f32 = 32.0;
    let (initials, [r, g, b]) = camellia_session_client::avatar(name, id);
    let fill = cosmic::iced::Color::from_rgb(r, g, b);
    container(text::body(initials))
        .width(Length::Fixed(SIZE))
        .height(Length::Fixed(SIZE))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .class(cosmic::style::Container::custom(move |_| cosmic::iced::widget::container::Style {
            text_color: Some(cosmic::iced::Color::WHITE),
            background: Some(cosmic::iced::Background::Color(fill)),
            border: cosmic::iced::Border { radius: (SIZE / 2.0).into(), ..Default::default() },
            ..Default::default()
        }))
        .into()
}

/// The theme's background colour at full opacity, whatever the theme's
/// translucency: nothing of the session may show through the curtain.
fn opaque() -> cosmic::style::Container<'static> {
    cosmic::style::Container::custom(|theme| {
        let surface = theme.cosmic().background(theme.transparent);
        let mut colour = cosmic::iced::Color::from(surface.base);
        colour.a = 1.0;
        cosmic::iced::widget::container::Style {
            text_color: Some(cosmic::iced::Color::from(surface.on)),
            background: Some(cosmic::iced::Background::Color(colour)),
            ..Default::default()
        }
    })
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_greeter"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_greeter starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    let (width, height) = winit_fuchsia_runtime::initial_logical_size().unwrap_or((1280.0, 800.0));
    let settings =
        Settings::default().size(cosmic::iced::Size::new(width.max(1.0), height.max(1.0)));
    cosmic::app::run::<Greeter>(settings, ())?;
    Ok(())
}
