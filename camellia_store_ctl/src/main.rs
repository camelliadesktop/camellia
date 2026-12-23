// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `store-ctl` (P0 step 3) -- install, update and uninstall from `ffx`, until
//! the Store app (P5).
//!
//! Like `files-ctl`, `camellia_store_ctl` in the session is a namespace:
//! `camellia.apps.Installer` is routed into it, and this binary runs inside
//! it via
//!
//! ```sh
//! ffx component explore core/session-manager/session:session/camellia_store_ctl -l namespace \
//!     --tools fuchsia-pkg://fuchsia.com/camellia_store_ctl \
//!     -c 'store-ctl install fuchsia-pkg://camelliadesktop.org/camellia_play?hash=... me'
//! ```
//!
//! See //src/camellia/documentation/p0_software_delivery_spike.md.

use anyhow::{Error, bail};
use fidl_camellia_apps as fapps;
use fuchsia_component::client::connect_to_protocol;

const USAGE: &str = "\
usage (installs and uninstalls are the logged-in account's):
  store-ctl install <package>                the catalogue's version (also updates)
  store-ctl install <pinned url>             that exact version
  store-ctl uninstall <package> keep|delete  ask it to close, delete its hidden
                                             folder, and keep (in Application
                                             Data/Uninstalled) or delete its
                                             documents; an image app: its update
  store-ctl list                             what is pinned now
  store-ctl catalog                          what the last good catalogue offers
  store-ctl catalog refresh                  fetch the catalogue now
  store-ctl listing <package>                one app's whole catalogue entry
  store-ctl system-update [<pinned url>]     stage a system update (default: the
                                             catalogue's), reboot held
  store-ctl restart                          restart into the staged update
  store-ctl check-updates                    the automatic update check, now
  store-ctl permissions                      each app's permissions, granted or not
  store-ctl allow|deny <app id> <permission> grant or revoke one (next start)
  store-ctl size <app id>                    its package, shared, data and documents bytes
  store-ctl disk                             free space now: bytes, level (notifies)
  store-ctl disk simulate <bytes>|clear      for tests: read this as the free space
";

#[fuchsia::main(logging = false)]
async fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let installer = || connect_to_protocol::<fapps::InstallerMarker>();
    let catalog = || connect_to_protocol::<fapps::CatalogMarker>();
    match args.as_slice() {
        ["install", url] if url.contains("://") => match installer()?.install(url).await? {
            Ok(()) => println!("installed {url}"),
            Err(e) => bail!("install failed: {e:?}"),
        },
        ["install", package] => match installer()?.install_from_catalog(package).await? {
            Ok(()) => println!("installed the catalogue's {package}"),
            Err(e) => bail!("install failed: {e:?}"),
        },
        ["catalog", "refresh"] => match catalog()?.refresh().await? {
            Ok(n) => println!("catalogue refreshed: {n} app(s)"),
            Err(e) => bail!("refresh failed: {e:?} (the last good catalogue is kept)"),
        },
        ["catalog"] => match catalog()?.list().await? {
            Ok((apps, system)) => {
                for app in apps {
                    let installed = app.installed_version.as_deref().unwrap_or("-");
                    let flag = if app.update_available.unwrap_or(false) {
                        "  update available"
                    } else {
                        ""
                    };
                    println!(
                        "{:<28} {:<12} {:<8} installed {:<8}{flag}",
                        app.package.unwrap_or_default(),
                        app.name.unwrap_or_default(),
                        app.version.unwrap_or_default(),
                        installed
                    );
                }
                if !system.is_empty() {
                    println!("system update: {system}");
                }
            }
            Err(e) => bail!("no catalogue: {e:?}"),
        },
        ["system-update"] => match installer()?.start_system_update("").await? {
            Ok(()) => println!("system update started from the catalogue's release"),
            Err(e) => bail!("system update failed: {e:?}"),
        },
        ["uninstall", package, choice @ ("keep" | "delete")] => {
            let documents = if *choice == "keep" {
                fidl_camellia_files::AppDocuments::Keep
            } else {
                fidl_camellia_files::AppDocuments::Delete
            };
            match installer()?.uninstall(package, documents).await? {
                Ok(()) => println!("uninstalled {package} (documents: {choice})"),
                Err(e) => bail!("uninstall failed: {e:?}"),
            }
        }
        // P7: the logged-in account's permission decisions.
        ["permissions"] => {
            let permissions = connect_to_protocol::<fapps::AppsMarker>()?;
            match permissions.list().await? {
                Ok(apps) => {
                    for app in apps {
                        println!(
                            "{} ({})",
                            app.app_id.unwrap_or_default(),
                            app.name.unwrap_or_default()
                        );
                        for p in app.permissions.unwrap_or_default() {
                            println!(
                                "  {:<16} {:<8} {}",
                                p.name.unwrap_or_default(),
                                if p.granted.unwrap_or(false) { "granted" } else { "denied" },
                                p.title.unwrap_or_default()
                            );
                        }
                    }
                }
                Err(e) => bail!("permissions: {e:?}"),
            }
        }
        // M1: one app's sizes, as Settings > Apps shows them, in bytes.
        ["size", app_id] => {
            let apps = connect_to_protocol::<fapps::AppsMarker>()?;
            let info = match apps.list().await? {
                Ok(list) => list.into_iter().find(|a| a.app_id.as_deref() == Some(*app_id)),
                Err(e) => bail!("size: {e:?}"),
            };
            let Some(info) = info else {
                bail!("size: {app_id} is not one of this account's apps")
            };
            let (data, documents) = match apps.get_storage(app_id).await? {
                Ok(usage) => usage,
                Err(e) => bail!("size: {e:?}"),
            };
            println!(
                "{app_id}: package {} shared {} data {} documents {}",
                info.package_bytes.map_or_else(|| "unknown".into(), |b| b.to_string()),
                info.shared_bytes.map_or_else(|| "unknown".into(), |b| b.to_string()),
                data,
                documents
            );
        }
        // M1: the free-space check, and its test override.
        ["disk"] => match installer()?.check_disk_space().await? {
            // The bindings flatten the `DiskSpace` payload to a tuple.
            Ok((total_bytes, free_bytes, level, simulated)) => println!(
                "disk: free {} of {} level {}{}",
                free_bytes,
                total_bytes,
                match level {
                    fapps::DiskSpaceLevel::Ok => "ok".to_string(),
                    fapps::DiskSpaceLevel::Low => "low".to_string(),
                    fapps::DiskSpaceLevel::Critical => "critical".to_string(),
                    other => format!("{other:?}"),
                },
                if simulated { " (simulated)" } else { "" }
            ),
            Err(e) => bail!("disk: {e:?}"),
        },
        ["disk", "simulate", bytes] => {
            let free_bytes: u64 =
                bytes.parse().map_err(|_| anyhow::anyhow!("not bytes: {bytes}"))?;
            installer()?
                .simulate_free_space(&fapps::InstallerSimulateFreeSpaceRequest {
                    free_bytes: Some(free_bytes),
                    ..Default::default()
                })
                .await?;
            println!("disk: free space simulated at {free_bytes}; `store-ctl disk` checks");
        }
        ["disk", "clear"] => {
            installer()?.simulate_free_space(&Default::default()).await?;
            println!("disk: the real free space again; `store-ctl disk` checks");
        }
        [verb @ ("allow" | "deny"), app_id, permission] => {
            let permissions = connect_to_protocol::<fapps::AppsMarker>()?;
            match permissions.set_permission(app_id, permission, *verb == "allow").await? {
                Ok(()) => println!(
                    "{app_id}: {permission} {}; applies the next time it starts",
                    if *verb == "allow" { "allowed" } else { "denied" }
                ),
                Err(e) => bail!("{verb} failed: {e:?}"),
            }
        }
        ["listing", package] => match catalog()?.get_listing(package).await? {
            Ok(buffer) => {
                let mut bytes = vec![0; buffer.size as usize];
                buffer.vmo.read(&mut bytes, 0)?;
                println!("{}", String::from_utf8_lossy(&bytes));
            }
            Err(e) => bail!("no listing: {e:?}"),
        },
        ["system-update", url] => match installer()?.start_system_update(url).await? {
            Ok(()) => {
                println!("system update started; a notification asks to restart when it is staged")
            }
            Err(e) => bail!("system update failed: {e:?}"),
        },
        // P6: the automatic check, now.
        ["check-updates"] => match installer()?.check_for_updates().await? {
            Ok(check) => {
                let updated = check.updated.unwrap_or_default();
                let failed = check.failed.unwrap_or_default();
                println!(
                    "updated: {}\nfailed: {}\nsystem update started: {}",
                    if updated.is_empty() { "none".into() } else { updated.join(", ") },
                    if failed.is_empty() { "none".into() } else { failed.join(", ") },
                    check.system_update_started.unwrap_or(false),
                );
            }
            Err(e) => bail!("check failed: {e:?}"),
        },
        ["restart"] => match installer()?.restart_for_update().await? {
            Ok(()) => println!("restarting"),
            Err(e) => bail!("restart failed: {e:?}"),
        },
        ["list"] => {
            for package in installer()?.list().await? {
                let url = package.url.unwrap_or_default();
                let tag =
                    match (package.from_image.unwrap_or(false), package.installed.unwrap_or(false))
                    {
                        (_, true) => "installed",
                        (true, false) => "image",
                        (false, false) => "",
                    };
                println!("{url}  {tag}");
            }
        }
        _ => print!("{USAGE}"),
    }
    Ok(())
}
