// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `accounts-ctl` (U2) -- the accounts daemon from `ffx`, until the greeter
//! (U5) and the Settings pages (U7) exist.
//!
//! `camellia_accounts_ctl` in the session is a namespace: the three
//! `camellia.accounts` protocols and `user_root` are routed into it, and this
//! binary runs inside it via
//!
//! ```sh
//! ffx component explore core/session-manager/session:session/camellia_accounts_ctl \
//!     -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_accounts_ctl \
//!     -c 'accounts-ctl list'
//! ```
//!
//! Passphrases on the command line are acceptable only because this is an
//! eng developer tool; the greeter never has this path.

use anyhow::{Context, Error, anyhow, bail};
use fidl_camellia_accounts as fa;
use fuchsia_component::client::connect_to_protocol;
use std::path::Path;

const USAGE: &str = "\
usage (<account> is an id or a unique display name):
  accounts-ctl list | state | attempts <account>
  accounts-ctl create-first <name> <passphrase>
  accounts-ctl create <name> admin|standard <passphrase> <admin passphrase>
  accounts-ctl login <account> <passphrase> | unlock <passphrase> | lock | logout [--force]
  accounts-ctl passwd <old> <new> | recover <account> <recovery key> <new>
  accounts-ctl first-passphrase <account> <temporary> <new>
  accounts-ctl regen-recovery <passphrase> | rename <name>
  accounts-ctl role <account> admin|standard <admin passphrase>
  accounts-ctl remove <account> <admin passphrase> | check <name> <passphrase>
  accounts-ctl ls [<path>] | put <path> <text> | replace <path> <text> | cat <path> | rm <path>   (in the unlocked volume)
";

/// The unlocked account's volume root, routed here read/write.
const USER_ROOT: &str = "/user_root";

fn role_name(role: Option<fa::Role>) -> &'static str {
    match role {
        Some(fa::Role::Admin) => "admin",
        Some(fa::Role::Standard) => "standard",
        _ => "?",
    }
}

fn parse_role(text: &str) -> Result<fa::Role, Error> {
    match text {
        "admin" => Ok(fa::Role::Admin),
        "standard" => Ok(fa::Role::Standard),
        other => bail!("{other:?}: admin or standard"),
    }
}

fn state_name(state: Option<fa::SessionState>) -> &'static str {
    match state {
        Some(fa::SessionState::LoggedOut) => "logged-out",
        Some(fa::SessionState::Active) => "active",
        Some(fa::SessionState::Locked) => "locked",
        _ => "?",
    }
}

/// `Ok` or the daemon's error, by name.
fn check(result: Result<(), fa::AccountError>) -> Result<(), Error> {
    result.map_err(|e| anyhow!("{e:?}"))
}

async fn accounts() -> Result<Vec<fa::AccountInfo>, Error> {
    Ok(connect_to_protocol::<fa::GreeterMarker>()?.watch_accounts().await?)
}

/// An id, or the id of the one account with that display name.
async fn resolve(account: &str) -> Result<String, Error> {
    let all = accounts().await?;
    if all.iter().any(|a| a.id.as_deref() == Some(account)) {
        return Ok(account.to_string());
    }
    let named: Vec<&fa::AccountInfo> =
        all.iter().filter(|a| a.display_name.as_deref() == Some(account)).collect();
    match named.as_slice() {
        [one] => Ok(one.id.clone().unwrap_or_default()),
        [] => bail!("no account {account:?}"),
        _ => bail!("{} accounts are called {account:?}; use the id", named.len()),
    }
}

fn under_root(path: &str) -> Result<std::path::PathBuf, Error> {
    if path.starts_with('/') || path.split('/').any(|c| c == "..") {
        bail!("{path:?}: a path relative to the volume root, without ..");
    }
    Ok(Path::new(USER_ROOT).join(path))
}

fn print_new_account(id: &str, key: &[u8]) {
    println!("id {id}");
    println!("recovery key {}", String::from_utf8_lossy(key));
}

