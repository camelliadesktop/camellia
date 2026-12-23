// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G6 -- the privileged applications: those the window manager launches
//! itself because of what they are allowed to hold. P7c: each in its own
//! collection (`#settings`, `#store`), offered exactly what it uses, so one
//! cannot take the other's protocols.
//!
//! `camellia.settings.ConfigManager` and `ThemeManager` are offered into this
//! collection and nowhere else, so "who may change the desktop's settings" is
//! a fact of the component graph, exactly as E1 made "who may enumerate every
//! window" one with `#shell`. An application launched through
//! `element_manager` lives in the session's single `#elements` collection and
//! can never be offered them.
//!
//! The launch is E1's sequence (`shell.rs::launch_shell_surface`: create the
//! child, open its exposed directory, `CreateView2` with a token pair the WM
//! mints) joined to A8's `create_child_tile` -- so the result is an ordinary
//! **window**, not a shell surface: it has chrome, a ring, a shadow, a place
//! in the stacking order and an entry in `WatchWindows`. The application
//! declares client-side decorations over `WindowSelf` as every libcosmic
//! window does.
//!
//! One verb per privileged application (`WindowManager.OpenSettings`) rather
//! than a `Launch(url)`: the set is a build-time fact and one `.cml` names it.
//!
//! Design:
//! [documentation/g6_settings_app.md](../../../documentation/g6_settings_app.md) §2.1.

use anyhow::{Context, Error, anyhow};
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use fidl_fuchsia_io as fio;
use fidl_fuchsia_ui_app as ui_app;
use fuchsia_scenic::flatland::ViewCreationTokenPair;
use log::{info, warn};

use crate::layout::TileId;
use crate::wm::CamelliaWm;

/// The Settings application's collection and child (`camellia_wm.cml`).
pub(crate) const SETTINGS_COLLECTION: &str = "settings";
pub(crate) const SETTINGS_CHILD: &str = "settings";
pub(crate) const SETTINGS_URL: &str =
    "fuchsia-pkg://fuchsia.com/camellia_settings_app#meta/camellia_settings_app.cm";
/// P1a: its app id, as `apps.ron` lists it, so a launcher or dock matches the
/// running Settings window to its entry. The WM launches it itself, so no
/// element name carries it.
pub(crate) const SETTINGS_APP_ID: &str = "org.camelliadesktop.Settings";

/// P5: the Store, the second privileged application (Catalog,
/// StoreInstaller); its collection and child.
pub(crate) const STORE_COLLECTION: &str = "store";
pub(crate) const STORE_CHILD: &str = "store";
pub(crate) const STORE_URL: &str =
    "fuchsia-pkg://fuchsia.com/camellia_store_app#meta/camellia_store_app.cm";
pub(crate) const STORE_APP_ID: &str = "org.camelliadesktop.Store";

/// About Camellia window; its collection and child.
pub(crate) const ABOUT_COLLECTION: &str = "about";
pub(crate) const ABOUT_CHILD: &str = "about";
pub(crate) const ABOUT_URL: &str =
    "fuchsia-pkg://fuchsia.com/camellia_about#meta/camellia_about.cm";
pub(crate) const ABOUT_APP_ID: &str = "org.camelliadesktop.About";

/// M1: the System Monitor; its collection and child. `#monitor` is the only
/// place `camellia.apps.AppControl` and the platform's statistics
/// (`RootJobForInspect`, memory_monitor2's `MemoryMonitor`) are offered, and
/// the eng security policy names this moniker for `RootJobForInspect`.
pub(crate) const MONITOR_COLLECTION: &str = "monitor";
pub(crate) const MONITOR_CHILD: &str = "monitor";
pub(crate) const MONITOR_URL: &str =
    "fuchsia-pkg://fuchsia.com/camellia_monitor_app#meta/camellia_monitor_app.cm";
pub(crate) const MONITOR_APP_ID: &str = "org.camelliadesktop.SystemMonitor";

