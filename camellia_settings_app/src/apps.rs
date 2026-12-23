// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P7/P7b: Settings > Apps (documentation/p7b_apps_and_grants.md §1.4).
//! Every app this account runs: its details, the file types it opens with
//! the default for each, its permissions as switches, Restart after a
//! change, and Uninstall or Remove update. M1 (m1_system_monitor.md §5.6):
//! its sizes -- the package (the store's figure) and this account's data
//! and documents (measured when the page loads). Pure: each [`Request`] is
//! sent by the caller (`camellia.apps.Apps`, `AppRestarter`,
//! `StoreInstaller`; `camellia.settings.AssociationsManager`).

use camellia_l10n::fl;
use std::collections::{BTreeMap, BTreeSet};

use cosmic::Element;
use cosmic::iced::Length;
use cosmic::widget::{button, column, row, settings, text, toggler};

use camellia_l10n::format;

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
        format!("{} {}", p.reason, fl!("takes-effect-login"))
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
    /// M1: the package's size, uncompressed, and the part of it shared with
    /// other apps' packages; `None` when the store could not read it.
    pub package_bytes: Option<u64>,
    pub shared_bytes: Option<u64>,
}

/// M1: what an app's folders hold for this account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Storage {
    /// Its hidden folder: settings and private files.
    pub data: u64,
    /// Its visible folder in Application Data.
    pub documents: u64,
}

/// A request's answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Done,
    /// `Load`'s.
    Apps(Vec<App>),
    /// `Sizes`': each app measured, by id (one that could not be is left
    /// out).
    Sizes(BTreeMap<String, Storage>),
}