#[fuchsia::main(logging = false)]
async fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let greeter = || connect_to_protocol::<fa::GreeterMarker>();
    let session = || connect_to_protocol::<fa::SessionMarker>();
    let manager = || connect_to_protocol::<fa::AccountManagerMarker>();
    match args.as_slice() {
        ["list"] => {
            for a in accounts().await? {
                println!(
                    "{} {} {}",
                    a.id.unwrap_or_default(),
                    role_name(a.role),
                    a.display_name.unwrap_or_default()
                );
            }
        }
        ["state"] => {
            let status = session()?.watch_state().await?;
            match status.account {
                Some(a) => println!("{} {}", state_name(status.state), a.id.unwrap_or_default()),
                None => println!("{}", state_name(status.state)),
            }
        }
        ["attempts", account] => {
            let id = resolve(account).await?;
            let (failures, wait) =
                greeter()?.get_attempts(&id).await?.map_err(|e| anyhow!("{e:?}"))?;
            println!("failures {failures} retry-after-ms {}", wait / 1_000_000);
        }
        ["create-first", name, passphrase] => {
            let (id, key) = greeter()?
                .create_first_account(name, passphrase.as_bytes())
                .await?
                .map_err(|e| anyhow!("{e:?}"))?;
            print_new_account(&id, &key);
        }
        ["create", name, role, passphrase, admin] => {
            let id = manager()?
                .create(name, parse_role(role)?, passphrase.as_bytes(), admin.as_bytes())
                .await?
                .map_err(|e| anyhow!("{e:?}"))?;
            // U7: no recovery key -- the account gets one at its first login.
            println!("id {id}");
            println!("temporary passphrase; the account chooses its own at first login");
        }
        ["login", account, passphrase] => {
            let id = resolve(account).await?;
            check(greeter()?.login(&id, passphrase.as_bytes()).await?)?;
            println!("logged in {id}");
        }
        ["unlock", passphrase] => {
            check(greeter()?.unlock(passphrase.as_bytes()).await?)?;
            println!("unlocked");
        }
        ["lock"] => {
            check(session()?.lock().await?)?;
            println!("locked");
        }
        ["logout"] | ["logout", "--force"] => {
            // U4: apps are asked to close first; one that declines stops
            // the logout unless it is forced.
            let force = args.len() == 2;
            match session()?.logout(force).await? {
                Ok(()) => println!("logged out"),
                Err(fa::AccountError::AppsStillOpen) => {
                    bail!("an app declined to close; `logout --force` closes it anyway")
                }
                Err(e) => bail!("{e:?}"),
            }
        }
        ["passwd", old, new] => {
            check(manager()?.change_passphrase(old.as_bytes(), new.as_bytes()).await?)?;
            println!("passphrase changed");
        }
        ["recover", account, key, new] => {
            let id = resolve(account).await?;
            let key = greeter()?
                .recover(&id, key.as_bytes(), new.as_bytes())
                .await?
                .map_err(|e| anyhow!("{e:?}"))?;
            println!("passphrase replaced for {id}; log in with it");
            println!("recovery key {}", String::from_utf8_lossy(&key));
        }
        // U7: an account an admin added chooses its own passphrase.
        ["first-passphrase", account, temporary, new] => {
            let id = resolve(account).await?;
            let key = greeter()?
                .set_first_passphrase(&id, temporary.as_bytes(), new.as_bytes())
                .await?
                .map_err(|e| anyhow!("{e:?}"))?;
            println!("passphrase chosen for {id}; log in with it");
            println!("recovery key {}", String::from_utf8_lossy(&key));
        }
        ["regen-recovery", passphrase] => {
            let key = manager()?
                .regenerate_recovery_key(passphrase.as_bytes())
                .await?
                .map_err(|e| anyhow!("{e:?}"))?;
            println!("recovery key {}", String::from_utf8_lossy(&key));
        }
        ["rename", name] => {
            check(manager()?.set_display_name(name).await?)?;
            println!("renamed");
        }
        ["role", account, role, admin] => {
            let id = resolve(account).await?;
            check(manager()?.set_role(&id, parse_role(role)?, admin.as_bytes()).await?)?;
            println!("{id} is {role}");
        }
        ["remove", account, admin] => {
            let id = resolve(account).await?;
            check(manager()?.remove(&id, admin.as_bytes()).await?)?;
            println!("removed {id}");
        }
        ["check", name, passphrase] => {
            check(greeter()?.check_passphrase(name, passphrase.as_bytes()).await?)?;
            println!("acceptable");
        }
        ["ls"] | ["ls", _] => {
            let path = under_root(args.get(1).copied().unwrap_or(""))?;
            let mut names: Vec<String> = std::fs::read_dir(&path)
                .with_context(|| format!("listing {path:?} (is anyone logged in?)"))?
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            for n in names {
                println!("{n}");
            }
        }
        ["put", path, text @ ..] if !text.is_empty() => {
            let path = under_root(path)?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, text.join(" ")).with_context(|| format!("writing {path:?}"))?;
            println!("wrote {}", path.display());
        }
        // DEBT20: as an editor saves, a new file renamed over the old one
        // (`put` writes in place), so watchers see the name removed and added.
        ["replace", path, text @ ..] if !text.is_empty() => {
            let path = under_root(path)?;
            let mut temporary = path.clone().into_os_string();
            temporary.push(".accounts-ctl-tmp");
            std::fs::write(&temporary, text.join(" "))
                .with_context(|| format!("writing {temporary:?}"))?;
            std::fs::rename(&temporary, &path)
                .with_context(|| format!("renaming {temporary:?} over {path:?}"))?;
            println!("wrote {}", path.display());
        }
        ["cat", path] => {
            let path = under_root(path)?;
            print!(
                "{}",
                std::fs::read_to_string(&path).with_context(|| format!("reading {path:?}"))?
            );
        }
        // U6: the harness clears its account's per-user state with this.
        // S3.1: also an empty directory (a folder a scenario made in an app).
        ["rm", path] => {
            let path = under_root(path)?;
            let removed = if path.is_dir() {
                std::fs::remove_dir(&path)
            } else {
                std::fs::remove_file(&path)
            };
            match removed {
                Ok(()) => println!("removed {}", path.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    println!("absent {}", path.display())
                }
                Err(e) => return Err(e).with_context(|| format!("removing {path:?}")),
            }
        }
        _ => print!("{USAGE}"),
    }
    Ok(())
}
