// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! U7: Settings > Accounts (u7_accounts_in_settings.md §3.3).
//!
//! Everyone manages themselves -- name, passphrase, recovery key -- and an
//! admin also the account list: add, remove, change role. Every change is a
//! form in a dialog; [`Accounts::update`] turns a submitted form into one
//! [`Request`] for the caller to send to `camellia.accounts.AccountManager`.
//! Pure: no FIDL here, so the gates are unit-tested. The daemon enforces
//! every rule (admin re-confirmation, the last admin, the policy); a form's
//! gate only keeps an obviously incomplete one from being sent.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{button, column, container, row, settings, text};
use fidl_camellia_accounts::AccountError;

/// One account in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub admin: bool,
    /// Added by an admin and not logged in yet.
    pub must_change: bool,
}

/// Overwrite a secret string's bytes in place before clearing so passphrases
/// and recovery keys do not linger in freed heap memory.
fn wipe_string(s: &mut String) {
    // SAFETY: `as_bytes_mut` writes valid UTF-8 (all NUL bytes) via volatile
    // stores so the compiler cannot elide the wipe before `clear()`.
    unsafe {
        for b in s.as_bytes_mut() {
            std::ptr::write_volatile(b, 0);
        }
    }
    s.clear();
}

/// An open dialog's fields. Custom `Debug` redacts every secret field so a
/// log or panic never prints passphrases.
#[derive(Clone, PartialEq, Eq)]
pub enum Form {
    /// Your own passphrase.
    Passphrase { current: String, new: String, again: String },
    /// A new recovery key for yourself.
    RecoveryKey { passphrase: String },
    /// Admin: add an account with a temporary passphrase.
    Add { name: String, admin: bool, temporary: String, again: String, admin_passphrase: String },
    /// Admin: remove an account (crypto-shred).
    Remove { id: String, name: String, admin_passphrase: String },
    /// Admin: make an account an admin, or not.
    Role { id: String, name: String, admin: bool, admin_passphrase: String },
}

impl std::fmt::Debug for Form {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Form::Passphrase { .. } => f.write_str("Form::Passphrase { [REDACTED] }"),
            Form::RecoveryKey { .. } => f.write_str("Form::RecoveryKey { [REDACTED] }"),
            Form::Add { name, admin, .. } => f
                .debug_struct("Form::Add")
                .field("name", name)
                .field("admin", admin)
                .finish_non_exhaustive(),
            Form::Remove { id, name, .. } => f
                .debug_struct("Form::Remove")
                .field("id", id)
                .field("name", name)
                .finish_non_exhaustive(),
            Form::Role { id, name, admin, .. } => f
                .debug_struct("Form::Role")
                .field("id", id)
                .field("name", name)
                .field("admin", admin)
                .finish_non_exhaustive(),
        }
    }
}

/// Which text field a keystroke is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Current,
    New,
    Again,
    AdminPassphrase,
}

#[derive(Clone)]
pub enum Msg {
    /// Your name, as typed.
    Name(String),
    SaveName,
    Open(Form),
    Cancel,
    Field(Field, String),
    /// The Add form's role.
    AddAdmin(bool),
    Submit,
    /// A request's answer: a recovery key to show, or an error to say.
    Done(Result<Option<String>, String>),
    /// The new recovery key has been written down.
    KeySaved,
}

impl std::fmt::Debug for Msg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Msg::Name(n) => f.debug_tuple("Msg::Name").field(n).finish(),
            Msg::SaveName => f.write_str("Msg::SaveName"),
            Msg::Open(form) => f.debug_tuple("Msg::Open").field(form).finish(),
            Msg::Cancel => f.write_str("Msg::Cancel"),
            Msg::Field(Field::Name, v) => {
                f.debug_tuple("Msg::Field").field(&Field::Name).field(v).finish()
            }
            Msg::Field(which, _) => {
                f.debug_tuple("Msg::Field").field(which).field(&"[REDACTED]").finish()
            }
            Msg::AddAdmin(a) => f.debug_tuple("Msg::AddAdmin").field(a).finish(),
            Msg::Submit => f.write_str("Msg::Submit"),
            Msg::Done(Ok(Some(_))) => f.write_str("Msg::Done(Ok(Some([REDACTED])))"),
            Msg::Done(Ok(None)) => f.write_str("Msg::Done(Ok(None))"),
            Msg::Done(Err(e)) => f.debug_tuple("Msg::Done").field(&Err::<(), _>(e)).finish(),
            Msg::KeySaved => f.write_str("Msg::KeySaved"),
        }
    }
}

