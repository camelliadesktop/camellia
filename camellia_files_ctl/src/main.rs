// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `files-ctl` (S2) -- Open With from `ffx`, until the Files app exists.
//!
//! Like `settings-ctl`, `camellia_files_ctl` in the session is a namespace:
//! `camellia.files.OpenWith` and the user's `files/` folder (read/write) are
//! routed into it, and this binary runs inside it via
//!
//! ```sh
//! ffx component explore core/session-manager/session:session/camellia_files_ctl -l namespace \
//!     --tools fuchsia-pkg://fuchsia.com/camellia_files_ctl \
//!     -c 'files-ctl open-with org.camelliadesktop.CosmicHello Notes/hello.txt'
//! ```
//!
//! `put` and `cat` exist so a test can stage a file and check what an app
//! saved; it is a developer tool, as `settings-ctl` writes settings.

use anyhow::{Context, Error, bail};
use fidl_camellia_files as ffiles;
use fuchsia_component::client::connect_to_protocol;
use std::io::{ErrorKind, Write};
use std::path::Path;

const USAGE: &str = "\
usage:
  files-ctl put <path> <text>            write <text> to files/<path> (folders made)
  files-ctl fill <path> <MiB>            write a file of that size to files/<path>
  files-ctl size <path>                  print the size of files/<path> in bytes, or absent
  files-ctl rm <path>                    remove files/<path>, if it is there
  files-ctl cat <path>                   print files/<path>
  files-ctl ls [<path>]                  list files/<path>
  files-ctl open-with [--read-only] <app id> <path>...
                                         give files/<path>... to the app
";

/// The user's `files/`, routed here read/write.
const FILES: &str = "/files";

fn under_files(path: &str) -> Result<std::path::PathBuf, Error> {
    if path.starts_with('/') || path.split('/').any(|c| c == "..") {
        bail!("{path:?}: a path relative to files/, without ..");
    }
    Ok(Path::new(FILES).join(path))
}

#[fuchsia::main(logging = false)]
async fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["put", path, text @ ..] if !text.is_empty() => {
            let path = under_files(path)?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, text.join(" ")).with_context(|| format!("writing {path:?}"))?;
            println!("wrote {}", path.display());
        }
        ["fill", path, mib] => {
            let path = under_files(path)?;
            let mib: usize = mib.parse().with_context(|| format!("{mib:?}: a number of MiB"))?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut file = std::fs::File::create(&path)?;
            // Not zeros, which the filesystem could store as nothing.
            let block: Vec<u8> = (0..1usize << 20).map(|i| (i * 31 % 251) as u8).collect();
            for _ in 0..mib {
                file.write_all(&block).with_context(|| format!("writing {path:?}"))?;
            }
            println!("wrote {}", path.display());
        }
        ["size", path] => match std::fs::metadata(under_files(path)?) {
            Ok(metadata) => println!("{}", metadata.len()),
            Err(e) if e.kind() == ErrorKind::NotFound => println!("absent"),
            Err(e) => return Err(e.into()),
        },
        ["rm", path] => match std::fs::remove_file(under_files(path)?) {
            Ok(()) => println!("removed"),
            Err(e) if e.kind() == ErrorKind::NotFound => println!("absent"),
            Err(e) => return Err(e.into()),
        },
        ["cat", path] => {
            let path = under_files(path)?;
            print!(
                "{}",
                std::fs::read_to_string(&path).with_context(|| format!("reading {path:?}"))?
            );
        }
        ["ls"] | ["ls", _] => {
            let path = under_files(args.get(1).copied().unwrap_or(""))?;
            let mut names: Vec<String> = std::fs::read_dir(&path)
                .with_context(|| format!("listing {path:?}"))?
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            for n in names {
                println!("{n}");
            }
        }
        ["open-with", rest @ ..] => {
            let (writable, rest) = match rest {
                ["--read-only", rest @ ..] => (false, rest),
                rest => (true, rest),
            };
            let [app_id, paths @ ..] = rest else { bail!("{USAGE}") };
            if paths.is_empty() {
                bail!("{USAGE}");
            }
            let open_with = connect_to_protocol::<ffiles::OpenWithMarker>()?;
            let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
            match open_with.open(&paths, app_id, writable).await? {
                Ok(()) => println!("opened {} with {app_id}", paths.join(", ")),
                Err(e) => bail!("OpenWith refused: {e:?}"),
            }
        }
        _ => print!("{USAGE}"),
    }
    Ok(())
}
