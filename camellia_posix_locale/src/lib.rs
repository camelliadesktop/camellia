// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! N1: Fuchsia's language, region and time zone as the POSIX environment a
//! ported Linux app reads (documentation/g8_n0_intl_design.md §6).
//!
//! i18n-embed, cosmic-text, cosmic-files and jiff all ask the environment
//! (`LANGUAGE`, `LC_TIME`, `TZ`, `TZDIR`, ...), never Fuchsia. So a constructor in
//! `.init_array` reads `fuchsia.intl.PropertyProvider` once, before `main`,
//! and sets those variables; no app and no crate needs a change. Before
//! `main` the process has one thread, which is what makes `set_var` sound.
//! The language is therefore fixed for the process's life.
//!
//! A variable the manifest sets (`program.environ`) is left alone. Without a
//! profile only `TZDIR` is set, and the app runs in English and UTC.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use fidl_fuchsia_intl as fintl;

/// Where `intl.shard.cml` mounts the platform's TZif files (the `tzif2`
/// folder of zoneinfo-provider's directory).
pub const TZDIR: &str = "/config/tzdata/zoneinfo/tzif2";

/// How long the constructor waits for the profile: a realm whose provider
/// never answers still starts.
pub const DEADLINE: Duration = Duration::from_millis(250);

/// What the constructor did, for the runtime to log and publish: the logger
/// does not exist yet when it runs.
#[derive(Debug)]
pub struct Outcome {
    pub elapsed: Duration,
    /// Why no profile was read, if none was.
    pub error: Option<String>,
}

static OUTCOME: OnceLock<Outcome> = OnceLock::new();

/// The constructor's outcome. The runtimes must call this: it is what keeps
/// this crate's object, and so the constructor, in the link.
pub fn outcome() -> Option<&'static Outcome> {
    OUTCOME.get()
}

/// Whether the zone database holds `zone`, i.e. `tzdata-zoneinfo` is routed.
/// Without it jiff falls back to UTC.
pub fn has_zone(zone: &str) -> bool {
    let dir = std::env::var("TZDIR").unwrap_or_else(|_| TZDIR.to_string());
    valid_zone(zone) && std::path::Path::new(&dir).join(zone).is_file()
}

extern "C" fn init() {
    let start = Instant::now();
    let error = read_and_set().err();
    let _ = OUTCOME.set(Outcome { elapsed: start.elapsed(), error });
}

#[used]
#[unsafe(link_section = ".init_array")]
static INIT: extern "C" fn() = init;

fn read_and_set() -> Result<(), String> {
    set_if_unset("TZDIR", TZDIR);
    let proxy =
        fuchsia_component::client::connect_to_protocol_sync::<fintl::PropertyProviderMarker>()
            .map_err(|e| format!("connect: {e:#}"))?;
    let deadline = zx::MonotonicInstant::after(zx::MonotonicDuration::from_millis(
        DEADLINE.as_millis() as i64,
    ));
    let profile = proxy.get_profile(deadline).map_err(|e| format!("GetProfile: {e}"))?;
    let locales: Vec<String> =
        profile.locales.unwrap_or_default().into_iter().map(|l| l.id).collect();
    let zone = profile.time_zones.and_then(|z| z.into_iter().next()).map(|z| z.id);
    for (key, value) in env_from_profile(&locales, zone.as_deref()) {
        set_if_unset(key, &value);
    }
    Ok(())
}

fn set_if_unset(key: &str, value: &str) {
    if std::env::var_os(key).is_none() {
        // SAFETY: called only from the `.init_array` constructor, before
        // `main`, while the process has a single thread.
        unsafe { std::env::set_var(key, value) };
    }
}

/// A tag fit for the environment: ASCII, bounded, and with no separator a
/// consumer could misread.
fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 128
        && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// An IANA zone name (`America/Argentina/Salta`, `Etc/GMT+3`). Consumers join
/// it onto `TZDIR`, so it must stay a path below it: no empty part (a leading
/// `/` is an absolute path) and, with no `.` allowed, no `..`.
fn valid_zone(zone: &str) -> bool {
    zone.len() <= 128
        && zone.split('/').all(|part| {
            !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_+".contains(&b))
        })
}

/// The tag up to its first subtag that `stop` matches.
fn until(tag: &str, stop: impl Fn(&str) -> bool) -> String {
    tag.split('-').take_while(|sub| !stop(sub)).collect::<Vec<_>>().join("-")
}

/// The environment for a profile. `LANGUAGE` and `LANG` take the bare tags
/// (`el-GR`); the format variables keep the first locale's `-u-` keywords
/// (first day of week, hour cycle, units), without its private use.
pub fn env_from_profile(locales: &[String], zone: Option<&str>) -> Vec<(&'static str, String)> {
    let mut vars = Vec::new();
    let mut languages: Vec<String> = Vec::new();
    for language in locales.iter().map(|l| until(l, |sub| sub.len() == 1)) {
        if valid_tag(&language) && !languages.contains(&language) {
            languages.push(language);
        }
    }
    if let Some(first) = languages.first() {
        vars.push(("LANGUAGE", languages.join(":")));
        vars.push(("LANG", first.clone()));
        vars.push(("LC_MESSAGES", first.clone()));
    }
    let formats = locales.first().map(|l| until(l, |sub| sub.eq_ignore_ascii_case("x")));
    if let Some(formats) = formats.filter(|l| valid_tag(l)) {
        for key in ["LC_TIME", "LC_NUMERIC", "LC_MONETARY", "LC_MEASUREMENT"] {
            vars.push((key, formats.clone()));
        }
    }
    if let Some(zone) = zone.filter(|z| valid_zone(z)) {
        vars.push(("TZ", zone.to_string()));
    }
    vars
}
