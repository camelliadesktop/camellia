// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The recovery key: 160 random bits shown once as 32 Crockford base32
//! characters in groups of four (u1_accounts_design.md §3.2).

use crate::keys::random;
use crate::secret::{Secret, Wipe};
use hkdf::Hkdf;
use sha2::Sha256;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const INFO: &[u8] = b"camellia.accounts/v1/recovery";
const BYTES: usize = 20;
const CHARS: usize = 32;

/// A recovery key's 160 bits.
pub struct RecoveryKey(Secret<[u8; BYTES]>);

#[derive(Debug, PartialEq, Eq)]
pub struct NotAKey;

impl RecoveryKey {
    pub fn generate() -> Self {
        RecoveryKey(Secret::new(random::<BYTES>()))
    }

    /// `XXXX-XXXX-...`, eight groups.
    pub fn display(&self) -> Secret<String> {
        let mut out = Secret::new(String::with_capacity(CHARS + 7));
        let mut acc: u64 = 0;
        let mut bits = 0;
        let mut n = 0;
        for &byte in self.0.iter() {
            acc = (acc << 8) | u64::from(byte);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                if n > 0 && n % 4 == 0 {
                    out.push('-');
                }
                out.push(ALPHABET[((acc >> bits) & 31) as usize] as char);
                n += 1;
            }
        }
        acc.wipe();
        out
    }

    /// Reads a key as typed: case, spaces and dashes are ignored; I and L
    /// read as 1, O as 0.
    pub fn parse(text: &[u8]) -> Result<Self, NotAKey> {
        let mut key = Secret::new([0u8; BYTES]);
        let mut acc: u64 = 0;
        let mut bits = 0;
        let mut chars = 0;
        let mut out = 0;
        for &c in text {
            let c = match c.to_ascii_uppercase() {
                b' ' | b'-' => continue,
                b'I' | b'L' => b'1',
                b'O' => b'0',
                c => c,
            };
            let value = ALPHABET.iter().position(|&a| a == c).ok_or(NotAKey)? as u64;
            chars += 1;
            if chars > CHARS {
                return Err(NotAKey);
            }
            acc = (acc << 5) | value;
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                key[out] = (acc >> bits) as u8;
                out += 1;
            }
        }
        if chars != CHARS {
            return Err(NotAKey);
        }
        acc.wipe();
        Ok(RecoveryKey(key))
    }

    /// `KEK_r = HKDF-SHA256(key, salt)`.
    pub fn kek(&self, salt: &[u8]) -> Secret<[u8; 32]> {
        let hk = Hkdf::<Sha256>::new(Some(salt), self.0.as_ref());
        let mut out = Secret::new([0u8; 32]);
        hk.expand(INFO, out.as_mut()).expect("32 bytes is a valid HKDF-SHA256 length");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_as_eight_groups_of_four() {
        let shown = RecoveryKey::generate().display();
        let groups: Vec<&str> = shown.split('-').collect();
        assert_eq!(groups.len(), 8, "{}", *shown);
        assert!(groups.iter().all(|g| g.len() == 4 && g.bytes().all(|b| ALPHABET.contains(&b))));
    }

    #[test]
    fn parses_what_it_shows_and_forgives_typing() {
        let key = RecoveryKey::generate();
        let shown = key.display();
        assert_eq!(*RecoveryKey::parse(shown.as_bytes()).unwrap().0, *key.0);

        let sloppy = shown.to_ascii_lowercase().replace('-', " ");
        assert_eq!(*RecoveryKey::parse(sloppy.as_bytes()).unwrap().0, *key.0);

        let zeros = RecoveryKey(Secret::new([0; BYTES]));
        assert_eq!(*zeros.display(), "0000-0000-0000-0000-0000-0000-0000-0000");
        let typed = "oooo-OOOO 0000 0000-0000-0000-0000-0000";
        assert_eq!(*RecoveryKey::parse(typed.as_bytes()).unwrap().0, [0; BYTES]);
        let ones = "1111-iiii-LLLL-llll-1111-1111-1111-1111";
        assert_eq!(
            *RecoveryKey::parse(ones.as_bytes()).unwrap().0,
            *RecoveryKey::parse(b"11111111111111111111111111111111").unwrap().0
        );
    }

    #[test]
    fn refuses_wrong_lengths_and_letters() {
        let shown = RecoveryKey::generate().display();
        assert_eq!(RecoveryKey::parse(&shown.as_bytes()[1..]).err(), Some(NotAKey));
        assert_eq!(RecoveryKey::parse(format!("{}0", *shown).as_bytes()).err(), Some(NotAKey));
        assert_eq!(
            RecoveryKey::parse(b"UUUU-0000-0000-0000-0000-0000-0000-0000").err(),
            Some(NotAKey)
        );
        assert_eq!(RecoveryKey::parse(b"").err(), Some(NotAKey));
    }

    #[test]
    fn the_kek_depends_on_key_and_salt() {
        let key = RecoveryKey::generate();
        assert_eq!(*key.kek(&[1; 32]), *key.kek(&[1; 32]));
        assert_ne!(*key.kek(&[1; 32]), *key.kek(&[2; 32]));
        assert_ne!(*key.kek(&[1; 32]), *RecoveryKey::generate().kek(&[1; 32]));
    }
}
