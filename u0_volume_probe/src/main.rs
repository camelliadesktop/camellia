// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `volume-probe` (U0 spike) -- create, lock, remount and remove encrypted
//! Fxfs volumes in the data container, from the session.
//!
//! Like `settings-ctl`, `camellia_volume_probe` is a **namespace**: the data
//! container's `fuchsia.fs.startup.Volumes` and `volumes` directory are routed
//! into it, and this binary runs inside it via
//!
//! ```sh
//! ffx component explore core/session-manager/session:session/camellia_volume_probe \
//!     -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_volume_probe \
//!     -c 'volume-probe cycle alice'
//! ```
//!
//! Each invocation is one process, and a mount never outlives it: Fxfs calls
//! `Crypt.UnwrapKey` whenever it opens an object whose key is not cached, so
//! the crypt -- in-process or a child -- must live exactly as long as the
//! mount. Every command shuts down what it mounted before it returns.
//!
//! The keys come from a seed string through HKDF. This is a spike: it is not
//! a password KDF (U1/U2 use Argon2id) and no real data belongs in a probe
//! volume. See //src/camellia/documentation/u0_encrypted_volumes_spike.md.

use anyhow::{Context, Error, anyhow, bail};
use fidl::endpoints::{
    ClientEnd, DiscoverableProtocolMarker, ServerEnd, create_endpoints, create_proxy,
};
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use fidl_fuchsia_fs::AdminMarker;
use fidl_fuchsia_fs_startup::{CreateOptions, MountOptions, VolumeMarker, VolumesMarker};
use fidl_fuchsia_fxfs::{CryptManagementMarker, CryptMarker, KeyPurpose};
use fidl_fuchsia_io as fio;
use fuchsia_async as fasync;
use fuchsia_component::client::{
    connect_to_protocol, connect_to_protocol_at_dir_root, connect_to_protocol_at_dir_svc,
    connect_to_protocol_at_path,
};
use futures::StreamExt;
use futures::channel::mpsc;
use fxfs_crypt::{CryptService, Services};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use std::time::Instant;

const USAGE: &str = "\
usage:
  volume-probe list
  volume-probe cycle <name> [--crypt lib|child] [--seed <s>]
  volume-probe write <name> <text> [--crypt lib|child] [--seed <s>]
  volume-probe read <name> [--crypt lib|child] [--seed <s>]
  volume-probe remove <name>

<name> is [a-z0-9-], at most 32 characters; the volume is camellia-u0-<name>.
cycle: create -> write -> lock -> remount -> read -> wrong key -> remove.
write/read: open-or-create; run write, `ffx target reboot`, then read.";

/// Every probe volume carries this prefix, so the CLI cannot name the
/// container's own volumes (`blob`, `data`, `unencrypted`).
const VOLUME_PREFIX: &str = "camellia-u0-";
const VOLUMES_DIR: &str = "/volumes";
const PROBE_FILE: &str = "u0-probe.txt";
const CRYPT_COLLECTION: &str = "crypt";
const CRYPT_URL: &str = "#meta/fxfs-crypt.cm";
const DEFAULT_SEED: &str = "u0-spike";
const WRONG_SEED_SUFFIX: &str = "-wrong";

/// Wrapping-key ids, one per purpose (the deleted storage_manager's split).
const DATA_KEY_ID: u128 = 1;
const METADATA_KEY_ID: u128 = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
enum CryptMode {
    Lib,
    Child,
}

/// The two wrapping keys for one volume. Spike derivation: one root key
/// (`SHA-256(seed)`, where U1 will put Argon2id(password)), expanded per
/// purpose with HKDF-SHA256.
#[derive(Clone, PartialEq, Debug)]
struct Keys {
    data: [u8; 32],
    metadata: [u8; 32],
}

