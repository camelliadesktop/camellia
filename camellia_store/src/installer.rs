// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P7c: installing, updating and uninstalling for an account, the pins,
//! and the system update (`Installer`, `StoreInstaller`; p0, p3, p6b).

use super::*;

impl Store {
    /// The operator's `Installer` (`store-ctl`): URL-taking.
    pub(crate) async fn serve(
        &self,
        mut stream: fapps::InstallerRequestStream,
    ) -> Result<(), Error> {
        while let Some(request) = stream.try_next().await? {
            match request {
                fapps::InstallerRequest::Install { url, responder } => {
                    let result = match self.current_account() {
                        Some(account) => self.install(&url, &account).await,
                        None => Err(fapps::InstallError::NotLoggedIn),
                    };
                    self.count_install(&result);
                    responder.send(result)?;
                }
                fapps::InstallerRequest::Uninstall { package, documents, responder } => {
                    responder.send(self.uninstall_for_account(&package, documents).await)?;
                }
                fapps::InstallerRequest::List { responder } => {
                    responder.send(&self.list())?;
                }
                fapps::InstallerRequest::InstallFromCatalog { package, responder } => {
                    responder.send(self.install_from_catalog(&package).await)?;
                }
                fapps::InstallerRequest::StartSystemUpdate { url, responder } => {
                    // The operator's: any URL, or the catalogue's release
                    // whether or not it is newer.
                    let url = if url.is_empty() {
                        self.catalog
                            .borrow()
                            .as_ref()
                            .and_then(|c| c.system.as_ref())
                            .map(|s| s.update.clone())
                    } else {
                        Some(url)
                    };
                    let result = match url {
                        Some(url) => self.start_system_update(&url).await,
                        None => Err(fapps::InstallError::NotListed),
                    };
                    responder.send(result)?;
                }
                fapps::InstallerRequest::RestartForUpdate { responder } => {
                    responder.send(self.restart_for_update().await)?;
                }
                fapps::InstallerRequest::CheckForUpdates { responder } => {
                    responder.send(self.check_for_updates().await.as_ref().map_err(|e| *e))?;
                }
                fapps::InstallerRequest::CheckDiskSpace { responder } => {
                    let result = self.check_disk_space().await.map_err(|e| {
                        log::warn!("M1: checking free space: {e:#}");
                        fapps::InstallError::Storage
                    });
                    // The bindings flatten the `DiskSpace` payload to a tuple.
                    responder.send(
                        result.map(|s| (s.total_bytes, s.free_bytes, s.level, s.simulated)),
                    )?;
                }
                fapps::InstallerRequest::SimulateFreeSpace { payload, responder } => {
                    log::info!("M1: free space simulated: {:?}", payload.free_bytes);
                    self.disk_space.simulated.set(payload.free_bytes);
                    responder.send()?;
                }
                fapps::InstallerRequest::_UnknownMethod { ordinal, .. } => {
                    log::warn!("P0: unknown Installer method {ordinal}");
                }
            }
        }
        Ok(())
    }

    /// P6b: the Store's `StoreInstaller`: only what the catalogue lists, and
    /// only the system update the device should take.
    pub(crate) async fn serve_store(
        &self,
        mut stream: fapps::StoreInstallerRequestStream,
    ) -> Result<(), Error> {
        while let Some(request) = stream.try_next().await? {
            match request {
                fapps::StoreInstallerRequest::InstallFromCatalog { package, responder } => {
                    responder.send(self.install_from_catalog(&package).await)?;
                }
                fapps::StoreInstallerRequest::Uninstall { package, documents, responder } => {
                    responder.send(self.uninstall_for_account(&package, documents).await)?;
                }
                fapps::StoreInstallerRequest::List { responder } => {
                    responder.send(&self.list())?;
                }
                fapps::StoreInstallerRequest::CheckForUpdates { responder } => {
                    responder.send(self.check_for_updates().await.as_ref().map_err(|e| *e))?;
                }
                fapps::StoreInstallerRequest::StartSystemUpdate { responder } => {
                    let result = match self.system_offer() {
                        Some(url) => self.start_system_update(&url).await,
                        None => Err(fapps::InstallError::NotListed),
                    };
                    responder.send(result)?;
                }
                fapps::StoreInstallerRequest::RestartForUpdate { responder } => {
                    responder.send(self.restart_for_update().await)?;
                }
                fapps::StoreInstallerRequest::_UnknownMethod { ordinal, .. } => {
                    log::warn!("P6b: unknown StoreInstaller method {ordinal}");
                }
            }
        }
        Ok(())
    }