impl CamelliaWm {
    /// `WindowManager.OpenSettings`: raise the Settings window if it exists,
    /// else launch it.
    pub(crate) async fn open_settings(&mut self) -> Result<(), Error> {
        if let Some(tile) = self.shell.settings_tile.clone() {
            if self.tiles.contains_key(&tile) && !self.is_closing(&tile) {
                info!("G6: Settings is open; activating {tile}");
                return self.activate_tile(&tile);
            }
            // A stale record: the tile went without telling us (a crash mid
            // fade, say). Fall through and launch afresh.
            self.shell.settings_tile = None;
        }
        let tile = self
            .launch_privileged(
                SETTINGS_COLLECTION,
                SETTINGS_CHILD,
                SETTINGS_URL,
                SETTINGS_APP_ID,
                "Settings",
            )
            .await?;
        self.shell.settings_tile = Some(tile);
        Ok(())
    }

    /// P5: `WindowManager.OpenStore`: raise the Store window if it exists,
    /// else launch it.
    pub(crate) async fn open_store(&mut self) -> Result<(), Error> {
        if let Some(tile) = self.shell.store_tile.clone() {
            if self.tiles.contains_key(&tile) && !self.is_closing(&tile) {
                info!("P5: the Store is open; activating {tile}");
                return self.activate_tile(&tile);
            }
            self.shell.store_tile = None;
        }
        let tile = self
            .launch_privileged(STORE_COLLECTION, STORE_CHILD, STORE_URL, STORE_APP_ID, "Store")
            .await?;
        self.shell.store_tile = Some(tile);
        Ok(())
    }

    /// `WindowManager.OpenAbout`: raise the About Camellia window if it exists,
    /// else launch it.
    pub(crate) async fn open_about(&mut self) -> Result<(), Error> {
        if let Some(tile) = self.shell.about_tile.clone() {
            if self.tiles.contains_key(&tile) && !self.is_closing(&tile) {
                info!("About Camellia is open; activating {tile}");
                return self.activate_tile(&tile);
            }
            self.shell.about_tile = None;
        }
        let tile = self
            .launch_privileged(
                ABOUT_COLLECTION,
                ABOUT_CHILD,
                ABOUT_URL,
                ABOUT_APP_ID,
                "About Camellia",
            )
            .await?;
        self.shell.about_tile = Some(tile);
        Ok(())
    }

    /// M1: `WindowManager.OpenMonitor` and the `monitor` chord: raise the
    /// System Monitor's window if it exists, else launch it.
    pub(crate) async fn open_monitor(&mut self) -> Result<(), Error> {
        if let Some(tile) = self.shell.monitor_tile.clone() {
            if self.tiles.contains_key(&tile) && !self.is_closing(&tile) {
                info!("M1: the System Monitor is open; activating {tile}");
                return self.activate_tile(&tile);
            }
            self.shell.monitor_tile = None;
        }
        let tile = self
            .launch_privileged(
                MONITOR_COLLECTION,
                MONITOR_CHILD,
                MONITOR_URL,
                MONITOR_APP_ID,
                "System Monitor",
            )
            .await?;
        self.shell.monitor_tile = Some(tile);
        Ok(())
    }

    /// Create the child, connect its `ViewProvider`, mint the token pair, and
    /// hand the viewport half to A8's ordinary window path.
    async fn launch_privileged(
        &mut self,
        collection: &str,
        child_name: &str,
        url: &str,
        app_id: &str,
        title: &str,
    ) -> Result<TileId, Error> {
        if self.launch_hold().is_some() {
            return Err(anyhow!("the session may be ending; not launching {child_name}"));
        }
        info!("G6: launching privileged application {child_name} ({url})");
        let realm =
            self.realm.clone().ok_or_else(|| anyhow!("fuchsia.component.Realm unavailable"))?;

        // Destroy first, always (E1's rule): a child name left behind by a
        // previous WM instance would make `CreateChild` fail forever.
        let _ = destroy_privileged_child(&realm, collection, child_name).await;

        let child = fdecl::Child {
            name: Some(child_name.to_string()),
            url: Some(url.to_string()),
            startup: Some(fdecl::StartupMode::Lazy),
            ..Default::default()
        };
        realm
            .create_child(
                &fdecl::CollectionRef { name: collection.to_string() },
                &child,
                fcomponent::CreateChildArgs::default(),
            )
            .await
            .context("CreateChild transport")?
            .map_err(|e| anyhow!("CreateChild({child_name}) refused: {e:?}"))?;

        let (exposed_dir, exposed_server) = fidl::endpoints::create_proxy::<fio::DirectoryMarker>();
        realm
            .open_exposed_dir(
                &fdecl::ChildRef {
                    name: child_name.to_string(),
                    collection: Some(collection.to_string()),
                },
                exposed_server,
            )
            .await
            .context("OpenExposedDir transport")?
            .map_err(|e| anyhow!("OpenExposedDir({child_name}) refused: {e:?}"))?;

        let view_provider = fuchsia_component::client::connect_to_protocol_at_dir_root::<
            ui_app::ViewProviderMarker,
        >(&exposed_dir)
        .with_context(|| format!("{child_name} does not expose fuchsia.ui.app.ViewProvider"))?;

        let ViewCreationTokenPair { view_creation_token, viewport_creation_token } =
            ViewCreationTokenPair::new().context("minting a view token pair")?;
        view_provider
            .create_view2(ui_app::CreateView2Args {
                view_creation_token: Some(view_creation_token),
                ..Default::default()
            })
            .with_context(|| format!("CreateView2({child_name})"))?;

        // From here it is a window like any `PresentView`'d element: the
        // `ChildViewWatcher` path resolves its `ViewRef`, waits for a preferred
        // geometry, inserts and places it.
        let tile = self
            .create_child_tile(
                viewport_creation_token,
                Some(url.to_string()),
                Some(app_id.to_string()),
                Some(title.to_string()),
                crate::render::decorations::DecorationMode::Ssd,
                None,
            )
            .await
            .with_context(|| format!("creating {child_name}'s window"))?;
        self.queue_present();
        Ok(tile)
    }