/// What to ask `AccountManager` for. Custom `Debug` redacts every secret.
#[derive(Clone, PartialEq, Eq)]
pub enum Request {
    SetName(String),
    ChangePassphrase { old: String, new: String },
    NewRecoveryKey { passphrase: String },
    Create { name: String, admin: bool, temporary: String, admin_passphrase: String },
    Remove { id: String, admin_passphrase: String },
    SetRole { id: String, admin: bool, admin_passphrase: String },
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Request::SetName(n) => f.debug_tuple("Request::SetName").field(n).finish(),
            Request::ChangePassphrase { .. } => {
                f.write_str("Request::ChangePassphrase { [REDACTED] }")
            }
            Request::NewRecoveryKey { .. } => f.write_str("Request::NewRecoveryKey { [REDACTED] }"),
            Request::Create { name, admin, .. } => f
                .debug_struct("Request::Create")
                .field("name", name)
                .field("admin", admin)
                .finish_non_exhaustive(),
            Request::Remove { id, .. } => {
                f.debug_struct("Request::Remove").field("id", id).finish_non_exhaustive()
            }
            Request::SetRole { id, admin, .. } => f
                .debug_struct("Request::SetRole")
                .field("id", id)
                .field("admin", admin)
                .finish_non_exhaustive(),
        }
    }
}

impl Form {
    /// Whether the form is complete enough to send. Not the policy -- the
    /// daemon's -- only what is plainly missing or mistyped.
    pub fn ready(&self) -> bool {
        match self {
            Form::Passphrase { current, new, again } => {
                !current.is_empty() && !new.is_empty() && new == again && new != current
            }
            Form::RecoveryKey { passphrase } => !passphrase.is_empty(),
            Form::Add { name, temporary, again, admin_passphrase, .. } => {
                !name.trim().is_empty()
                    && !temporary.is_empty()
                    && temporary == again
                    && !admin_passphrase.is_empty()
            }
            Form::Remove { admin_passphrase, .. } | Form::Role { admin_passphrase, .. } => {
                !admin_passphrase.is_empty()
            }
        }
    }

    fn request(&self) -> Request {
        match self.clone() {
            Form::Passphrase { current, new, .. } => {
                Request::ChangePassphrase { old: current, new }
            }
            Form::RecoveryKey { passphrase } => Request::NewRecoveryKey { passphrase },
            Form::Add { name, admin, temporary, admin_passphrase, .. } => Request::Create {
                name: name.trim().to_string(),
                admin,
                temporary,
                admin_passphrase,
            },
            Form::Remove { id, admin_passphrase, .. } => Request::Remove { id, admin_passphrase },
            Form::Role { id, admin, admin_passphrase, .. } => {
                Request::SetRole { id, admin, admin_passphrase }
            }
        }
    }

    fn field(&mut self, which: Field) -> Option<&mut String> {
        match (self, which) {
            (Form::Passphrase { current, .. }, Field::Current) => Some(current),
            (Form::Passphrase { new, .. }, Field::New) => Some(new),
            (Form::Passphrase { again, .. }, Field::Again) => Some(again),
            (Form::RecoveryKey { passphrase }, Field::Current) => Some(passphrase),
            (Form::Add { name, .. }, Field::Name) => Some(name),
            (Form::Add { temporary, .. }, Field::New) => Some(temporary),
            (Form::Add { again, .. }, Field::Again) => Some(again),
            (
                Form::Add { admin_passphrase, .. }
                | Form::Remove { admin_passphrase, .. }
                | Form::Role { admin_passphrase, .. },
                Field::AdminPassphrase,
            ) => Some(admin_passphrase),
            _ => None,
        }
    }

