// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Secrets that are wiped when dropped.
//!
//! The tree's `zeroize` is a deliberate no-op fork (its functions have empty
//! bodies; `//third_party/rust_crates/forks/zeroize/README.fuchsia`) and is
//! visible to `//vendor/*` only, so this module does the one thing we need
//! from it: overwrite bytes with volatile writes the compiler cannot elide,
//! then fence. It is defence in depth for the second a passphrase, KEK or
//! master key spends in this process; the long-lived volume keys are
//! protected by living in the crypt child, whose destruction drops them
//! (u2_accounts_daemon.md §3).

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{Ordering, compiler_fence};

/// Overwrites `bytes` with zeros.
pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, exclusive reference to a u8.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Something that can overwrite its own contents.
pub trait Wipe {
    fn wipe(&mut self);
}

impl<const N: usize> Wipe for [u8; N] {
    fn wipe(&mut self) {
        wipe(self);
    }
}

impl Wipe for Vec<u8> {
    /// The whole allocation, not just the length: a truncated tail may still
    /// hold secret bytes.
    fn wipe(&mut self) {
        let len = self.len();
        self.resize(self.capacity(), 0);
        wipe(self);
        self.truncate(len);
    }
}

impl Wipe for Vec<char> {
    fn wipe(&mut self) {
        for ch in self.iter_mut() {
            // SAFETY: `ch` is a valid, aligned, exclusive reference to a `char`.
            unsafe { std::ptr::write_volatile(ch, '\0') };
        }
        compiler_fence(Ordering::SeqCst);
        self.clear();
    }
}

impl Wipe for String {
    fn wipe(&mut self) {
        let mut bytes = std::mem::take(self).into_bytes();
        bytes.wipe();
        bytes.clear();
        // An empty string of the same allocation: still valid UTF-8.
        *self = String::from_utf8(bytes).expect("an empty vector is valid UTF-8");
    }
}

impl Wipe for u64 {
    fn wipe(&mut self) {
        // SAFETY: `self` is a valid, aligned, exclusive reference to a u64.
        unsafe { std::ptr::write_volatile(self, 0) };
        compiler_fence(Ordering::SeqCst);
    }
}

/// Argon2id's working memory (one `Block` per KiB).
impl Wipe for Vec<argon2::Block> {
    fn wipe(&mut self) {
        let bytes = self.len() * argon2::Block::SIZE;
        // SAFETY: `Block` is plain old data (`[u64; 128]`, no padding), so
        // the vector's elements are `bytes` initialized bytes owned by
        // `self`, borrowed exclusively here.
        let raw = unsafe { std::slice::from_raw_parts_mut(self.as_mut_ptr() as *mut u8, bytes) };
        wipe(raw);
    }
}

/// A value wiped when dropped. Moves of the inner value are copies the
/// wrapper cannot see, so a secret is made in place and borrowed, never
/// moved out.
#[derive(Clone, Default)]
pub struct Secret<T: Wipe>(T);

impl<T: Wipe> Secret<T> {
    pub fn new(value: T) -> Self {
        Secret(value)
    }
}

impl<T: Wipe> Drop for Secret<T> {
    fn drop(&mut self) {
        self.0.wipe();
    }
}

impl<T: Wipe> Deref for Secret<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Wipe> DerefMut for Secret<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: Wipe> std::fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wipes_arrays_vectors_and_strings() {
        let mut array = [7u8; 32];
        array.wipe();
        assert_eq!(array, [0; 32]);

        let mut vec = Vec::with_capacity(16);
        vec.extend_from_slice(b"secret");
        vec.truncate(3);
        vec.wipe();
        assert_eq!(vec, [0, 0, 0]);
        // The truncated tail too.
        assert!(unsafe { std::slice::from_raw_parts(vec.as_ptr(), 6) }.iter().all(|b| *b == 0));

        let mut text = String::from("hunter2 hunter2");
        let capacity = text.capacity();
        text.wipe();
        assert!(text.is_empty());
        assert_eq!(text.capacity(), capacity, "same allocation, wiped in place");
    }

    #[test]
    fn wipes_argon2_memory() {
        let mut blocks = vec![argon2::Block::new(); 4];
        // Something non-zero in every block.
        let params = argon2::Params::new(32, 1, 1, Some(32)).unwrap();
        let argon =
            argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
        let mut out = [0u8; 32];
        let mut memory = vec![argon2::Block::new(); 32];
        argon.hash_password_into_with_memory(b"pw", &[0; 16], &mut out, &mut memory).unwrap();
        memory.wipe();
        blocks.wipe();
        let raw = unsafe { std::slice::from_raw_parts(memory.as_ptr() as *const u8, 32 * 1024) };
        assert!(raw.iter().all(|b| *b == 0));
    }

    #[test]
    fn debug_never_prints_the_value() {
        assert_eq!(format!("{:?}", Secret::new(String::from("hunter2"))), "Secret(..)");
    }
}
