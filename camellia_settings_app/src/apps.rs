// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P7/P7b: Settings > Apps (documentation/p7b_apps_and_grants.md §1.4).
//! Every app this account runs: its details, the file types it opens with
//! the default for each, its permissions as switches, Restart after a
//! change, and Uninstall or Remove update. Pure: each [`Request`] is sent by
//! the caller (`camellia.apps.Permissions`, `AppRestarter`,
//! `StoreInstaller`; `camellia.settings.AssociationsManager`).

use std::collections::{BTreeMap, BTreeSet};

use cosmic::Element;
use cosmic::iced::Length;
use cosmic::widget::{button, column, row, settings, text, toggler};

/// One permission of one app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    pub name: String,
    /// "Read your Music".
    pub title: String,
    /// The app's reason.
    pub reason: String,
    pub granted: bool,
}

/// A permission row's description: the app's reason, and (SEC3 §8) for
/// the panel applet, when a change takes effect.
pub fn describe(p: &Permission) -> String {
    if p.name == camellia_apps::permissions::PANEL_APPLET {
        format!("{} Takes effect when you next log in.", p.reason)
    } else {
        p.reason.clone()
    }
}

/// What removing an app means for this account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    None,
    Uninstall,
    RemoveUpdate,
}

/// One app this account runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub version: String,
    pub developer: String,
    pub package: String,
    pub removal: Removal,
    pub permissions: Vec<Permission>,
}

/// What to ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Load,
    Set { app: String, permission: String, granted: bool },
    SetDefault { mime: String, app: String },
    Restart { app: String },
    Uninstall { package: String, keep: bool },
}

#[derive(Clone, Debug)]
pub enum Msg {
    /// The library: each app's file types and the account's defaults.
    Library(camellia_apps::Library),
    Toggle {
        app: String,
        permission: String,
        granted: bool,
    },
    MakeDefault {
        mime: String,
        app: String,
    },
    Restart(String),
    AskUninstall(String),
    Uninstall(bool),
    CancelUninstall,
    /// A request's answer; `Load`'s carries the apps.
    Answered(Request, Result<Option<Vec<App>>, String>),
}

#[derive(Default)]
pub struct Apps {
    pub apps: Vec<App>,
    /// By app id, the MIME types it opens (the library).
    pub types: BTreeMap<String, Vec<String>>,
    /// MIME type -> the account's default app id.
    pub defaults: BTreeMap<String, String>,
    /// Apps whose permissions changed since they were (re)started here.
    pub changed: BTreeSet<String>,
    /// Asking "Uninstall ...?" for this app id.
    pub confirm: Option<String>,
    pub loaded: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

impl Apps {
    fn app(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|a| a.id == id)
    }

    /// Applies `msg`; the request to send, if any.
    pub fn update(&mut self, msg: Msg) -> Option<Request> {
        match msg {
            Msg::Library(library) => {
                self.types = library
                    .apps
                    .iter()
                    .filter(|a| !a.mime_types.is_empty())
                    .map(|a| (a.id.clone(), a.mime_types.clone()))
                    .collect();
                self.defaults = library.default_apps;
                None
            }
            Msg::Toggle { app, permission, granted } => {
                let p = self
                    .apps
                    .iter_mut()
                    .find(|a| a.id == app)?
                    .permissions
                    .iter_mut()
                    .find(|p| p.name == permission)?;
                p.granted = granted;
                self.error = None;
                self.notice = None;
                self.changed.insert(app.clone());
                Some(Request::Set { app, permission, granted })
            }
            Msg::MakeDefault { mime, app } => {
                self.error = None;
                Some(Request::SetDefault { mime, app })
            }
            Msg::Restart(app) => {
                self.error = None;
                Some(Request::Restart { app })
            }
            Msg::AskUninstall(app) => {
                self.confirm = Some(app);
                None
            }
            Msg::CancelUninstall => {
                self.confirm = None;
                None
            }
            Msg::Uninstall(keep) => {
                let id = self.confirm.take()?;
                let package = self.app(&id)?.package.clone();
                Some(Request::Uninstall { package, keep })
            }
            Msg::Answered(Request::Load, Ok(apps)) => {
                let mut apps = apps.unwrap_or_default();
                apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                self.apps = apps;
                self.loaded = true;
                None
            }
            Msg::Answered(Request::Restart { app }, Ok(_)) => {
                self.notice = self
                    .app(&app)
                    .map(|a| format!("{} restarted with its new permissions.", a.name));
                self.changed.remove(&app);
                None
            }
            Msg::Answered(Request::Uninstall { .. }, Ok(_)) => Some(Request::Load),
            Msg::Answered(_, Ok(_)) => None,
            // A refused change says why; the page reloads to show the truth.
            Msg::Answered(request, Err(e)) => {
                self.loaded = true;
                self.error = Some(e);
                (request != Request::Load).then_some(Request::Load)
            }
        }
    }