fn derive_keys(seed: &str) -> Keys {
    let root = Sha256::digest(seed.as_bytes());
    let hk = Hkdf::<Sha256>::new(None, &root);
    let mut data = [0u8; 32];
    let mut metadata = [0u8; 32];
    hk.expand(b"camellia-u0/data", &mut data).expect("32 bytes is a valid HKDF-SHA256 length");
    hk.expand(b"camellia-u0/metadata", &mut metadata)
        .expect("32 bytes is a valid HKDF-SHA256 length");
    Keys { data, metadata }
}

fn volume_name(name: &str) -> Result<String, Error> {
    let valid = !name.is_empty()
        && name.len() <= 32
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !valid {
        bail!("invalid volume name {name:?}: use [a-z0-9-], at most 32 characters");
    }
    Ok(format!("{VOLUME_PREFIX}{name}"))
}

/// A running crypt instance holding one volume's keys.
enum Crypt {
    /// `fxfs_crypt::CryptService` in this process, on **its own thread and
    /// executor**. It must not share a thread with I/O on the volume it
    /// serves: a synchronous `zx::Stream` read page-faults into Fxfs's pager,
    /// the pager calls `Crypt.UnwrapKey` back into this process, and a crypt
    /// on the blocked thread never answers (U0 finding, documentation §7).
    /// The channel must also be *bound* there: a request stream created on
    /// the main thread stays registered with the main executor wherever it
    /// is polled, so only the raw `ServerEnd` crosses.
    Lib {
        requests: mpsc::UnboundedSender<ServerEnd<CryptMarker>>,
        thread: std::thread::JoinHandle<()>,
    },
    /// `fxfs-crypt.cm` in `#crypt`; destroying it is what zeroizes the keys.
    Child { realm: fcomponent::RealmProxy, name: String, exposed: fio::DirectoryProxy },
}

impl Crypt {
    async fn start(mode: CryptMode, volume: &str, keys: &Keys) -> Result<Self, Error> {
        match mode {
            CryptMode::Lib => {
                let service = CryptService::new();
                for (id, key) in [(DATA_KEY_ID, keys.data), (METADATA_KEY_ID, keys.metadata)] {
                    service
                        .add_wrapping_key(id, key.to_vec())
                        .map_err(zx::Status::err_from_raw)
                        .context("AddWrappingKey")?;
                }
                service
                    .set_active_key(KeyPurpose::Data, DATA_KEY_ID)
                    .map_err(zx::Status::err_from_raw)
                    .context("SetActiveKey(data)")?;
                service
                    .set_active_key(KeyPurpose::Metadata, METADATA_KEY_ID)
                    .map_err(zx::Status::err_from_raw)
                    .context("SetActiveKey(metadata)")?;
                let (requests, incoming) = mpsc::unbounded::<ServerEnd<CryptMarker>>();
                let thread = std::thread::Builder::new()
                    .name("crypt".into())
                    .spawn(move || {
                        let service = &service;
                        fasync::LocalExecutor::default().run_singlethreaded(
                            incoming.for_each_concurrent(None, |server| async move {
                                let stream = server.into_stream();
                                if let Err(e) =
                                    service.handle_request(Services::Crypt(stream)).await
                                {
                                    eprintln!("crypt server: {e:?}");
                                }
                            }),
                        );
                    })
                    .context("spawning the crypt thread")?;
                Ok(Crypt::Lib { requests, thread })
            }
            CryptMode::Child => {
                let realm = connect_to_protocol::<fcomponent::RealmMarker>()?;
                let name = format!("crypt-{volume}");
                let child_ref = fdecl::ChildRef {
                    name: name.clone(),
                    collection: Some(CRYPT_COLLECTION.into()),
                };
                // A child left behind by a killed probe would make CreateChild
                // fail forever (E1's rule): destroy first, ignore the answer.
                let _ = realm.destroy_child(&child_ref).await;
                realm
                    .create_child(
                        &fdecl::CollectionRef { name: CRYPT_COLLECTION.into() },
                        &fdecl::Child {
                            name: Some(name.clone()),
                            url: Some(CRYPT_URL.into()),
                            startup: Some(fdecl::StartupMode::Lazy),
                            ..Default::default()
                        },
                        fcomponent::CreateChildArgs::default(),
                    )
                    .await
                    .context("CreateChild transport")?
                    .map_err(|e| anyhow!("CreateChild({name}) refused: {e:?}"))?;
                let (exposed, server) = create_proxy::<fio::DirectoryMarker>();
                realm
                    .open_exposed_dir(&child_ref, server)
                    .await
                    .context("OpenExposedDir transport")?
                    .map_err(|e| anyhow!("OpenExposedDir({name}) refused: {e:?}"))?;

                let management =
                    connect_to_protocol_at_dir_root::<CryptManagementMarker>(&exposed)?;
                for (id, key) in [(DATA_KEY_ID, keys.data), (METADATA_KEY_ID, keys.metadata)] {
                    management
                        .add_wrapping_key(&id.to_le_bytes(), &key)
                        .await?
                        .map_err(zx::Status::err_from_raw)
                        .context("AddWrappingKey")?;
                }
                for (purpose, id) in
                    [(KeyPurpose::Data, DATA_KEY_ID), (KeyPurpose::Metadata, METADATA_KEY_ID)]
                {
                    management
                        .set_active_key(purpose, &id.to_le_bytes())
                        .await?
                        .map_err(zx::Status::err_from_raw)
                        .with_context(|| format!("SetActiveKey({purpose:?})"))?;
                }
                Ok(Crypt::Child { realm, name, exposed })
            }
        }
    }

