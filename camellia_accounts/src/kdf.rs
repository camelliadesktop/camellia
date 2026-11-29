// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Argon2id: from a passphrase to the key that wraps the volume master key
//! (u1_accounts_design.md §3.1).

use crate::secret::Secret;
use serde::{Deserialize, Serialize};

/// Argon2id's version 0x13, the only one we write.
pub const VERSION: u32 = 0x13;

/// The cost of one derivation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Params {
    /// Memory, KiB.
    pub m_kib: u32,
    /// Passes over the memory.
    pub t: u32,
    /// Lanes.
    pub p: u32,
}

/// RFC 9106's second recommended setting. No configuration goes below it.
pub const FLOOR: Params = Params { m_kib: 64 * 1024, t: 3, p: 1 };

/// What a stored slot may ask for before it is treated as corrupt: a record
/// edited to ask for more would otherwise make every login allocate it.
const CEILING: Params = Params { m_kib: 4 * 1024 * 1024, t: 64, p: 64 };

impl Params {
    /// These parameters raised to the floor, and whether anything was raised.
    pub fn at_least_floor(self) -> (Params, bool) {
        let raised = Params {
            m_kib: self.m_kib.max(FLOOR.m_kib),
            t: self.t.max(FLOOR.t),
            p: self.p.max(FLOOR.p),
        };
        (raised, raised != self)
    }

    /// Whether a stored slot's parameters are ones this daemon would use.
    pub fn plausible(&self) -> bool {
        (FLOOR.m_kib..=CEILING.m_kib).contains(&self.m_kib)
            && (FLOOR.t..=CEILING.t).contains(&self.t)
            && (FLOOR.p..=CEILING.p).contains(&self.p)
            && self.m_kib >= 8 * self.p
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum KdfError {
    /// Parameters argon2 refuses, or outside `plausible`.
    BadParams,
}

/// `KEK = Argon2id(passphrase, salt, params)`, 32 bytes. Slow on purpose:
/// call it off the executor. The working memory is ours, so it is wiped when
/// the derivation is done (argon2's own `zeroize` feature would be the
/// tree's no-op fork, secret.rs).
pub fn derive(
    passphrase: &[u8],
    salt: &[u8],
    params: Params,
) -> Result<Secret<[u8; 32]>, KdfError> {
    if !params.plausible() {
        return Err(KdfError::BadParams);
    }
    let argon_params = argon2::Params::new(params.m_kib, params.t, params.p, Some(32))
        .map_err(|_| KdfError::BadParams)?;
    let argon =
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, argon_params);
    let mut memory = Secret::new(vec![argon2::Block::new(); params.m_kib as usize]);
    let mut out = Secret::new([0u8; 32]);
    argon
        .hash_password_into_with_memory(passphrase, salt, out.as_mut(), &mut *memory)
        .map_err(|_| KdfError::BadParams)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_floor_raises_and_says_so() {
        assert_eq!(FLOOR.at_least_floor(), (FLOOR, false));
        let weak = Params { m_kib: 1024, t: 1, p: 4 };
        assert_eq!(weak.at_least_floor(), (Params { m_kib: 64 * 1024, t: 3, p: 4 }, true));
        let strong = Params { m_kib: 256 * 1024, t: 4, p: 4 };
        assert_eq!(strong.at_least_floor(), (strong, false));
    }

    #[test]
    fn implausible_parameters_are_refused_before_any_work() {
        for bad in [
            Params { m_kib: 1024, ..FLOOR },
            Params { t: 1, ..FLOOR },
            Params { m_kib: u32::MAX, ..FLOOR },
            Params { p: 65, ..FLOOR },
        ] {
            assert_eq!(derive(b"x", &[0; 32], bad).err(), Some(KdfError::BadParams), "{bad:?}");
        }
    }

    #[test]
    fn derivation_is_deterministic_and_salted() {
        let a = derive(b"correct horse battery", &[1; 32], FLOOR).unwrap();
        assert_eq!(*a, *derive(b"correct horse battery", &[1; 32], FLOOR).unwrap());
        assert_ne!(*a, *derive(b"correct horse battery", &[2; 32], FLOOR).unwrap());
        assert_ne!(*a, *derive(b"correct horse batterz", &[1; 32], FLOOR).unwrap());
    }
}