    pub(crate) fn count_install(&self, result: &Result<(), fapps::InstallError>) {
        match result {
            Ok(()) => self.installs.add(1),
            Err(_) => self.install_failures.add(1),
        };
    }

    pub(crate) async fn install_from_catalog(
        &self,
        package: &str,
    ) -> Result<(), fapps::InstallError> {
        let listed = self.catalog.borrow().as_ref().and_then(|c| c.by_package(package)).map(|a| {
            let perms: Vec<String> =
                a.metadata.permissions.iter().map(|p| p.name.clone()).collect();
            (a.url.clone(), perms)
        });
        let result = match (listed, self.current_account()) {
            (_, None) => Err(fapps::InstallError::NotLoggedIn),
            (Some((url, listed_permissions)), Some(account)) => {
                // P7c: consent is limited to permissions both shown in the
                // catalogue listing and declared by the installed version.
                match self.install_returning_metadata(&url, &account).await {
                    Ok(metadata) => {
                        if self.current_account().as_deref() == Some(account.as_str()) {
                            self.consent_to(&metadata, &listed_permissions);
                        }
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            (None, Some(_)) => Err(fapps::InstallError::NotListed),
        };
        self.count_install(&result);
        result
    }

    pub(crate) async fn uninstall_for_account(
        &self,
        package: &str,
        documents: fidl_camellia_files::AppDocuments,
    ) -> Result<(), fapps::InstallError> {
        let result = match self.current_account() {
            Some(account) => {
                let id = self.installed.borrow().ids.get(package).cloned();
                let result = self.uninstall(package, &account, documents).await;
                // P7: the app's decisions go with it, only if the same account
                // is still logged in (so we never mutate another account's
                // `/user_state/permissions.ron`).
                if let (Ok(()), Some(id)) = (&result, &id) {
                    if self.current_account().as_deref() == Some(account.as_str()) {
                        self.forget_decisions(id);
                    }
                }
                result
            }
            None => Err(fapps::InstallError::NotLoggedIn),
        };
        if result.is_ok() {
            self.uninstalls.add(1);
        }
        result
    }

    /// P6b: starts the system update at `url` (the caller gets a failure to
    /// start) and hands it to the one worker that follows it.
    pub(crate) async fn start_system_update(&self, url: &str) -> Result<(), fapps::InstallError> {
        if matches!(self.update_phase.get(), Phase::Running | Phase::Waiting) {
            log::info!("P0b: a system update is already {}", self.update_phase.get().name());
            return Ok(());
        }
        self.refuse_if_disk_full().await?;
        match system_update::start(url).await {
            Ok(monitor) => {
                self.set_phase(Phase::Running);
                self.system_updates_in
                    .unbounded_send(monitor)
                    .map_err(|_| fapps::InstallError::UpdateFailed)
            }
            Err(e) => {
                log::warn!("P0b: {e:#}");
                self.set_phase(Phase::Failed);
                Err(fapps::InstallError::UpdateFailed)
            }
        }
    }

    pub(crate) async fn restart_for_update(&self) -> Result<(), fapps::InstallError> {
        if self.update_phase.get() != Phase::Waiting {
            return Err(fapps::InstallError::NoUpdateWaiting);
        }
        // F7: an app that declines to close stops the restart; the
        // notification is still up to try again or force it.
        match system_update::restart(false).await {
            Ok(system_update::Restart::Asked) => Ok(()),
            Ok(system_update::Restart::AppsStillOpen) => Err(fapps::InstallError::AppBusy),
            Err(e) => {
                log::error!("P0b: {e:#}");
                Err(fapps::InstallError::UpdateFailed)
            }
        }
    }

    pub(crate) fn set_phase(&self, phase: Phase) {
        use fuchsia_inspect::Property;
        self.update_phase.set(phase);
        self.update_phase_inspect.set(phase.name());
    }

    /// Follow the attempt to the staged state, then ask the user.
    pub(crate) async fn run_update(
        &self,
        monitor: fidl_fuchsia_update_installer::MonitorRequestStream,
    ) {
        let phase =
            system_update::follow(monitor, &self.update_phase, &self.update_state_inspect).await;
        self.set_phase(phase);
        match phase {
            Phase::Waiting => {
                if let Err(e) = system_update::ask_to_restart().await {
                    log::warn!("P0b: asking to restart: {e:#}");
                }
            }
            other => log::warn!("P0b: system update ended {}", other.name()),
        }
    }

    /// Fetch under the staging name (only missing blobs; the package stays
    /// GC-protected while `dir` is open), persist, then pin. Persisting
    /// before pinning means a failed pin is retried by the next boot, whose
    /// pins find the blobs already there.
    pub(crate) async fn install(
        &self,
        url: &str,
        account: &str,
    ) -> Result<(), fapps::InstallError> {
        self.install_returning_metadata(url, account).await.map(|_| ())
    }

    /// `install`, answering with the installed version's own metadata.
    pub(crate) async fn install_returning_metadata(
        &self,
        url: &str,
        account: &str,
    ) -> Result<camellia_apps::metadata::AppMetadata, fapps::InstallError> {
        let package = installed::package(url).ok_or(fapps::InstallError::InvalidUrl)?;
        let _guard = self.lock.lock().await;
        // M1: nothing is fetched onto a full disk.
        self.refuse_if_disk_full().await?;

        let resolver = fuchsia_component::client::connect_to_protocol_at_path::<
            fpkg::PackageResolverMarker,
        >(PKG_CACHE_PACKAGE_RESOLVER)
        .map_err(|e| {
            log::error!("P0: no package resolver: {e:#}");
            fapps::InstallError::FetchFailed
        })?;
        let (dir, server_end) = fidl::endpoints::create_proxy::<fio::DirectoryMarker>();
        let start = zx::MonotonicInstant::get();
        match resolver.resolve(&package.staging_url, server_end).await {
            Ok(Ok(_context)) => log::info!(
                "P0: fetched {} in {} ms",
                package.staging_url,
                (zx::MonotonicInstant::get() - start).into_millis()
            ),
            Ok(Err(e)) => {
                log::warn!("P0: fetching {} failed: {e:?}", package.staging_url);
                return Err(fapps::InstallError::FetchFailed);
            }
            Err(e) => {
                log::warn!("P0: fetching {}: {e:?}", package.staging_url);
                return Err(fapps::InstallError::FetchFailed);
            }
        }

        // P3b: one id, one package. The fetched version's own app.ron names
        // its id; it may not take an id another package has, nor change the
        // one this package was installed under.
        let metadata = match read_metadata(&dir).await {
            Ok(m) => m,
            Err(e) => {
                log::warn!("P3b: {}: no usable app.ron ({e:#}); not installing", package.url);
                return Err(fapps::InstallError::InvalidUrl);
            }
        };
        let mut known = self.packaged.borrow().known_ids();
        known.extend(self.installed.borrow().ids.clone());
        let id = metadata.id.clone();
        if !installed::identity_ok(&known, &package.name, &id) {
            log::warn!(
                "P3b: {} claims {id}, which belongs to another package (or changes its id); refused",
                package.name
            );
            return Err(fapps::InstallError::IdTaken);
        }

        if self.current_account().as_deref() != Some(account) {
            log::warn!("P3: account changed during install of {}; aborting", package.name);
            return Err(fapps::InstallError::NotLoggedIn);
        }

        let mut next = self.installed.borrow().clone();
        next.install(&package, account, &id);
        next.prune();
        persist(&next).map_err(|e| {
            log::error!("P0: cannot write {INSTALLED_PATH}: {e:#}");
            fapps::InstallError::Storage
        })?;
        let plan = installed::plan(&next, &self.image);
        *self.installed.borrow_mut() = next;
        self.pin(&plan.urls).await?;
        log::info!("P0: {} installed for {account}", package.url);
        drop(dir);
        self.refresh_packaged().await;
        Ok(metadata)
    }

    /// P3 (documentation/p3_store_per_account.md §3.3): a repository app is
    /// stopped and its folders removed (the hidden one deleted, the visible
    /// one kept under the app's name or deleted) before it leaves the
    /// account's list; an image app keeps its folders (this removes the
    /// account's update of it). The pin goes at the next boot once no account
    /// has the package: pkg-cache cannot drop a pin (p0 §2).
    pub(crate) async fn uninstall(
        &self,
        package: &str,
        account: &str,
        documents: fidl_camellia_files::AppDocuments,
    ) -> Result<(), fapps::InstallError> {
        let _guard = self.lock.lock().await;
        if self.current_account().as_deref() != Some(account) {
            return Err(fapps::InstallError::NotLoggedIn);
        }
        if !self.installed.borrow().accounts.get(account).is_some_and(|a| a.contains(package)) {
            return Err(fapps::InstallError::NotInstalled);
        }
        let from_image =
            self.image.iter().any(|u| installed::package(u).is_some_and(|p| p.name == package));
        if !from_image {
            // P3b: the id this package was installed under (its record, not
            // what a version says), and its name for the kept folder.
            let Some(app_id) = self.installed.borrow().ids.get(package).cloned() else {
                log::warn!("P3b: {package} has no recorded id; cannot name its folders");
                return Err(fapps::InstallError::CleanupFailed);
            };
            let name = self
                .packaged
                .borrow()
                .apps
                .iter()
                .find(|a| a.package == package)
                .map(|a| a.metadata.name.clone())
                .unwrap_or_else(|| package.to_string());
            let remover = connect_to_protocol::<fapps::AppRemoverMarker>().map_err(|e| {
                log::error!("P3: no AppRemover: {e:#}");
                fapps::InstallError::CleanupFailed
            })?;
            match remover.remove_app(account, &app_id, &name, documents).await {
                Ok(Ok(())) => {
                    log::info!("P3: {app_id} stopped and its folders removed ({documents:?})")
                }
                Ok(Err(fapps::RemoveAppError::Declined)) => {
                    log::info!("P3b: {app_id} declined to close; not uninstalled");
                    return Err(fapps::InstallError::AppBusy);
                }
                other => {
                    log::warn!("P3: cleaning up {app_id}: {other:?}");
                    return Err(fapps::InstallError::CleanupFailed);
                }
            }
        }
        if self.current_account().as_deref() != Some(account) {
            log::warn!("P3: account changed during uninstall of {package}; aborting");
            return Err(fapps::InstallError::NotLoggedIn);
        }

        let mut next = self.installed.borrow().clone();
        next.uninstall(package, account);
        next.prune();
        persist(&next).map_err(|e| {
            log::error!("P0: cannot write {INSTALLED_PATH}: {e:#}");
            fapps::InstallError::Storage
        })?;
        *self.installed.borrow_mut() = next;
        log::info!(
            "P3: {package} uninstalled for {account}; unpinned from the next boot if nobody has it"
        );
        drop(_guard);
        self.refresh_packaged().await;
        Ok(())
    }

    pub(crate) async fn pin(&self, urls: &[String]) -> Result<(), fapps::InstallError> {
        let Some(cache) = &self.cache else {
            return Err(fapps::InstallError::PinFailed);
        };
        let urls: Vec<_> = urls.iter().map(|url| fpkg::PackageUrl { url: url.clone() }).collect();
        match cache.set_upgradable_urls(&urls).await {
            Ok(Ok(())) => Ok(()),
            other => {
                log::warn!("P0: pinning failed: {other:?}");
                Err(fapps::InstallError::PinFailed)
            }
        }
    }

    /// P3b: what the logged-in account sees (never another account's installs).
    pub(crate) fn list(&self) -> Vec<fapps::InstalledPackage> {
        let installed = self.installed.borrow();
        let account = self.account.borrow();
        let pinned = installed::plan(&installed, &self.image).urls;
        let own = account.as_deref().and_then(|a| installed.accounts.get(a));
        let image_names = self.image_names();
        installed::visible(&installed, &self.image, &pinned, account.as_deref())
            .into_iter()
            .map(|url| {
                let name = installed::package(&url).map(|p| p.name).unwrap_or_default();
                fapps::InstalledPackage {
                    from_image: Some(self.image.contains(&url)),
                    installed: Some(own.is_some_and(|o| o.contains(&name))),
                    in_image: Some(image_names.contains(&name)),
                    url: Some(url),
                    ..Default::default()
                }
            })
            .collect()
    }

    /// The image's packages, by name.
    pub(crate) fn image_names(&self) -> std::collections::BTreeSet<String> {
        self.image.iter().filter_map(|u| installed::package(u)).map(|p| p.name).collect()
    }
}

/// P3b: the `app.ron` of a package directory just fetched.
pub(crate) async fn read_metadata(
    dir: &fio::DirectoryProxy,
) -> Result<camellia_apps::metadata::AppMetadata, Error> {
    let file = fuchsia_fs::directory::open_file(
        dir,
        camellia_apps::metadata::METADATA_PATH,
        fio::PERM_READABLE,
    )
    .await?;
    let text = fuchsia_fs::file::read_to_string(&file).await?;
    camellia_apps::metadata::parse_metadata(&text).map_err(|e| anyhow::anyhow!(e))
}

pub(crate) fn persist(installed: &Installed) -> Result<(), Error> {
    let text = ron::ser::to_string_pretty(installed, ron::ser::PrettyConfig::default())?;
    std::fs::write(INSTALLED_TMP, text).context("writing")?;
    std::fs::rename(INSTALLED_TMP, INSTALLED_PATH).context("renaming")?;
    Ok(())
}