    /// After a refusal or close: every secret is zeroed in place.
    fn clear_secrets(&mut self) {
        match self {
            Form::Passphrase { current, new, again } => {
                wipe_string(current);
                wipe_string(new);
                wipe_string(again);
            }
            Form::RecoveryKey { passphrase } => wipe_string(passphrase),
            Form::Add { temporary, again, admin_passphrase, .. } => {
                wipe_string(temporary);
                wipe_string(again);
                wipe_string(admin_passphrase);
            }
            Form::Remove { admin_passphrase, .. } | Form::Role { admin_passphrase, .. } => {
                wipe_string(admin_passphrase);
            }
        }
    }
}

/// The page's state.
#[derive(Default)]
pub struct Accounts {
    /// The logged-in account's id and role.
    pub me: Option<camellia_session_client::Account>,
    pub list: Vec<Row>,
    /// Your name as typed; `None` until edited (the list's shows).
    name: Option<String>,
    pub form: Option<Form>,
    /// The last refusal, shown in the open dialog (or on the page).
    error: Option<String>,
    busy: bool,
    /// A new recovery key, shown once in its own dialog.
    key: Option<String>,
}

impl Accounts {
    fn mine(&self) -> Option<&Row> {
        let me = self.me.as_ref()?;
        self.list.iter().find(|r| r.id == me.id)
    }

    pub fn admin(&self) -> bool {
        self.me.as_ref().is_some_and(|m| m.admin)
    }

    /// The name field: as typed, or the account's.
    fn name(&self) -> &str {
        self.name.as_deref().or_else(|| self.mine().map(|r| r.name.as_str())).unwrap_or("")
    }

    /// A message in; at most one request out.
    pub fn update(&mut self, msg: Msg) -> Option<Request> {
        match msg {
            Msg::Name(name) => self.name = Some(name),
            Msg::SaveName => {
                let name = self.name.take()?.trim().to_string();
                if !name.is_empty() && Some(name.as_str()) != self.mine().map(|r| r.name.as_str()) {
                    self.busy = true;
                    return Some(Request::SetName(name));
                }
            }
            Msg::Open(form) => {
                self.form = Some(form);
                self.error = None;
            }
            Msg::Cancel => {
                if let Some(mut form) = self.form.take() {
                    form.clear_secrets();
                }
                self.error = None;
            }
            Msg::Field(which, value) => {
                if let Some(field) = self.form.as_mut().and_then(|f| f.field(which)) {
                    *field = value;
                }
            }
            Msg::AddAdmin(on) => {
                if let Some(Form::Add { admin, .. }) = self.form.as_mut() {
                    *admin = on;
                }
            }
            Msg::Submit => {
                let form = self.form.as_ref()?;
                if self.busy || !form.ready() {
                    return None;
                }
                self.busy = true;
                self.error = None;
                return Some(form.request());
            }
            Msg::Done(Ok(key)) => {
                self.busy = false;
                if let Some(mut form) = self.form.take() {
                    form.clear_secrets();
                }
                self.error = None;
                if let Some(mut old_key) = self.key.take() {
                    wipe_string(&mut old_key);
                }
                self.key = key;
            }
            Msg::Done(Err(e)) => {
                self.busy = false;
                self.error = Some(e);
                if let Some(form) = self.form.as_mut() {
                    form.clear_secrets();
                }
            }
            Msg::KeySaved => {
                if let Some(mut key) = self.key.take() {
                    wipe_string(&mut key);
                }
            }
        }
        None
    }

    pub fn view(&self) -> Element<'_, Msg> {
        let spacing = cosmic::theme::spacing();
        let mut col = column::with_capacity(3).spacing(spacing.space_m);

