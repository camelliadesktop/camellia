// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P7c: the apps an account runs and their permission decisions (`Apps`),
//! and the grants the app host routes at launch (`Grants`; p7, p7b, p7c).
//!
//! The decisions are the logged-in account's, kept on its own volume
//! (`UserState.store`, bound at [`USER_STATE`]): read at login, dropped at
//! logout, never held for another account (p7c §2).

use super::*;

/// Where the account's own store directory is bound.
pub(crate) const USER_STATE: &str = "/user_state";
const DECISIONS: &str = "/user_state/permissions.ron";
const DECISIONS_TMP: &str = "/user_state/permissions.ron.tmp";

impl Store {
    /// P7c: at each account change: bind the new account's directory and
    /// read its decisions, or, with nobody logged in, hold none.
    pub(crate) fn load_decisions(&self, account: Option<&str>) {
        let decisions = match account {
            None => {
                camellia_session_client::unbind_user_state(USER_STATE);
                None
            }
            Some(account) => match camellia_session_client::bind_user_state(USER_STATE) {
                Ok(()) => {
                    let text = std::fs::read_to_string(DECISIONS).ok();
                    let (decisions, error) = permissions::parse(text.as_deref());
                    if let Some(e) = error {
                        log::error!("P7c: {account}'s decisions are corrupt ({e}); using none");
                    }
                    Some(decisions)
                }
                Err(e) => {
                    // Fail closed: the image apps' own declarations only.
                    log::warn!("P7c: no store directory for {account} ({e:#}); no decisions");
                    None
                }
            },
        };
        self.decisions_bound.set(decisions.is_some() as u64);
        *self.decisions.borrow_mut() = decisions.unwrap_or_default();
    }

    fn save_decisions(&self, next: permissions::Decisions) -> Result<(), Error> {
        std::fs::write(DECISIONS_TMP, permissions::to_text(&next)).context("writing")?;
        std::fs::rename(DECISIONS_TMP, DECISIONS).context("renaming")?;
        *self.decisions.borrow_mut() = next;
        Ok(())
    }

    /// P7: installing from the catalogue is consent: the Store showed what
    /// the app asks for. Allows only permissions that are both shown in
    /// `listed_permissions` and declared by the installed version, without
    /// overriding any existing explicit decision (such as a prior revocation).
    pub(crate) fn consent_to(
        &self,
        metadata: &camellia_apps::metadata::AppMetadata,
        listed_permissions: &[String],
    ) {
        let declared: Vec<String> = metadata
            .permissions
            .iter()
            .map(|p| p.name.clone())
            .filter(|name| listed_permissions.contains(name))
            .collect();
        if declared.is_empty() {
            return;
        }
        let mut next = self.decisions.borrow().clone();
        next.allow_declared(&metadata.id, &declared);
        match self.save_decisions(next) {
            Ok(()) => log::info!("P7: {} granted {declared:?} at install", metadata.id),
            Err(e) => log::error!("P7: could not save the consent for {}: {e:#}", metadata.id),
        }
    }

    /// P7: uninstall forgets the app's decisions.
    pub(crate) fn forget_decisions(&self, app_id: &str) {
        let mut next = self.decisions.borrow().clone();
        next.forget(app_id);
        if let Err(e) = self.save_decisions(next) {
            log::warn!("P7: forgetting {app_id}'s decisions: {e:#}");
        }
    }

    /// P7: the logged-in account's running version of `app_id`.
    fn running_metadata(&self, app_id: &str) -> Option<camellia_apps::metadata::AppMetadata> {
        self.packaged
            .borrow()
            .apps
            .iter()
            .find(|a| a.metadata.id == app_id)
            .map(|a| a.metadata.clone())
    }

    /// P7: what the image's own version of `app_id` declares.
    fn image_declared(&self, app_id: &str) -> Vec<String> {
        let packaged = self.packaged.borrow();
        self.image
            .iter()
            .filter_map(|url| packaged.metadata_of(url))
            .find(|m| m.id == app_id)
            .map(|m| m.permissions.iter().map(|p| p.name.clone()).collect())
            .unwrap_or_default()
    }

    /// P7: `app_id`'s effective grants for the logged-in account.
    fn granted_for(&self, app_id: &str) -> Vec<String> {
        let (Some(_), Some(metadata)) = (self.current_account(), self.running_metadata(app_id))
        else {
            return Vec::new();
        };
        let declared: Vec<String> = metadata.permissions.iter().map(|p| p.name.clone()).collect();
        let mut granted =
            self.decisions.borrow().effective(app_id, &declared, &self.image_declared(app_id));
        // W3a: an app built for the GPU gets the Vulkan loader by declaring
        // it (`app.ron`'s `render`), not by consent; nothing else gets it.
        if metadata.uses_gpu() {
            granted.push(camellia_apps::permissions::RENDER_GPU.to_string());
        }
        granted
    }

