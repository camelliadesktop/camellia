// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P7c: the catalogue (`Catalog`; p2, p5) and what it offers this device.

use super::*;

impl Store {
    /// P3: `camellia.apps.Catalog`.
    pub(crate) async fn serve_catalog(
        &self,
        mut stream: fapps::CatalogRequestStream,
    ) -> Result<(), Error> {
        while let Some(request) = stream.try_next().await? {
            match request {
                fapps::CatalogRequest::Refresh { responder } => {
                    responder.send(self.refresh_catalog().await)?;
                }
                fapps::CatalogRequest::List { responder } => match self.catalog_entries() {
                    Some(apps) => {
                        let system = self.system_offer().unwrap_or_default();
                        responder.send(Ok((&apps, &system)))?;
                    }
                    None => responder.send(Err(fapps::CatalogError::NoneYet))?,
                },
                fapps::CatalogRequest::GetListing { package, responder } => {
                    let text = match &*self.catalog.borrow() {
                        None => Err(fapps::CatalogError::NoneYet),
                        Some(c) => c
                            .by_package(&package)
                            .map(|app| {
                                let mut app = app.clone();
                                app.metadata.localize(&self.languages.borrow());
                                ron::to_string(&app).expect("a CatalogApp always serialises")
                            })
                            .ok_or(fapps::CatalogError::NotListed),
                    };
                    let reply = text.and_then(|text| {
                        let vmo = zx::Vmo::create(text.len() as u64)
                            .map_err(|_| fapps::CatalogError::Unavailable)?;
                        vmo.write(text.as_bytes(), 0)
                            .map_err(|_| fapps::CatalogError::Unavailable)?;
                        Ok(fidl_fuchsia_mem::Buffer { vmo, size: text.len() as u64 })
                    });
                    responder.send(reply)?;
                }
                fapps::CatalogRequest::GetIcon { package, responder } => {
                    let listed =
                        self.catalog.borrow().as_ref().map(|c| c.by_package(&package).is_some());
                    let reply = match listed {
                        None => Err(fapps::CatalogError::NoneYet),
                        Some(false) => Err(fapps::CatalogError::NotListed),
                        Some(true) => std::fs::read(catalog::icon_path(&package))
                            .map_err(|_| fapps::CatalogError::Unavailable)
                            .and_then(|bytes| {
                                let vmo = zx::Vmo::create(bytes.len() as u64)
                                    .map_err(|_| fapps::CatalogError::Unavailable)?;
                                vmo.write(&bytes, 0)
                                    .map_err(|_| fapps::CatalogError::Unavailable)?;
                                Ok(fidl_fuchsia_mem::Buffer { vmo, size: bytes.len() as u64 })
                            }),
                    };
                    responder.send(reply)?;
                }
                fapps::CatalogRequest::_UnknownMethod { ordinal, .. } => {
                    log::warn!("P3: unknown Catalog method {ordinal}");
                }
            }
        }
        Ok(())
    }

    /// P2: fetch the catalogue; on any failure keep the last good one.
    pub(crate) async fn refresh_catalog(&self) -> Result<u32, fapps::CatalogError> {
        use fuchsia_inspect::Property;
        self.catalog_refreshes.add(1);
        match catalog::fetch().await {
            Ok(c) => {
                let n = c.apps.len() as u32;
                log::info!("P2: catalogue refreshed: {n} app(s)");
                self.catalog_apps.set(n as u64);
                self.catalog_last_error.set("");
                *self.catalog.borrow_mut() = Some(c);
                Ok(n)
            }
            Err(e) => {
                self.catalog_failures.add(1);
                let (error, kind) = match e {
                    catalog::RefreshError::Unavailable(e) => {
                        (format!("{e:#}"), fapps::CatalogError::Unavailable)
                    }
                    catalog::RefreshError::Invalid(e) => (e, fapps::CatalogError::Invalid),
                };
                log::warn!("P2: catalogue refresh failed ({error}); keeping the last good one");
                self.catalog_last_error.set(&error);
                Err(kind)
            }
        }
    }

    /// The last good catalogue against what is pinned, `None` before one.
    pub(crate) fn catalog_entries(&self) -> Option<Vec<fapps::CatalogEntry>> {
        let catalog = self.catalog.borrow();
        let pinned = installed::plan(&self.installed.borrow(), &self.image).urls;
        Some(catalog::entries(
            catalog.as_ref()?,
            &self.packaged.borrow().apps,
            &pinned,
            &self.languages.borrow(),
        ))
    }

    /// P6: the catalogue's system update, when its release is newer than
    /// the running one.
    pub(crate) fn system_offer(&self) -> Option<String> {
        let catalog = self.catalog.borrow();
        let system = catalog.as_ref()?.system.as_ref()?;
        updates::system_is_newer(&system.version, self.running_version.as_deref())
            .then(|| system.update.clone())
    }
}