        let mut you = settings::section().title("You");
        let name_row = row::with_capacity(2)
            .spacing(spacing.space_xs)
            .align_y(Alignment::Center)
            .push(
                cosmic::widget::text_input("Your name", self.name())
                    .on_input(Msg::Name)
                    .on_submit(|_| Msg::SaveName)
                    .width(Length::Fixed(220.0)),
            )
            .push(button::standard("Save").on_press(Msg::SaveName));
        let title = self.mine().map(|r| r.name.clone()).unwrap_or_default();
        you = you.add(
            settings::item::builder(title.clone())
                .description(if self.admin() { "Administrator" } else { "Standard account" })
                .icon(avatar(&title, self.me.as_ref().map_or("", |m| m.id.as_str())))
                .control(name_row),
        );
        you = you.add(
            settings::item::builder("Passphrase")
                .description("What you type to log in and to unlock the screen.")
                .control(button::standard("Change...").on_press(Msg::Open(Form::Passphrase {
                    current: String::new(),
                    new: String::new(),
                    again: String::new(),
                }))),
        );
        you = you.add(
            settings::item::builder("Recovery key")
                .description(
                    "The only way back into your files if you forget your passphrase. A new \
                     one replaces the old.",
                )
                .control(
                    button::standard("New key...")
                        .on_press(Msg::Open(Form::RecoveryKey { passphrase: String::new() })),
                ),
        );
        col = col.push(you);

        if self.admin() {
            let mut list = settings::section().title("Accounts");
            for r in &self.list {
                let mine = self.me.as_ref().is_some_and(|m| m.id == r.id);
                let mut what = vec![if r.admin { "Administrator" } else { "Standard" }];
                if mine {
                    what.push("you");
                }
                if r.must_change {
                    what.push("has not logged in yet");
                }
                let item = settings::item::builder(r.name.clone())
                    .description(what.join(", "))
                    .icon(avatar(&r.name, &r.id));
                // Not offered for yourself (the daemon refuses it anyway).
                let controls: Element<'_, Msg> = if mine {
                    text::caption("").into()
                } else {
                    row::with_capacity(2)
                        .spacing(spacing.space_xs)
                        .push(
                            button::standard(if r.admin { "Make standard" } else { "Make admin" })
                                .on_press(Msg::Open(Form::Role {
                                    id: r.id.clone(),
                                    name: r.name.clone(),
                                    admin: !r.admin,
                                    admin_passphrase: String::new(),
                                })),
                        )
                        .push(button::destructive("Remove...").on_press(Msg::Open(Form::Remove {
                            id: r.id.clone(),
                            name: r.name.clone(),
                            admin_passphrase: String::new(),
                        })))
                        .into()
                };
                list = list.add(item.control(controls));
            }
            list = list.add(settings::item::builder("Add an account").control(
                button::standard("Add...").on_press(Msg::Open(Form::Add {
                    name: String::new(),
                    admin: false,
                    temporary: String::new(),
                    again: String::new(),
                    admin_passphrase: String::new(),
                })),
            ));
            col = col.push(list);
        }
        if self.form.is_none() {
            if let Some(e) = &self.error {
                col = col.push(text::body(e.clone()));
            }
        }
        col.into()
    }

    /// The open form's dialog, or the new recovery key's.
    pub fn dialog(&self) -> Option<Element<'_, Msg>> {
        if let Some(key) = &self.key {
            return Some(
                cosmic::widget::dialog()
                    .title("Your new recovery key")
                    .body(
                        "Write it down and keep it somewhere safe. It is shown once; the old one \
                         no longer works.",
                    )
                    .control(text::title3(key.clone()).font(cosmic::font::mono()))
                    .primary_action(button::suggested("I have saved it").on_press(Msg::KeySaved))
                    .into(),
            );
        }
        let form = self.form.as_ref()?;
        let secret = |placeholder: &'static str, value: &str, which: Field| -> Element<'_, Msg> {
            cosmic::widget::secure_input(placeholder, value.to_string(), None, true)
                .on_input(move |v| Msg::Field(which, v))
                .on_submit(|_| Msg::Submit)
                .width(Length::Fill)
                .into()
        };
        let (title, body, controls, action): (String, String, Vec<Element<'_, Msg>>, &str) =
            match form {
                Form::Passphrase { current, new, again } => (
                    "Change your passphrase".into(),
                    "12 characters or more.".into(),
                    vec![
                        secret("Current passphrase", current, Field::Current),
                        secret("New passphrase", new, Field::New),
                        secret("The same passphrase again", again, Field::Again),
                    ],
                    "Change",
                ),
                Form::RecoveryKey { passphrase } => (
                    "A new recovery key".into(),
                    "Your old recovery key will stop working.".into(),
                    vec![secret("Your passphrase", passphrase, Field::Current)],
                    "Make a new key",
                ),
                Form::Add { name, admin, temporary, again, admin_passphrase } => (
                    "Add an account".into(),
                    "Give them a temporary passphrase. At their first login they choose their \
                     own and get their recovery key; you never see it."
                        .into(),
                    vec![
                        cosmic::widget::text_input("Name", name.clone())
                            .on_input(|v| Msg::Field(Field::Name, v))
                            .width(Length::Fill)
                            .into(),
                        row::with_capacity(2)
                            .spacing(8)
                            .align_y(Alignment::Center)
                            .push(text::body("Administrator"))
                            .push(cosmic::widget::toggler(*admin).on_toggle(Msg::AddAdmin))
                            .into(),
                        secret("Temporary passphrase", temporary, Field::New),
                        secret("The same passphrase again", again, Field::Again),
                        secret(
                            "Your passphrase, to confirm",
                            admin_passphrase,
                            Field::AdminPassphrase,
                        ),
                    ],
                    "Add",
                ),
                Form::Remove { name, admin_passphrase, .. } => (
                    format!("Remove {name}?"),
                    format!(
                        "{name}'s files will be destroyed and cannot be recovered. This cannot be \
                         undone."
                    ),
                    vec![secret(
                        "Your passphrase, to confirm",
                        admin_passphrase,
                        Field::AdminPassphrase,
                    )],
                    "Remove",
                ),
                Form::Role { name, admin, admin_passphrase, .. } => (
                    if *admin {
                        format!("Make {name} an administrator?")
                    } else {
                        format!("Make {name} a standard account?")
                    },
                    if *admin {
                        "Administrators manage every account and the display settings.".into()
                    } else {
                        "They will manage only their own account.".into()
                    },
                    vec![secret(
                        "Your passphrase, to confirm",
                        admin_passphrase,
                        Field::AdminPassphrase,
                    )],
                    "Change",
                ),
            };
        let mut fields = column::with_capacity(controls.len() + 1).spacing(10);
        for c in controls {
            fields = fields.push(c);
        }
        if let Some(e) = &self.error {
            fields = fields.push(text::body(e.clone()));
        }
        let go = if matches!(form, Form::Remove { .. }) {
            button::destructive(action)
        } else {
            button::suggested(action)
        };
        let go = if form.ready() && !self.busy { go.on_press(Msg::Submit) } else { go };
        Some(
            cosmic::widget::dialog()
                .title(title)
                .body(body)
                .control(container(fields).width(Length::Fixed(380.0)))
                .primary_action(go)
                .secondary_action(button::standard("Cancel").on_press(Msg::Cancel))
                .into(),
        )
    }
}