    /// A fresh `Crypt` client end for one `Create`/`Mount`.
    fn client(&mut self) -> Result<ClientEnd<CryptMarker>, Error> {
        match self {
            Crypt::Lib { requests, .. } => {
                let (client, server) = create_endpoints::<CryptMarker>();
                requests.unbounded_send(server).context("the crypt thread has exited")?;
                Ok(client)
            }
            Crypt::Child { exposed, .. } => {
                let (client, server) = create_endpoints::<CryptMarker>();
                exposed
                    .open(
                        CryptMarker::PROTOCOL_NAME,
                        fio::Flags::PROTOCOL_SERVICE,
                        &fio::Options::default(),
                        server.into_channel(),
                    )
                    .context("opening fuchsia.fxfs.Crypt in the crypt child")?;
                Ok(client)
            }
        }
    }

    /// Drop the keys. Call only after the volume it serves has shut down.
    async fn stop(self) -> Result<(), Error> {
        match self {
            Crypt::Lib { requests, thread } => {
                // The thread ends once Fxfs has closed every Crypt channel,
                // which `Admin.Shutdown` (or a refused mount) guarantees; a
                // hang here would mean a mount still holds the keys.
                drop(requests);
                thread.join().map_err(|_| anyhow!("the crypt thread panicked"))
            }
            Crypt::Child { realm, name, exposed } => {
                drop(exposed);
                realm
                    .destroy_child(&fdecl::ChildRef {
                        name: name.clone(),
                        collection: Some(CRYPT_COLLECTION.into()),
                    })
                    .await
                    .context("DestroyChild transport")?
                    .map_err(|e| anyhow!("DestroyChild({name}) refused: {e:?}"))
            }
        }
    }
}

/// A mounted volume: its exposed directory (for `Admin`) and its root, plus
/// the crypt that must outlive it.
struct Mounted {
    exposed: fio::DirectoryProxy,
    root: fio::DirectoryProxy,
    crypt: Crypt,
}

impl Mounted {
    /// Lock: shut the volume down, then drop the keys. The order matters --
    /// Fxfs may still unwrap keys while flushing.
    async fn lock(self) -> Result<(), Error> {
        let Mounted { exposed, root, crypt } = self;
        drop(root);
        connect_to_protocol_at_dir_svc::<AdminMarker>(&exposed)?
            .shutdown()
            .await
            .context("Admin.Shutdown")?;
        crypt.stop().await
    }
}

fn mount_options(crypt: &mut Crypt) -> Result<MountOptions, Error> {
    Ok(MountOptions { crypt: Some(crypt.client()?), ..Default::default() })
}