    pub fn view(&self) -> Element<'_, Msg> {
        let spacing = cosmic::theme::spacing();
        let mut page = column::with_capacity(self.apps.len() + 3).spacing(spacing.space_m);
        if let Some(e) = &self.error {
            page = page.push(text::body(e.clone()));
        }
        if let Some(n) = &self.notice {
            page = page.push(text::body(n.clone()));
        }
        if self.loaded && self.apps.is_empty() && self.error.is_none() {
            page = page.push(text::body("No apps."));
        }
        for app in &self.apps {
            page = page.push(self.app_section(app));
        }
        page.into()
    }

    fn app_section<'a>(&'a self, app: &'a App) -> Element<'a, Msg> {
        let mut section = settings::section().title(app.name.clone());
        section = section.add(
            settings::item::builder(format!("Version {}", app.version))
                .description(app.developer.clone())
                .control(text::caption(match app.removal {
                    Removal::None => "Included with Camellia",
                    Removal::RemoveUpdate => "Updated from the Store",
                    Removal::Uninstall => "From the Store",
                })),
        );
        for p in &app.permissions {
            let (id, name) = (app.id.clone(), p.name.clone());
            section = section.add(
                settings::item::builder(p.title.clone()).description(describe(p)).control(
                    toggler(p.granted).on_toggle(move |on| Msg::Toggle {
                        app: id.clone(),
                        permission: name.clone(),
                        granted: on,
                    }),
                ),
            );
        }
        for mime in self.types.get(&app.id).into_iter().flatten() {
            let control: Element<'_, Msg> = if self.defaults.get(mime) == Some(&app.id) {
                text::caption("Default").into()
            } else {
                button::standard("Make default")
                    .on_press(Msg::MakeDefault { mime: mime.clone(), app: app.id.clone() })
                    .into()
            };
            section =
                section.add(settings::item::builder(format!("Opens {mime}")).control(control));
        }
        let mut actions = row::with_capacity(2).spacing(cosmic::theme::spacing().space_s);
        if self.changed.contains(&app.id) {
            actions = actions.push(
                button::suggested(format!("Restart {}", app.name))
                    .on_press(Msg::Restart(app.id.clone())),
            );
        }
        match app.removal {
            Removal::Uninstall => {
                actions = actions.push(
                    button::destructive("Uninstall").on_press(Msg::AskUninstall(app.id.clone())),
                );
            }
            Removal::RemoveUpdate => {
                actions = actions.push(
                    button::standard("Remove update").on_press(Msg::AskUninstall(app.id.clone())),
                );
            }
            Removal::None => {}
        }
        let changed = self.changed.contains(&app.id);
        let mut col =
            column::with_capacity(3).spacing(cosmic::theme::spacing().space_xs).push(section);
        if changed || app.removal != Removal::None {
            col = col.push(actions);
        }
        if changed {
            col = col.push(text::caption("A change applies when the app restarts."));
        }
        col.width(Length::Fill).into()
    }

    /// The uninstall question, while asked.
    pub fn dialog(&self) -> Option<Element<'_, Msg>> {
        let app = self.app(self.confirm.as_deref()?)?;
        let name = app.name.clone();
        Some(if app.removal == Removal::RemoveUpdate {
            cosmic::widget::dialog()
                .title(format!("Remove the update to {name}?"))
                .body(format!(
                    "{name} goes back to the version included with Camellia. Its files are kept."
                ))
                .primary_action(button::standard("Remove update").on_press(Msg::Uninstall(true)))
                .secondary_action(button::text("Cancel").on_press(Msg::CancelUninstall))
                .into()
        } else {
            cosmic::widget::dialog()
                .title(format!("Uninstall {name}?"))
                .body(format!(
                    "Keep {name}'s files in Application Data > Uninstalled, or delete them. Its settings are \
                     removed either way."
                ))
                .primary_action(button::standard("Keep its files").on_press(Msg::Uninstall(true)))
                .secondary_action(button::destructive("Delete its files").on_press(Msg::Uninstall(false)))
                .tertiary_action(button::text("Cancel").on_press(Msg::CancelUninstall))
                .into()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, removal: Removal) -> App {
        App {
            id: id.into(),
            name: id.to_uppercase(),
            version: "0.1.0".into(),
            developer: "Camellia Desktop contributors".into(),
            package: format!("pkg_{id}"),
            removal,
            permissions: vec![Permission {
                name: "files.music".into(),
                title: "Read your Music".into(),
                reason: "Play it".into(),
                granted: true,
            }],
        }
    }

    fn loaded(apps: Vec<App>) -> Apps {
        let mut a = Apps::default();
        a.update(Msg::Answered(Request::Load, Ok(Some(apps))));
        a
    }

    #[test]
    fn a_switch_asks_the_store_and_offers_a_restart() {
        let mut a = loaded(vec![app("b", Removal::None), app("a", Removal::None)]);
        assert_eq!(a.apps[0].id, "a", "sorted by name");
        let r = a.update(Msg::Toggle {
            app: "b".into(),
            permission: "files.music".into(),
            granted: false,
        });
        assert_eq!(
            r,
            Some(Request::Set {
                app: "b".into(),
                permission: "files.music".into(),
                granted: false
            })
        );
        assert!(a.changed.contains("b"));
        assert_eq!(a.update(Msg::Restart("b".into())), Some(Request::Restart { app: "b".into() }));
        a.update(Msg::Answered(Request::Restart { app: "b".into() }, Ok(None)));
        assert!(!a.changed.contains("b"), "restarted: nothing left to apply");
        assert!(a.notice.is_some());
    }

    #[test]
    fn uninstall_asks_then_names_the_package_and_reloads() {
        let mut a = loaded(vec![app("s", Removal::Uninstall)]);
        assert_eq!(a.update(Msg::AskUninstall("s".into())), None);
        assert_eq!(
            a.update(Msg::Uninstall(false)),
            Some(Request::Uninstall { package: "pkg_s".into(), keep: false })
        );
        assert_eq!(a.confirm, None);
        assert_eq!(
            a.update(Msg::Answered(
                Request::Uninstall { package: "pkg_s".into(), keep: false },
                Ok(None)
            )),
            Some(Request::Load)
        );
        // Cancel asks nothing.
        a.update(Msg::AskUninstall("s".into()));
        assert_eq!(a.update(Msg::CancelUninstall), None);
        assert_eq!(a.update(Msg::Uninstall(true)), None);
    }

    #[test]
    fn the_library_gives_file_types_and_defaults() {
        let mut a = loaded(vec![app("e", Removal::None)]);
        let library: camellia_apps::Library = ron::from_str(
            r#"(apps: [(id: "e", name: "E", url: "fuchsia-pkg://x/e#meta/e.cm", mime_types: ["text/plain"])], default_apps: {"text/plain": "e"})"#,
        )
        .unwrap();
        a.update(Msg::Library(library));
        assert_eq!(a.types.get("e").map(Vec::len), Some(1));
        assert_eq!(a.defaults.get("text/plain").map(String::as_str), Some("e"));
        assert_eq!(
            a.update(Msg::MakeDefault { mime: "text/plain".into(), app: "e".into() }),
            Some(Request::SetDefault { mime: "text/plain".into(), app: "e".into() })
        );
    }

    #[test]
    fn a_refused_change_says_why_and_reloads() {
        let mut a = loaded(vec![app("a", Removal::None)]);
        let r = a.update(Msg::Answered(
            Request::Restart { app: "a".into() },
            Err("Close A first".into()),
        ));
        assert_eq!(r, Some(Request::Load));
        assert_eq!(a.error.as_deref(), Some("Close A first"));
        // A failed load does not loop.
        assert_eq!(a.update(Msg::Answered(Request::Load, Err("No".into()))), None);
    }

    /// SEC3 §8: the panel applet's row says when a change applies.
    #[test]
    fn the_panel_applet_permission_says_it_waits_for_a_login() {
        let p = |name: &str| Permission {
            name: name.into(),
            title: "t".into(),
            reason: "Shows the weather.".into(),
            granted: true,
        };
        assert_eq!(
            describe(&p("panel.applet")),
            "Shows the weather. Takes effect when you next log in."
        );
        assert_eq!(describe(&p("network")), "Shows the weather.");
    }
}