/// The daemon's refusals, in words: the shared table.
pub fn error_text(e: AccountError) -> String {
    camellia_session_client::error_text(e).to_string()
}

/// U7: an account's initials on its colour (`camellia_session_client::avatar`).
fn avatar<'a>(name: &str, id: &str) -> Element<'a, Msg> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn me(id: &str, admin: bool) -> Option<camellia_session_client::Account> {
        Some(camellia_session_client::Account { id: id.into(), admin })
    }

    fn page() -> Accounts {
        Accounts {
            me: me("a", true),
            list: vec![
                Row { id: "a".into(), name: "Anna".into(), admin: true, must_change: false },
                Row { id: "b".into(), name: "Bob".into(), admin: false, must_change: true },
            ],
            ..Default::default()
        }
    }

    fn typed(p: &mut Accounts, which: Field, value: &str) {
        assert_eq!(p.update(Msg::Field(which, value.into())), None);
    }

    #[test]
    fn a_passphrase_change_needs_the_old_and_the_new_twice_and_different() {
        let mut p = page();
        p.update(Msg::Open(Form::Passphrase {
            current: String::new(),
            new: String::new(),
            again: String::new(),
        }));
        typed(&mut p, Field::Current, "old passphrase here");
        typed(&mut p, Field::New, "new passphrase here");
        assert_eq!(p.update(Msg::Submit), None, "not twice yet");
        typed(&mut p, Field::Again, "new passphrase herE");
        assert_eq!(p.update(Msg::Submit), None, "they differ");
        typed(&mut p, Field::Again, "new passphrase here");
        assert_eq!(
            p.update(Msg::Submit),
            Some(Request::ChangePassphrase {
                old: "old passphrase here".into(),
                new: "new passphrase here".into()
            })
        );
        assert_eq!(p.update(Msg::Submit), None, "one at a time");
    }

    #[test]
    fn the_same_passphrase_is_no_change() {
        let f = Form::Passphrase {
            current: "x".repeat(12),
            new: "x".repeat(12),
            again: "x".repeat(12),
        };
        assert!(!f.ready());
    }

    #[test]
    fn adding_needs_a_name_the_temporary_twice_and_the_admin_passphrase() {
        let mut p = page();
        p.update(Msg::Open(Form::Add {
            name: String::new(),
            admin: false,
            temporary: String::new(),
            again: String::new(),
            admin_passphrase: String::new(),
        }));
        typed(&mut p, Field::Name, "  Carol  ");
        typed(&mut p, Field::New, "temporary passphrase");
        typed(&mut p, Field::Again, "temporary passphrase");
        assert_eq!(p.update(Msg::Submit), None, "no admin passphrase");
        p.update(Msg::AddAdmin(true));
        typed(&mut p, Field::AdminPassphrase, "anna's passphrase");
        assert_eq!(
            p.update(Msg::Submit),
            Some(Request::Create {
                name: "Carol".into(),
                admin: true,
                temporary: "temporary passphrase".into(),
                admin_passphrase: "anna's passphrase".into(),
            })
        );
    }

    #[test]
    fn a_refusal_keeps_the_dialog_and_forgets_its_secrets() {
        let mut p = page();
        p.update(Msg::Open(Form::Remove {
            id: "b".into(),
            name: "Bob".into(),
            admin_passphrase: String::new(),
        }));
        typed(&mut p, Field::AdminPassphrase, "a wrong one");
        assert_eq!(
            p.update(Msg::Submit),
            Some(Request::Remove { id: "b".into(), admin_passphrase: "a wrong one".into() })
        );
        p.update(Msg::Done(Err(error_text(AccountError::WrongCredential))));
        assert_eq!(
            p.form,
            Some(Form::Remove {
                id: "b".into(),
                name: "Bob".into(),
                admin_passphrase: String::new()
            })
        );
        assert_eq!(p.error.as_deref(), Some("That is not the right passphrase."));
    }

    #[test]
    fn a_new_recovery_key_is_shown_until_it_is_saved() {
        let mut p = page();
        p.update(Msg::Open(Form::RecoveryKey { passphrase: String::new() }));
        typed(&mut p, Field::Current, "anna's passphrase");
        assert!(p.update(Msg::Submit).is_some());
        p.update(Msg::Done(Ok(Some("ABCD-EFGH".into()))));
        assert_eq!(p.form, None);
        assert_eq!(p.key.as_deref(), Some("ABCD-EFGH"));
        p.update(Msg::KeySaved);
        assert_eq!(p.key, None);
    }

    #[test]
    fn a_name_is_saved_only_when_it_changed() {
        let mut p = page();
        assert_eq!(p.name(), "Anna");
        p.update(Msg::Name("Anna".into()));
        assert_eq!(p.update(Msg::SaveName), None);
        p.update(Msg::Name(" Anna Lopez ".into()));
        assert_eq!(p.update(Msg::SaveName), Some(Request::SetName("Anna Lopez".into())));
    }

    #[test]
    fn only_an_admin_manages_the_list() {
        let mut p = page();
        assert!(p.admin());
        p.me = me("b", false);
        assert!(!p.admin());
    }

    #[test]
    fn debug_formatting_redacts_all_secrets() {
        let secret = "super-secret-passphrase-1234";
        let f =
            Form::Passphrase { current: secret.into(), new: secret.into(), again: secret.into() };
        assert!(!format!("{f:?}").contains(secret));
        let m = Msg::Field(Field::Current, secret.into());
        assert!(!format!("{m:?}").contains(secret));
        let done = Msg::Done(Ok(Some(secret.into())));
        assert!(!format!("{done:?}").contains(secret));
        let r = Request::ChangePassphrase { old: secret.into(), new: secret.into() };
        assert!(!format!("{r:?}").contains(secret));
    }
}
