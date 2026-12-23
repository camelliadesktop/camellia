// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! N1 end-to-end cases: the profile an app starts with is the environment its
//! crates read (documentation/g8_n0_intl_design.md section 6). The puppet
//! links the runtime as every libcosmic app does, and the runtime reports the
//! environment in Inspect (`locale/`).

use anyhow::Error;
use diagnostics_reader::DiagnosticsHierarchy;
use fidl_fuchsia_intl as fintl;

use crate::helpers::{puppet_tree, str_at, wait_focused};
use crate::realm::Desktop;

fn locale(t: &DiagnosticsHierarchy, key: &str) -> Option<String> {
    str_at(t, &["locale", key])
}

#[fuchsia::test]
async fn an_app_starts_in_the_profiles_language_and_zone() -> Result<(), Error> {
    let id = |id: &str| fintl::LocaleId { id: id.into() };
    let profile = fintl::Profile {
        locales: Some(vec![id("el-GR-u-fw-mon-hc-h23"), id("en-US-x-fxdef")]),
        time_zones: Some(vec![fintl::TimeZoneId { id: "Europe/Athens".into() }]),
        ..Default::default()
    };
    let d = Desktop::with_profile(&["a"], profile).await?;
    let a = d.present("a").await?;
    wait_focused(&d, a, "a").await?;
    let t = puppet_tree(&d, "a").await?;
    assert_eq!(locale(&t, "error").as_deref(), Some(""));
    assert_eq!(locale(&t, "language").as_deref(), Some("el-GR:en-US"));
    assert_eq!(locale(&t, "formats").as_deref(), Some("el-GR-u-fw-mon-hc-h23"));
    assert_eq!(locale(&t, "time_zone").as_deref(), Some("Europe/Athens"));
    Ok(())
}

/// With no provider in the realm an app starts all the same, in English.
#[fuchsia::test]
async fn an_app_starts_without_a_profile() -> Result<(), Error> {
    let d = Desktop::new(&["a"]).await?;
    let a = d.present("a").await?;
    wait_focused(&d, a, "a").await?;
    let t = puppet_tree(&d, "a").await?;
    assert_eq!(locale(&t, "language").as_deref(), Some(""));
    assert!(locale(&t, "error").is_some_and(|e| !e.is_empty()));
    Ok(())
}
