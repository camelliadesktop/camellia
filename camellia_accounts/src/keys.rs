// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The volume master key, the slots that wrap it, and the Fxfs keys derived
//! from it (u1_accounts_design.md §3).

use crate::kdf;
use crate::secret::Secret;
use aes_gcm_siv::Aes256GcmSiv;
use aes_gcm_siv::aead::{Aead, KeyInit, Payload};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// The associated data's prefix: the format version of a slot.
const AAD_PREFIX: &str = "camellia.accounts/v1";
const DATA_INFO: &[u8] = b"camellia.accounts/v1/fxfs-data";
const METADATA_INFO: &[u8] = b"camellia.accounts/v1/fxfs-metadata";

/// `n` random bytes from the kernel.
pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    zx::cprng_draw(&mut bytes);
    bytes
}

/// The volume master key: 256 random bits, made once per account.
pub struct Mvk(Secret<[u8; 32]>);

/// The two wrapping keys Fxfs is given for one volume.
pub struct FxfsKeys {
    pub data: Secret<[u8; 32]>,
    pub metadata: Secret<[u8; 32]>,
}

impl Mvk {
    pub fn generate() -> Self {
        Mvk(Secret::new(random::<32>()))
    }

    pub fn fxfs_keys(&self) -> FxfsKeys {
        let hk = Hkdf::<Sha256>::new(None, self.0.as_ref());
        let mut data = Secret::new([0u8; 32]);
        let mut metadata = Secret::new([0u8; 32]);
        hk.expand(DATA_INFO, data.as_mut()).expect("32 bytes is a valid HKDF-SHA256 length");
        hk.expand(METADATA_INFO, metadata.as_mut())
            .expect("32 bytes is a valid HKDF-SHA256 length");
        FxfsKeys { data, metadata }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlotKind {
    Passphrase,
    Recovery,
}

impl SlotKind {
    fn name(self) -> &'static str {
        match self {
            SlotKind::Passphrase => "passphrase",
            SlotKind::Recovery => "recovery",
        }
    }
}

/// How a slot's key-encryption key is made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "alg")]
pub enum Kdf {
    #[serde(rename = "argon2id")]
    Argon2id {
        v: u32,
        #[serde(flatten)]
        params: kdf::Params,
        #[serde(with = "b64")]
        salt: Vec<u8>,
    },
    /// For the recovery key, which has 160 bits of entropy (§3.2).
    #[serde(rename = "hkdf-sha256")]
    HkdfSha256 {
        #[serde(with = "b64")]
        salt: Vec<u8>,
    },
}

impl Kdf {
    /// A canonical text for the associated data; a slot whose parameters are
    /// edited no longer opens.
    fn canonical(&self) -> String {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD;
        match self {
            Kdf::Argon2id { v, params, salt } => format!(
                "argon2id;v={v};m={};t={};p={};salt={}",
                params.m_kib,
                params.t,
                params.p,
                b64.encode(salt)
            ),
            Kdf::HkdfSha256 { salt } => format!("hkdf-sha256;salt={}", b64.encode(salt)),
        }
    }
}

/// The master key wrapped under one credential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub kind: SlotKind,
    pub kdf: Kdf,
    #[serde(with = "b64")]
    pub nonce: Vec<u8>,
    #[serde(with = "b64")]
    pub wrapped: Vec<u8>,
}

/// The slot's key-encryption key did not open it: a wrong credential, or a
/// slot that was edited or moved.
#[derive(Debug, PartialEq, Eq)]
pub struct WrongKey;

fn aad(account_id: &str, kind: SlotKind, kdf: &Kdf) -> Vec<u8> {
    format!("{AAD_PREFIX}\0{account_id}\0{}\0{}", kind.name(), kdf.canonical()).into_bytes()
}

impl Slot {
    /// Wraps `mvk` under `kek`, bound to `account_id`, `kind` and `kdf`.
    pub fn wrap(account_id: &str, kind: SlotKind, kdf: Kdf, kek: &[u8; 32], mvk: &Mvk) -> Slot {
        let cipher = Aes256GcmSiv::new_from_slice(kek).expect("a 32-byte key");
        let nonce = random::<12>();
        let aad = aad(account_id, kind, &kdf);
        let wrapped = cipher
            .encrypt(&nonce.into(), Payload { msg: mvk.0.as_ref(), aad: &aad })
            .expect("AES-GCM-SIV encrypts any 32-byte message");
        Slot { kind, kdf, nonce: nonce.to_vec(), wrapped }
    }