async fn open_root(exposed: &fio::DirectoryProxy) -> Result<fio::DirectoryProxy, Error> {
    fuchsia_fs::directory::open_directory(exposed, "root", fio::PERM_READABLE | fio::PERM_WRITABLE)
        .await
        .context("opening the volume's root")
}

async fn exists(volume: &str) -> Result<bool, Error> {
    let dir = fuchsia_fs::directory::open_in_namespace(VOLUMES_DIR, fio::PERM_READABLE)?;
    let entries = fuchsia_fs::directory::readdir(&dir).await?;
    Ok(entries.iter().any(|e| e.name == volume))
}

async fn create(volume: &str, mut crypt: Crypt) -> Result<Mounted, Error> {
    let (exposed, server) = create_proxy::<fio::DirectoryMarker>();
    let options = mount_options(&mut crypt)?;
    connect_to_protocol::<VolumesMarker>()?
        .create(volume, server, CreateOptions::default(), options)
        .await
        .context("Volumes.Create transport")?
        .map_err(zx::Status::err_from_raw)
        .with_context(|| format!("Volumes.Create({volume})"))?;
    let root = open_root(&exposed).await?;
    Ok(Mounted { exposed, root, crypt })
}

async fn mount(volume: &str, mut crypt: Crypt) -> Result<Mounted, (Error, Crypt)> {
    let attempt = async {
        let (exposed, server) = create_proxy::<fio::DirectoryMarker>();
        let options = mount_options(&mut crypt)?;
        connect_to_protocol_at_path::<VolumeMarker>(&format!("{VOLUMES_DIR}/{volume}"))?
            .mount(server, options)
            .await
            .context("Volume.Mount transport")?
            .map_err(zx::Status::err_from_raw)
            .with_context(|| format!("Volume.Mount({volume})"))?;
        let root = open_root(&exposed).await?;
        Ok::<_, Error>((exposed, root))
    }
    .await;
    match attempt {
        Ok((exposed, root)) => Ok(Mounted { exposed, root, crypt }),
        Err(e) => Err((e, crypt)),
    }
}

async fn remove(volume: &str) -> Result<(), Error> {
    connect_to_protocol::<VolumesMarker>()?
        .remove(volume)
        .await
        .context("Volumes.Remove transport")?
        .map_err(zx::Status::err_from_raw)
        .with_context(|| format!("Volumes.Remove({volume})"))
}

async fn write_probe_file(root: &fio::DirectoryProxy, text: &str) -> Result<(), Error> {
    let file = fuchsia_fs::directory::open_file(
        root,
        PROBE_FILE,
        fio::Flags::FLAG_MAYBE_CREATE | fio::Flags::FILE_TRUNCATE | fio::PERM_WRITABLE,
    )
    .await?;
    fuchsia_fs::file::write(&file, text).await?;
    file.sync().await?.map_err(zx::Status::err_from_raw).context("sync")?;
    file.close().await?.map_err(zx::Status::err_from_raw).context("close")?;
    Ok(())
}

async fn read_probe_file(root: &fio::DirectoryProxy) -> Result<String, Error> {
    Ok(fuchsia_fs::directory::read_file_to_string(root, PROBE_FILE).await?)
}

/// Prints one step's outcome and its wall time; returns whether it passed.
fn report(step: &str, start: Instant, outcome: &Result<String, Error>) -> bool {
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    match outcome {
        Ok(detail) => println!("PASS  {step:<28} {ms:>8.1} ms  {detail}"),
        Err(e) => println!("FAIL  {step:<28} {ms:>8.1} ms  {e:#}"),
    }
    outcome.is_ok()
}

async fn cmd_list() -> Result<(), Error> {
    let dir = fuchsia_fs::directory::open_in_namespace(VOLUMES_DIR, fio::PERM_READABLE)
        .context("/volumes is not routed to this component")?;
    for entry in fuchsia_fs::directory::readdir(&dir).await? {
        println!("{}", entry.name);
    }
    Ok(())
}