    /// P7c: what removing `package` means for `account`.
    fn removal(&self, account: &str, package: &str) -> fapps::AppRemoval {
        let mine =
            self.installed.borrow().accounts.get(account).is_some_and(|p| p.contains(package));
        match (mine, self.image_names().contains(package)) {
            (false, _) => fapps::AppRemoval::None,
            (true, false) => fapps::AppRemoval::Uninstall,
            (true, true) => fapps::AppRemoval::RemoveUpdate,
        }
    }

    /// P7c: one app, as `Apps.List` describes it.
    fn app_info(
        &self,
        account: &str,
        package: &str,
        metadata: &camellia_apps::metadata::AppMetadata,
    ) -> fapps::AppInfo {
        let declared: Vec<String> = metadata.permissions.iter().map(|p| p.name.clone()).collect();
        let granted = self.decisions.borrow().effective(
            &metadata.id,
            &declared,
            &self.image_declared(&metadata.id),
        );
        fapps::AppInfo {
            app_id: Some(metadata.id.clone()),
            name: Some(metadata.name.clone()),
            version: Some(metadata.version.clone()),
            developer: Some(metadata.developer.name.clone()),
            package: Some(package.to_string()),
            removal: Some(self.removal(account, package)),
            permissions: Some(
                metadata
                    .permissions
                    .iter()
                    .filter_map(|p| {
                        let known = camellia_apps::permissions::get(&p.name)?;
                        Some(fapps::PermissionState {
                            name: Some(p.name.clone()),
                            title: Some(known.title.to_string()),
                            reason: Some(p.reason.clone()),
                            granted: Some(granted.contains(&p.name)),
                            ..Default::default()
                        })
                    })
                    .collect(),
            ),
            ..Default::default()
        }
    }

    /// P7c: `camellia.apps.Apps` (Settings > Apps, `store-ctl`).
    pub(crate) async fn serve_apps(
        &self,
        mut stream: fapps::AppsRequestStream,
    ) -> Result<(), Error> {
        while let Some(request) = stream.try_next().await? {
            match request {
                fapps::AppsRequest::List { responder } => {
                    let Some(account) = self.current_account() else {
                        responder.send(Err(fapps::AppsError::NotLoggedIn))?;
                        continue;
                    };
                    let apps: Vec<(String, camellia_apps::metadata::AppMetadata)> = self
                        .packaged
                        .borrow()
                        .apps
                        .iter()
                        .map(|a| (a.package.clone(), a.metadata.clone()))
                        .collect();
                    let infos: Vec<fapps::AppInfo> = apps
                        .iter()
                        .map(|(package, metadata)| self.app_info(&account, package, metadata))
                        .collect();
                    responder.send(Ok(&infos))?;
                }
                fapps::AppsRequest::SetPermission { app_id, permission, granted, responder } => {
                    let result = match (self.current_account(), self.running_metadata(&app_id)) {
                        (None, _) => Err(fapps::AppsError::NotLoggedIn),
                        (Some(_), None) => Err(fapps::AppsError::UnknownApp),
                        (Some(_), Some(m))
                            if !m.permissions.iter().any(|p| p.name == permission) =>
                        {
                            Err(fapps::AppsError::NotDeclared)
                        }
                        (Some(_), Some(_)) => {
                            let mut next = self.decisions.borrow().clone();
                            next.set(&app_id, &permission, granted);
                            self.save_decisions(next)
                                .map(|()| {
                                    log::info!(
                                        "P7: {app_id} {} {permission}",
                                        if granted { "granted" } else { "denied" }
                                    )
                                })
                                .map_err(|e| {
                                    log::error!("P7: saving the decision: {e:#}");
                                    fapps::AppsError::Storage
                                })
                        }
                    };
                    responder.send(result)?;
                }
                fapps::AppsRequest::_UnknownMethod { ordinal, .. } => {
                    log::warn!("P7c: unknown Apps method {ordinal}");
                }
            }
        }
        Ok(())
    }

    /// P7: `camellia.apps.Grants` (the app host, at each launch).
    pub(crate) async fn serve_grants(
        &self,
        mut stream: fapps::GrantsRequestStream,
    ) -> Result<(), Error> {
        while let Some(request) = stream.try_next().await? {
            match request {
                fapps::GrantsRequest::GrantedFor { app_id, responder } => {
                    let granted = self.granted_for(&app_id);
                    log::info!("P7: {app_id} starts with {granted:?}");
                    responder.send(&granted)?;
                }
                fapps::GrantsRequest::_UnknownMethod { ordinal, .. } => {
                    log::warn!("P7: unknown Grants method {ordinal}");
                }
            }
        }
        Ok(())
    }
}