    pub fn open(&self, account_id: &str, kek: &[u8; 32]) -> Result<Mvk, WrongKey> {
        let cipher = Aes256GcmSiv::new_from_slice(kek).expect("a 32-byte key");
        let nonce: [u8; 12] = self.nonce.as_slice().try_into().map_err(|_| WrongKey)?;
        let aad = aad(account_id, self.kind, &self.kdf);
        let plain = Secret::new(
            cipher
                .decrypt(&nonce.into(), Payload { msg: &self.wrapped, aad: &aad })
                .map_err(|_| WrongKey)?,
        );
        if plain.len() != 32 {
            return Err(WrongKey);
        }
        let mut key = Secret::new([0u8; 32]);
        key.copy_from_slice(&plain);
        Ok(Mvk(key))
    }
}

/// Byte vectors as standard base64 in the store.
mod b64 {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argon_kdf() -> Kdf {
        Kdf::Argon2id { v: kdf::VERSION, params: kdf::FLOOR, salt: vec![7; 32] }
    }

    #[test]
    fn a_slot_opens_with_its_key_only() {
        let mvk = Mvk::generate();
        let slot = Slot::wrap("a1", SlotKind::Passphrase, argon_kdf(), &[1; 32], &mvk);
        let opened = slot.open("a1", &[1; 32]).unwrap();
        assert_eq!(*opened.0, *mvk.0);
        assert_eq!(slot.open("a1", &[2; 32]).err(), Some(WrongKey));
    }

    #[test]
    fn a_slot_is_bound_to_its_account_kind_and_parameters() {
        let mvk = Mvk::generate();
        let slot = Slot::wrap("a1", SlotKind::Passphrase, argon_kdf(), &[1; 32], &mvk);
        assert_eq!(slot.open("a2", &[1; 32]).err(), Some(WrongKey), "moved to another account");

        let mut kind = slot.clone();
        kind.kind = SlotKind::Recovery;
        assert_eq!(kind.open("a1", &[1; 32]).err(), Some(WrongKey), "relabelled");

        let mut params = slot.clone();
        params.kdf = Kdf::Argon2id {
            v: kdf::VERSION,
            params: kdf::Params { m_kib: 128 * 1024, ..kdf::FLOOR },
            salt: vec![7; 32],
        };
        assert_eq!(params.open("a1", &[1; 32]).err(), Some(WrongKey), "parameters edited");

        let mut nonce = slot.clone();
        nonce.nonce[0] ^= 1;
        assert_eq!(nonce.open("a1", &[1; 32]).err(), Some(WrongKey), "nonce edited");

        let mut short = slot;
        short.nonce.pop();
        assert_eq!(short.open("a1", &[1; 32]).err(), Some(WrongKey), "malformed nonce");
    }

    #[test]
    fn every_wrap_uses_a_new_nonce() {
        let mvk = Mvk::generate();
        let a = Slot::wrap("a1", SlotKind::Passphrase, argon_kdf(), &[1; 32], &mvk);
        let b = Slot::wrap("a1", SlotKind::Passphrase, argon_kdf(), &[1; 32], &mvk);
        assert_ne!(a.nonce, b.nonce);
        assert_ne!(a.wrapped, b.wrapped);
    }

    #[test]
    fn fxfs_keys_are_per_purpose_and_per_account() {
        let a = Mvk::generate();
        let keys = a.fxfs_keys();
        assert_ne!(*keys.data, *keys.metadata);
        assert_eq!(*a.fxfs_keys().data, *keys.data);
        assert_ne!(*Mvk::generate().fxfs_keys().data, *keys.data);
    }

    #[test]
    fn slots_round_trip_through_json() {
        let mvk = Mvk::generate();
        let slot = Slot::wrap(
            "a1",
            SlotKind::Recovery,
            Kdf::HkdfSha256 { salt: vec![3; 32] },
            &[4; 32],
            &mvk,
        );
        let text = serde_json::to_string(&slot).unwrap();
        assert!(text.contains("\"alg\":\"hkdf-sha256\""), "{text}");
        let back: Slot = serde_json::from_str(&text).unwrap();
        assert_eq!(back, slot);
        assert!(back.open("a1", &[4; 32]).is_ok());

        let argon = Slot::wrap("a1", SlotKind::Passphrase, argon_kdf(), &[1; 32], &mvk);
        let text = serde_json::to_string(&argon).unwrap();
        assert!(text.contains("\"m_kib\":65536"), "{text}");
        assert_eq!(serde_json::from_str::<Slot>(&text).unwrap(), argon);
    }
}