    /// U8, M1 §10.7: the logged-in account changed (a logout, a switch), so
    /// every privileged window closes, unasked. They are the system's, not
    /// the account's -- `CloseApps` leaves them out so none can hold up a
    /// logout -- but what they show is the account's (Settings' pages, the
    /// Store's listing, the monitor's apps, graphs and last action), and the
    /// next account must not see it. A lock keeps them: the account is the
    /// same.
    ///
    /// Every window is tried and a failure is logged, never returned: the
    /// shell's relaunch that follows must not depend on it. (A broken scene
    /// still ends the WM at its next present.)
    pub(crate) fn close_privileged_windows(&mut self) {
        let tiles = [
            self.shell.settings_tile.clone(),
            self.shell.store_tile.clone(),
            self.shell.about_tile.clone(),
            self.shell.monitor_tile.clone(),
        ];
        for tile in tiles.into_iter().flatten() {
            if self.tiles.contains_key(&tile) {
                info!("U8: the account changed; closing the privileged window {tile}");
                if let Err(e) = self.close_tile_now(&tile) {
                    warn!("U8: closing the privileged window {tile}: {e:#}");
                }
            }
        }
    }

    /// Called from `remove_tile`: a privileged window that closed takes its
    /// component with it, so the next `OpenSettings` starts it fresh rather
    /// than finding a process with no window.
    pub(crate) fn on_privileged_tile_removed(&mut self, tile: &TileId) {
        let (collection, child) = if self.shell.settings_tile.as_ref() == Some(tile) {
            self.shell.settings_tile = None;
            (SETTINGS_COLLECTION, SETTINGS_CHILD)
        } else if self.shell.store_tile.as_ref() == Some(tile) {
            self.shell.store_tile = None;
            (STORE_COLLECTION, STORE_CHILD)
        } else if self.shell.about_tile.as_ref() == Some(tile) {
            self.shell.about_tile = None;
            (ABOUT_COLLECTION, ABOUT_CHILD)
        } else if self.shell.monitor_tile.as_ref() == Some(tile) {
            self.shell.monitor_tile = None;
            (MONITOR_COLLECTION, MONITOR_CHILD)
        } else {
            return;
        };
        if let Some(realm) = self.realm.clone() {
            crate::scope::jobs().spawn_local(async move {
                if let Err(e) = destroy_privileged_child(&realm, collection, child).await {
                    warn!("G6: destroying the {child} child: {e:?}");
                }
            });
        }
    }
}

async fn destroy_privileged_child(
    realm: &fcomponent::RealmProxy,
    collection: &str,
    child_name: &str,
) -> Result<(), Error> {
    realm
        .destroy_child(&fdecl::ChildRef {
            name: child_name.to_string(),
            collection: Some(collection.to_string()),
        })
        .await
        .context("DestroyChild transport")?
        .map_err(|e| anyhow!("DestroyChild refused: {e:?}"))
}