/// What to ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Load,
    Set {
        app: String,
        permission: String,
        granted: bool,
    },
    SetDefault {
        mime: String,
        app: String,
    },
    Restart {
        app: String,
    },
    Uninstall {
        package: String,
        keep: bool,
    },
    /// M1: measure these apps' folders (after each load; `load` counts
    /// the loads, so an answer from an earlier one is dropped).
    Sizes {
        load: u64,
        ids: Vec<String>,
    },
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
    /// A request's answer.
    Answered(Request, Result<Answer, String>),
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
    /// M1: by app id, what its folders hold, measured at the last load.
    pub storage: BTreeMap<String, Storage>,
    /// M1: how many loads have been answered (`Request::Sizes`).
    pub loads: u64,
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
            Msg::Answered(Request::Load, Ok(answer)) => {
                let mut apps = match answer {
                    Answer::Apps(apps) => apps,
                    _ => Vec::new(),
                };
                apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                self.apps = apps;
                self.loaded = true;
                // M1: the folders as they are now; none shown until measured.
                self.storage.clear();
                self.loads += 1;
                let ids: Vec<String> = self.apps.iter().map(|a| a.id.clone()).collect();
                (!ids.is_empty()).then_some(Request::Sizes { load: self.loads, ids })
            }
            Msg::Answered(Request::Sizes { load, .. }, Ok(Answer::Sizes(storage)))
                if load == self.loads =>
            {
                self.storage = storage;
                None
            }
            // M1: sizes that could not be measured stay unshown; the page
            // says nothing and does not reload (which would measure again).
            // An earlier load's answer is dropped: the apps may have changed.
            Msg::Answered(Request::Sizes { .. }, _) => None,
            Msg::Answered(Request::Restart { app }, Ok(_)) => {
                self.notice = self.app(&app).map(|a| fl!("app-restarted", app = a.name.as_str()));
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
            page = page.push(text::body(fl!("no-apps")));
        }
        for app in &self.apps {
            page = page.push(self.app_section(app));
        }
        page.into()
    }

    fn app_section<'a>(&'a self, app: &'a App) -> Element<'a, Msg> {
        let mut section = settings::section().title(app.name.clone());
        section = section.add(
            settings::item::builder(fl!("app-version", version = app.version.as_str()))
                .description(app.developer.clone())
                .control(text::caption(match app.removal {
                    Removal::None => fl!("app-included"),
                    Removal::RemoveUpdate => fl!("app-updated"),
                    Removal::Uninstall => fl!("app-from-store"),
                })),
        );
        for p in &app.permissions {
            let (id, name) = (app.id.clone(), p.name.clone());
            section = section.add(
                settings::item::builder(camellia_app_text::permission_title(&p.name, &p.title))
                    .description(describe(p))
                    .control(toggler(p.granted).on_toggle(move |on| Msg::Toggle {
                        app: id.clone(),
                        permission: name.clone(),
                        granted: on,
                    })),
            );
        }
        for mime in self.types.get(&app.id).into_iter().flatten() {
            let control: Element<'_, Msg> = if self.defaults.get(mime) == Some(&app.id) {
                text::caption(fl!("app-default")).into()
            } else {
                button::standard(fl!("make-default"))
                    .on_press(Msg::MakeDefault { mime: mime.clone(), app: app.id.clone() })
                    .into()
            };
            section = section.add(
                settings::item::builder(fl!("opens-type", mime = mime.as_str())).control(control),
            );
        }
        let mut actions = row::with_capacity(2).spacing(cosmic::theme::spacing().space_s);
        if self.changed.contains(&app.id) {
            actions = actions.push(
                button::suggested(fl!("restart-app", app = app.name.as_str()))
                    .on_press(Msg::Restart(app.id.clone())),
            );
        }
        match app.removal {
            Removal::Uninstall => {
                actions = actions.push(
                    button::destructive(fl!("uninstall"))
                        .on_press(Msg::AskUninstall(app.id.clone())),
                );
            }
            Removal::RemoveUpdate => {
                actions = actions.push(
                    button::standard(fl!("remove-update"))
                        .on_press(Msg::AskUninstall(app.id.clone())),
                );
            }
            Removal::None => {}
        }
        section = self.size_items(app, section);
        let changed = self.changed.contains(&app.id);
        let mut col =
            column::with_capacity(3).spacing(cosmic::theme::spacing().space_xs).push(section);
        if changed || app.removal != Removal::None {
            col = col.push(actions);
        }
        if changed {
            col = col.push(text::caption(fl!("app-restart-note")));
        }
        col.width(Length::Fill).into()
    }

    /// M1: the app's sizes, each figure in its row's control.
    fn size_items<'a>(
        &self,
        app: &'a App,
        mut section: settings::Section<'a, Msg>,
    ) -> settings::Section<'a, Msg> {
        let figure = |bytes: Option<u64>| {
            text::caption(bytes.map_or_else(|| "\u{2013}".into(), format::bytes))
        };
        section = section.add(
            settings::item::builder(fl!("app-size"))
                .description(if app.removal == Removal::None {
                    fl!("app-size-system")
                } else {
                    fl!("app-size-description")
                })
                .control(figure(app.package_bytes)),
        );
        if app.removal != Removal::None && app.shared_bytes.is_some_and(|b| b > 0) {
            section = section.add(
                settings::item::builder(fl!("shared-size"))
                    .description(fl!("shared-size-description"))
                    .control(figure(app.shared_bytes)),
            );
        }
        let storage = self.storage.get(&app.id);
        section = section.add(
            settings::item::builder(fl!("app-data"))
                .description(fl!("app-data-description"))
                .control(figure(storage.map(|s| s.data))),
        );
        section.add(
            settings::item::builder(fl!("app-documents"))
                .description(fl!("app-documents-description"))
                .control(figure(storage.map(|s| s.documents))),
        )
    }

    /// The uninstall question, while asked.
    pub fn dialog(&self) -> Option<Element<'_, Msg>> {
        let app = self.app(self.confirm.as_deref()?)?;
        let name = app.name.clone();
        Some(if app.removal == Removal::RemoveUpdate {
            cosmic::widget::dialog()
                .title(fl!("remove-update-question", app = name.as_str()))
                .body(fl!("remove-update-description", app = name.as_str()))
                .primary_action(
                    button::standard(fl!("remove-update")).on_press(Msg::Uninstall(true)),
                )
                .secondary_action(button::text(fl!("cancel")).on_press(Msg::CancelUninstall))
                .into()
        } else {
            cosmic::widget::dialog()
                .title(fl!("uninstall-question", app = name.as_str()))
                .body(fl!("uninstall-description", app = name.as_str()))
                .primary_action(button::standard(fl!("keep-files")).on_press(Msg::Uninstall(true)))
                .secondary_action(
                    button::destructive(fl!("delete-files")).on_press(Msg::Uninstall(false)),
                )
                .tertiary_action(button::text(fl!("cancel")).on_press(Msg::CancelUninstall))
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
            package_bytes: Some(1 << 20),
            shared_bytes: Some(0),
        }
    }

    fn loaded(apps: Vec<App>) -> Apps {
        let mut a = Apps::default();
        a.update(Msg::Answered(Request::Load, Ok(Answer::Apps(apps))));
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
        a.update(Msg::Answered(Request::Restart { app: "b".into() }, Ok(Answer::Done)));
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
                Ok(Answer::Done)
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

    fn sizes(load: u64) -> Request {
        Request::Sizes { load, ids: vec![] }
    }

    #[test]
    fn a_load_measures_every_app_and_a_failure_is_quiet() {
        let mut a = Apps::default();
        let r = a.update(Msg::Answered(
            Request::Load,
            Ok(Answer::Apps(vec![app("b", Removal::None), app("a", Removal::Uninstall)])),
        ));
        assert_eq!(r, Some(Request::Sizes { load: 1, ids: vec!["a".into(), "b".into()] }));
        let sized = BTreeMap::from([("a".to_string(), Storage { data: 10, documents: 20 })]);
        let r = a.update(Msg::Answered(sizes(1), Ok(Answer::Sizes(sized.clone()))));
        assert_eq!(r, None);
        assert_eq!(a.storage, sized);
        // A failed measurement neither says so nor reloads (no loop).
        assert_eq!(a.update(Msg::Answered(sizes(1), Err("x".into()))), None);
        assert_eq!(a.error, None);
        // The next load forgets the last measurement until it measures again.
        a.update(Msg::Answered(Request::Load, Ok(Answer::Apps(vec![app("a", Removal::None)]))));
        assert!(a.storage.is_empty());
        // No apps, nothing to measure.
        assert_eq!(a.update(Msg::Answered(Request::Load, Ok(Answer::Apps(vec![])))), None);
    }

    #[test]
    fn an_earlier_loads_sizes_are_dropped() {
        let mut a = Apps::default();
        let apps = || Ok(Answer::Apps(vec![app("a", Removal::Uninstall)]));
        a.update(Msg::Answered(Request::Load, apps()));
        // Uninstalling (or reopening the page) loads again before load 1's
        // sizes arrive: they are stale, and dropped.
        a.update(Msg::Answered(Request::Load, apps()));
        let old = BTreeMap::from([("a".to_string(), Storage { data: 1, documents: 1 })]);
        a.update(Msg::Answered(sizes(1), Ok(Answer::Sizes(old))));
        assert!(a.storage.is_empty());
        let new = BTreeMap::from([("a".to_string(), Storage { data: 2, documents: 2 })]);
        a.update(Msg::Answered(sizes(2), Ok(Answer::Sizes(new.clone()))));
        assert_eq!(a.storage, new);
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
