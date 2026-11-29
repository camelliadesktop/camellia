// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The account store on the system volume (u1_accounts_design.md §4).
//! Readable by design: it holds no secret that helps without a passphrase.

use crate::keys::{Slot, SlotKind};
use anyhow::{Context, Error, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const FORMAT_VERSION: u32 = 1;
const ACCOUNTS_FILE: &str = "accounts.json";
const ATTEMPTS_FILE: &str = "attempts.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Standard,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub display_name: String,
    pub role: Role,
    pub slots: Vec<Slot>,
    /// U7: added by an admin, whose passphrase is still the admin's
    /// temporary one; cleared by `SetFirstPassphrase`. Absent in records
    /// written before U7, which never had one.
    #[serde(default)]
    pub must_change_passphrase: bool,
}

impl Record {
    pub fn slot(&self, kind: SlotKind) -> Option<&Slot> {
        self.slots.iter().find(|s| s.kind == kind)
    }

    /// Replaces the slot of `slot.kind`.
    pub fn set_slot(&mut self, slot: Slot) {
        self.slots.retain(|s| s.kind != slot.kind);
        self.slots.push(slot);
    }
}

#[derive(Serialize, Deserialize)]
struct AccountsFile {
    version: u32,
    accounts: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
struct AttemptsFile {
    version: u32,
    failures: BTreeMap<String, u32>,
}

/// The two files under one directory.
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Store { dir: dir.into() }
    }

    /// The records, in creation order; none if there is no file yet. An
    /// unknown version or a parse failure is an error and the file is left
    /// alone: the daemon refuses to serve rather than start over.
    pub fn load_accounts(&self) -> Result<Vec<Record>, Error> {
        let Some(text) = read(&self.dir.join(ACCOUNTS_FILE))? else { return Ok(Vec::new()) };
        let file: AccountsFile = serde_json::from_str(&text).context("parsing accounts.json")?;
        if file.version != FORMAT_VERSION {
            bail!(
                "accounts.json has format version {}, this daemon reads {FORMAT_VERSION}",
                file.version
            );
        }
        Ok(file.accounts)
    }

    pub fn save_accounts(&self, accounts: &[Record]) -> Result<(), Error> {
        let file = AccountsFile { version: FORMAT_VERSION, accounts: accounts.to_vec() };
        write_atomically(&self.dir, ACCOUNTS_FILE, &serde_json::to_vec_pretty(&file)?)
    }

    /// Failure counts by account id. A damaged attempts file is not worth
    /// refusing to serve over, but resetting the counts would be a way to
    /// skip the waits, so it is an error too.
    pub fn load_attempts(&self) -> Result<BTreeMap<String, u32>, Error> {
        let Some(text) = read(&self.dir.join(ATTEMPTS_FILE))? else { return Ok(BTreeMap::new()) };
        let file: AttemptsFile = serde_json::from_str(&text).context("parsing attempts.json")?;
        if file.version != FORMAT_VERSION {
            bail!(
                "attempts.json has format version {}, this daemon reads {FORMAT_VERSION}",
                file.version
            );
        }
        Ok(file.failures)
    }

    pub fn save_attempts(&self, failures: &BTreeMap<String, u32>) -> Result<(), Error> {
        let file = AttemptsFile { version: FORMAT_VERSION, failures: failures.clone() };
        write_atomically(&self.dir, ATTEMPTS_FILE, &serde_json::to_vec_pretty(&file)?)
    }
}

fn read(path: &Path) -> Result<Option<String>, Error> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// `<name>.tmp`, synced, renamed over `<name>`: a reader sees the old file
/// or the new one, never part of one.
fn write_atomically(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), Error> {
    let tmp = dir.join(format!("{name}.tmp"));
    let mut file =
        std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
    file.write_all(bytes)?;
    file.sync_all().with_context(|| format!("syncing {}", tmp.display()))?;
    drop(file);
    std::fs::rename(&tmp, dir.join(name)).with_context(|| format!("renaming {name}.tmp"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{Kdf, Mvk};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("camellia_accounts_store_{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn record(id: &str) -> Record {
        let slot = Slot::wrap(
            id,
            SlotKind::Recovery,
            Kdf::HkdfSha256 { salt: vec![1; 32] },
            &[2; 32],
            &Mvk::generate(),
        );
        Record {
            id: id.into(),
            display_name: "Ζωή".into(),
            role: Role::Admin,
            slots: vec![slot],
            must_change_passphrase: false,
        }
    }

    /// U7: a record written before U7 has no flag, and loads as one that
    /// needs no change.
    #[test]
    fn a_record_without_the_flag_needs_no_change() {
        let store = Store::new(temp_dir("no_flag"));
        store.save_accounts(&[record("a")]).unwrap();
        let path = store.dir.join(ACCOUNTS_FILE);
        let mut file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let removed = file
            .pointer_mut("/accounts/0")
            .and_then(|a| a.as_object_mut())
            .and_then(|a| a.remove("must_change_passphrase"));
        assert_eq!(removed, Some(serde_json::Value::Bool(false)), "{file}");
        std::fs::write(&path, file.to_string()).unwrap();
        let loaded = store.load_accounts().unwrap();
        assert!(!loaded[0].must_change_passphrase);
    }

    #[test]
    fn records_round_trip_in_order() {
        let store = Store::new(temp_dir("round_trip"));
        assert_eq!(store.load_accounts().unwrap(), vec![]);
        let records = vec![record("b"), record("a")];
        store.save_accounts(&records).unwrap();
        assert_eq!(store.load_accounts().unwrap(), records);
        assert!(!store.dir.join("accounts.json.tmp").exists());
    }

    #[test]
    fn an_unknown_version_or_damage_is_refused_and_left_alone() {
        let dir = temp_dir("refused");
        let store = Store::new(&dir);
        std::fs::write(dir.join(ACCOUNTS_FILE), r#"{"version": 2, "accounts": []}"#).unwrap();
        assert!(store.load_accounts().is_err());
        std::fs::write(dir.join(ACCOUNTS_FILE), "{ not json").unwrap();
        assert!(store.load_accounts().is_err());
        assert_eq!(std::fs::read_to_string(dir.join(ACCOUNTS_FILE)).unwrap(), "{ not json");
        std::fs::write(dir.join(ATTEMPTS_FILE), "[]").unwrap();
        assert!(store.load_attempts().is_err());
    }

    #[test]
    fn attempts_round_trip() {
        let store = Store::new(temp_dir("attempts"));
        assert!(store.load_attempts().unwrap().is_empty());
        let counts = BTreeMap::from([("a".to_string(), 3), ("b".to_string(), 0)]);
        store.save_attempts(&counts).unwrap();
        assert_eq!(store.load_attempts().unwrap(), counts);
    }

    #[test]
    fn set_slot_replaces_by_kind() {
        let mut r = record("a");
        let replacement = Slot::wrap(
            "a",
            SlotKind::Recovery,
            Kdf::HkdfSha256 { salt: vec![9; 32] },
            &[2; 32],
            &Mvk::generate(),
        );
        r.set_slot(replacement.clone());
        assert_eq!(r.slots, vec![replacement]);
        assert!(r.slot(SlotKind::Passphrase).is_none());
    }
}
