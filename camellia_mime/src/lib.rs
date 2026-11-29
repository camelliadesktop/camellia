// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A file's type (S4, `documentation/s4_file_associations.md` §4.2).
//!
//! The name decides when its extension is known; when it says nothing (no
//! extension, or one nobody registered), the first 8 KB do: magic bytes,
//! else text that is valid UTF-8 with no NUL, else `application/octet-stream`.
//! An empty file is `application/x-zerosize`. A table, not a database: no
//! `shared-mime-info` on Fuchsia.

use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub use mime_guess::Mime;

/// How much of a file the content check reads.
pub const SNIFF_BYTES: usize = 8 * 1024;

const OCTET_STREAM: &str = "application/octet-stream";
const ZEROSIZE: &str = "application/x-zerosize";
const TEXT_PLAIN: &str = "text/plain";

/// Types that are text underneath, as freedesktop's `sub-class-of` says:
/// an app that opens `text/plain` is offered for them.
const TEXT_SUBCLASSES: &[&str] = &[
    "application/json",
    "application/javascript",
    "application/toml",
    "application/x-sh",
    "application/x-shellscript",
    "application/xml",
    "application/x-yaml",
    "image/svg+xml",
];

/// The type of the regular file at `path`, by the rule above. A file that
/// cannot be read is `application/octet-stream`: a listing never fails on
/// one file.
pub fn detect(path: &Path) -> Mime {
    if let Some(mime) = path.file_name().and_then(by_name) {
        return mime;
    }
    let mut bytes = Vec::with_capacity(SNIFF_BYTES);
    match File::open(path).and_then(|f| f.take(SNIFF_BYTES as u64).read_to_end(&mut bytes)) {
        Ok(_) => by_content(&bytes),
        Err(_) => parse(OCTET_STREAM),
    }
}

/// The type a file's name gives, with no I/O: `None` when it has no
/// extension or one that is not registered.
pub fn by_name(name: &OsStr) -> Option<Mime> {
    Path::new(name).extension()?;
    mime_guess::from_path(name).first()
}

/// The type of a file's first bytes (at most [`SNIFF_BYTES`] are looked at).
pub fn by_content(bytes: &[u8]) -> Mime {
    if bytes.is_empty() {
        return parse(ZEROSIZE);
    }
    let bytes = &bytes[..bytes.len().min(SNIFF_BYTES)];
    if let Some(kind) = infer::get(bytes) {
        if let Ok(mime) = kind.mime_type().parse() {
            return mime;
        }
    }
    if is_text(bytes) { parse(TEXT_PLAIN) } else { parse(OCTET_STREAM) }
}

/// The types `mime` is a kind of, nearest first: `text/plain` for every
/// other `text/*` and for the text-based application types.
pub fn parents(mime: &Mime) -> Vec<Mime> {
    let essence = mime.essence_str();
    if essence == TEXT_PLAIN {
        return Vec::new();
    }
    if mime.type_() == mime_guess::mime::TEXT || TEXT_SUBCLASSES.contains(&essence) {
        return vec![parse(TEXT_PLAIN)];
    }
    Vec::new()
}

/// UTF-8 with no NUL. A multi-byte character cut by the read limit does not
/// make a text file binary.
fn is_text(bytes: &[u8]) -> bool {
    if bytes.contains(&0) {
        return false;
    }
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() && bytes.len() == SNIFF_BYTES,
    }
}

fn parse(essence: &str) -> Mime {
    essence.parse().expect("a well-formed constant")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn essence(m: Mime) -> String {
        m.essence_str().to_string()
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x02\0\0\0";

    #[test]
    fn a_known_extension_decides() {
        assert_eq!(essence(by_name(OsStr::new("notes.txt")).unwrap()), "text/plain");
        assert_eq!(essence(by_name(OsStr::new("data.json")).unwrap()), "application/json");
        assert_eq!(essence(by_name(OsStr::new("photo.png")).unwrap()), "image/png");
    }

    #[test]
    fn no_or_an_unknown_extension_says_nothing() {
        assert_eq!(by_name(OsStr::new("README")), None);
        assert_eq!(by_name(OsStr::new("data.camelliaunknown")), None);
        assert_eq!(by_name(OsStr::new(".bashrc")), None);
    }

    #[test]
    fn content_by_magic() {
        assert_eq!(essence(by_content(PNG)), "image/png");
        assert_eq!(essence(by_content(b"%PDF-1.7\n")), "application/pdf");
        assert_eq!(essence(by_content(b"PK\x03\x04\x14\0\0\0\0\0")), "application/zip");
    }

    #[test]
    fn content_text_and_binary() {
        assert_eq!(essence(by_content(b"all:\n\tcargo build\n")), "text/plain");
        assert_eq!(essence(by_content("héllo wörld".as_bytes())), "text/plain");
        assert_eq!(essence(by_content(b"abc\0def")), "application/octet-stream");
        assert_eq!(essence(by_content(&[0xff, 0xfe, 0x41, 0xc3])), "application/octet-stream");
        assert_eq!(essence(by_content(b"")), "application/x-zerosize");
    }

    #[test]
    fn a_character_cut_by_the_read_limit_is_still_text() {
        let mut bytes = vec![b'a'; SNIFF_BYTES - 1];
        bytes.push(0xc3); // the first byte of "é"; its second is past the limit
        assert_eq!(essence(by_content(&bytes)), "text/plain");
    }

    #[test]
    fn detect_prefers_the_name_then_reads() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            File::create(&path).unwrap().write_all(bytes).unwrap();
            path
        };
        // A known extension wins over content.
        assert_eq!(essence(detect(&write("fake.txt", PNG))), "text/plain");
        assert_eq!(essence(detect(&write("image", PNG))), "image/png");
        assert_eq!(essence(detect(&write("README", b"# Camellia\n"))), "text/plain");
        assert_eq!(essence(detect(&write("notes.camelliaunknown", b"plain words"))), "text/plain");
        assert_eq!(essence(detect(&write("empty", b""))), "application/x-zerosize");
        assert_eq!(essence(detect(&dir.path().join("missing"))), "application/octet-stream");
    }

    #[test]
    fn text_kinds_have_plain_text_as_parent() {
        let plain = vec![parse(TEXT_PLAIN)];
        assert_eq!(parents(&parse("text/x-rust")), plain);
        assert_eq!(parents(&parse("application/json")), plain);
        assert_eq!(parents(&parse("text/plain")), Vec::<Mime>::new());
        assert_eq!(parents(&parse("image/png")), Vec::<Mime>::new());
    }

    /// S4 §6: what a listing of extension-less files costs (one read of up
    /// to 8 KB each). Printed for the close-out; the bound only catches a
    /// pathology. /tmp is memfs here, so Fxfs adds its own cost on device.
    #[test]
    fn a_thousand_unnamed_files_are_cheap() {
        let dir = tempfile::tempdir().unwrap();
        let text = "plain words\n".repeat(1000); // 12 KB: the read stops at 8
        for i in 0..1000 {
            File::create(dir.path().join(format!("note{i}")))
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        }
        let start = std::time::Instant::now();
        for i in 0..1000 {
            assert_eq!(essence(detect(&dir.path().join(format!("note{i}")))), "text/plain");
        }
        let took = start.elapsed();
        println!("S4: detect on 1000 extension-less files took {took:?}");
        assert!(took < std::time::Duration::from_secs(10), "{took:?}");
    }
}