async fn cmd_cycle(volume: &str, mode: CryptMode, seed: &str) -> Result<(), Error> {
    let keys = derive_keys(seed);
    let wrong = derive_keys(&format!("{seed}{WRONG_SEED_SUFFIX}"));
    let text = format!("U0 probe, crypt={mode:?}");
    println!("cycle {volume} (crypt={mode:?})");

    if exists(volume).await? {
        bail!("{volume} already exists; `volume-probe remove` it first");
    }

    // 1. Create with key A, write.
    let t = Instant::now();
    let mounted = create(volume, Crypt::start(mode, volume, &keys).await?).await;
    let mounted = match mounted {
        Ok(m) => {
            report("create (key A)", t, &Ok(String::new()));
            m
        }
        Err(e) => {
            report("create (key A)", t, &Err(e));
            bail!("cannot continue");
        }
    };
    let t = Instant::now();
    let wrote = write_probe_file(&mounted.root, &text).await.map(|()| format!("{text:?}"));
    let wrote_ok = report("write", t, &wrote);

    // 2. Lock.
    let t = Instant::now();
    let locked = mounted.lock().await.map(|()| String::new());
    if !report("lock (shutdown + drop keys)", t, &locked) {
        bail!("cannot continue");
    }

    // 3. Remount with key A, read back.
    let t = Instant::now();
    let mut all_passed = wrote_ok;
    match mount(volume, Crypt::start(mode, volume, &keys).await?).await {
        Ok(m) => {
            report("remount (key A)", t, &Ok(String::new()));
            let t = Instant::now();
            let read = read_probe_file(&m.root).await.and_then(|got| {
                if got == text { Ok(format!("{got:?}")) } else { bail!("read back {got:?}") }
            });
            all_passed &= report("read back", t, &read);
            let t = Instant::now();
            all_passed &= report("lock", t, &m.lock().await.map(|()| String::new()));
        }
        Err((e, crypt)) => {
            all_passed = false;
            report("remount (key A)", t, &Err(e));
            crypt.stop().await?;
        }
    }

    // 4. Mount with key B: must refuse. A mount that succeeds and reads
    // garbage is also a finding; record whichever happens.
    let t = Instant::now();
    match mount(volume, Crypt::start(mode, volume, &wrong).await?).await {
        Err((e, crypt)) => {
            report("wrong key refused", t, &Ok(format!("{e:#}")));
            crypt.stop().await?;
        }
        Ok(m) => {
            all_passed = false;
            let read = read_probe_file(&m.root).await;
            report(
                "wrong key refused",
                t,
                &Err(anyhow!(
                    "mounted with key B; read gave {:?}",
                    read.map_err(|e| e.to_string())
                )),
            );
            m.lock().await?;
        }
    }

    // 5. Remove.
    let t = Instant::now();
    all_passed &= report("remove", t, &remove(volume).await.map(|()| String::new()));
    let t = Instant::now();
    all_passed &= report(
        "gone from /volumes",
        t,
        &exists(volume)
            .await
            .and_then(|e| if e { bail!("still listed") } else { Ok(String::new()) }),
    );

    if !all_passed {
        bail!("cycle {volume}: at least one step failed");
    }
    println!("cycle {volume}: all steps passed");
    Ok(())
}

/// Open-or-create and mount; the persistence check's two halves share it.
async fn open_or_create(volume: &str, mode: CryptMode, seed: &str) -> Result<Mounted, Error> {
    let crypt = Crypt::start(mode, volume, &derive_keys(seed)).await?;
    if exists(volume).await? {
        mount(volume, crypt).await.map_err(|(e, _crypt)| e)
    } else {
        println!("{volume} does not exist; creating it");
        create(volume, crypt).await
    }
}

async fn cmd_write(volume: &str, text: &str, mode: CryptMode, seed: &str) -> Result<(), Error> {
    let mounted = open_or_create(volume, mode, seed).await?;
    let wrote = write_probe_file(&mounted.root, text).await;
    mounted.lock().await?;
    wrote?;
    println!("wrote {text:?} to {volume}/{PROBE_FILE}; now `ffx target reboot` and `read`");
    Ok(())
}

async fn cmd_read(volume: &str, mode: CryptMode, seed: &str) -> Result<(), Error> {
    if !exists(volume).await? {
        bail!("{volume} does not exist (FEMU restarts wipe the disk; use `ffx target reboot`)");
    }
    let mounted = open_or_create(volume, mode, seed).await?;
    let read = read_probe_file(&mounted.root).await;
    mounted.lock().await?;
    println!("{volume}/{PROBE_FILE}: {:?}", read?);
    Ok(())
}

struct Args {
    command: String,
    positional: Vec<String>,
    mode: CryptMode,
    seed: String,
}

fn parse_args(raw: impl Iterator<Item = String>) -> Result<Args, Error> {
    let mut raw = raw.peekable();
    let command = raw.next().ok_or_else(|| anyhow!("missing command"))?;
    let mut positional = Vec::new();
    let mut mode = CryptMode::Lib;
    let mut seed = DEFAULT_SEED.to_string();
    while let Some(arg) = raw.next() {
        match arg.as_str() {
            "--crypt" => {
                mode = match raw.next().as_deref() {
                    Some("lib") => CryptMode::Lib,
                    Some("child") => CryptMode::Child,
                    other => bail!("--crypt takes lib|child, got {other:?}"),
                }
            }
            "--seed" => seed = raw.next().ok_or_else(|| anyhow!("--seed takes a value"))?,
            _ => positional.push(arg),
        }
    }
    Ok(Args { command, positional, mode, seed })
}

#[fuchsia::main(logging_tags = ["volume-probe"])]
async fn main() -> Result<(), Error> {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(_) => {
            println!("{USAGE}");
            return Ok(());
        }
    };
    let Args { command, positional, mode, seed } = args;
    let p: Vec<&str> = positional.iter().map(String::as_str).collect();
    let result = match (command.as_str(), p.as_slice()) {
        ("list", []) => cmd_list().await,
        ("cycle", [name]) => cmd_cycle(&volume_name(name)?, mode, &seed).await,
        ("write", [name, text]) => cmd_write(&volume_name(name)?, text, mode, &seed).await,
        ("read", [name]) => cmd_read(&volume_name(name)?, mode, &seed).await,
        ("remove", [name]) => remove(&volume_name(name)?).await.map(|()| println!("removed")),
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    };
    // `ffx component explore -c` shows stdout only; the returned error
    // reaches the log.
    if let Err(e) = &result {
        println!("error: {e:#}");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_deterministic_and_purpose_separated() {
        let a = derive_keys("alice");
        assert_eq!(a, derive_keys("alice"));
        assert_ne!(a.data, a.metadata);
        let b = derive_keys("alice-wrong");
        assert_ne!(a.data, b.data);
        assert_ne!(a.metadata, b.metadata);
    }

    #[test]
    fn volume_names_are_prefixed_and_guarded() {
        assert_eq!(volume_name("alice").unwrap(), "camellia-u0-alice");
        assert_eq!(volume_name("a-1").unwrap(), "camellia-u0-a-1");
        for bad in ["", "data", "Alice", "a/b", "..", "a b", &"x".repeat(33)] {
            if bad == "data" {
                // Allowed as a suffix: it can only ever name camellia-u0-data.
                assert_eq!(volume_name(bad).unwrap(), "camellia-u0-data");
                continue;
            }
            assert!(volume_name(bad).is_err(), "{bad:?} accepted");
        }
    }

    #[test]
    fn args_parse_flags_anywhere() {
        let a = parse_args(
            ["cycle", "--crypt", "child", "bob", "--seed", "s"].into_iter().map(String::from),
        )
        .unwrap();
        assert_eq!(a.command, "cycle");
        assert_eq!(a.positional, vec!["bob"]);
        assert_eq!(a.mode, CryptMode::Child);
        assert_eq!(a.seed, "s");
        assert!(parse_args(["cycle", "--crypt", "tpm"].into_iter().map(String::from)).is_err());
    }
}
