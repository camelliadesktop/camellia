// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! N2: the desktop's language, region and time zone, live.
//!
//! Most components never need this: the language is fixed when they start
//! (`camellia_posix_locale`), and the window manager relaunches the shell on
//! a change. It is for the few that must follow one while they run.

use camellia_relaunch::RelaunchPolicy;
use fidl_fuchsia_intl as fintl;
use fuchsia_async as fasync;
use futures::StreamExt;
use log::info;

/// Hand `on_profile` the profile now and after every change, reconnecting
/// with backoff when `core/intl` restarts. Returns when `on_profile` answers
/// `false`, or if there was never a `PropertyProvider` (a test realm). Run it
/// in the caller's own scope: dropping it ends the watch.
pub async fn watch_profile(on_profile: impl FnMut(fintl::Profile) -> bool) {
    watch(
        || {
            fuchsia_component::client::connect_to_protocol::<fintl::PropertyProviderMarker>()
                .inspect_err(|e| info!("intl: no fuchsia.intl.PropertyProvider ({e:#})"))
                .ok()
        },
        RelaunchPolicy::new(500, 30_000, 60_000),
        on_profile,
    )
    .await
}

async fn watch(
    mut connect: impl FnMut() -> Option<fintl::PropertyProviderProxy>,
    mut policy: RelaunchPolicy,
    mut on_profile: impl FnMut(fintl::Profile) -> bool,
) {
    let mut ever = false;
    loop {
        let started = fasync::MonotonicInstant::now();
        let Some(provider) = connect() else { return };
        // Before the first read, so no change falls between the two.
        let mut events = provider.take_event_stream();
        loop {
            match provider.get_profile().await {
                Ok(profile) => {
                    ever = true;
                    if !on_profile(profile) {
                        return;
                    }
                }
                Err(e) if !ever => {
                    info!("intl: no fuchsia.intl.PropertyProvider ({e:?})");
                    return;
                }
                Err(_) => break,
            }
            match events.next().await {
                Some(Ok(fintl::PropertyProviderEvent::OnChange {})) => {}
                _ => break,
            }
        }
        let uptime = (fasync::MonotonicInstant::now() - started).into_millis() as u64;
        let Some(delay) = policy.on_exit(uptime) else { return };
        info!("intl: PropertyProvider closed; reconnecting in {delay} ms");
        fasync::Timer::new(fasync::MonotonicDuration::from_millis(delay as i64)).await;
    }
}

/// The profile's locales, most preferred first (`el-GR-u-hc-h23`).
pub fn locales(profile: &fintl::Profile) -> Vec<String> {
    profile.locales.iter().flatten().map(|l| l.id.clone()).collect()
}

/// A locale's language, script and region, without its extensions:
/// `el-GR-u-hc-h23` is `el-GR`.
pub fn bare_tag(locale: &str) -> String {
    locale.split('-').take_while(|subtag| subtag.len() != 1).collect::<Vec<_>>().join("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fidl::endpoints::{RequestStream, create_proxy_and_stream};

    fn profile(id: &str) -> fintl::Profile {
        fintl::Profile {
            locales: Some(vec![fintl::LocaleId { id: id.into() }]),
            ..Default::default()
        }
    }

    /// Answers one `GetProfile` per id, with an `OnChange` between them, then
    /// closes.
    async fn serve(mut stream: fintl::PropertyProviderRequestStream, ids: &[&str]) {
        for (i, id) in ids.iter().enumerate() {
            if i > 0 {
                stream.control_handle().send_on_change().unwrap();
            }
            let Some(Ok(fintl::PropertyProviderRequest::GetProfile { responder })) =
                stream.next().await
            else {
                panic!("expected GetProfile");
            };
            responder.send(&profile(id)).unwrap();
        }
    }

    #[fuchsia::test]
    async fn follows_changes_and_reconnects() {
        let (first, first_stream) = create_proxy_and_stream::<fintl::PropertyProviderMarker>();
        let (second, second_stream) = create_proxy_and_stream::<fintl::PropertyProviderMarker>();
        let mut proxies = vec![second, first];
        let mut seen = Vec::new();
        let watching = watch(
            || proxies.pop(),
            RelaunchPolicy::new(1, 1, 60_000),
            |p| {
                seen.extend(locales(&p));
                seen.len() < 3
            },
        );
        let serving = async {
            serve(first_stream, &["en-US", "el"]).await;
            serve(second_stream, &["ja"]).await;
        };
        futures::join!(watching, serving);
        assert_eq!(seen, ["en-US", "el", "ja"]);
    }

    #[fuchsia::test]
    async fn ends_without_a_provider() {
        let mut called = false;
        let policy = || RelaunchPolicy::new(1, 1, 60_000);
        watch(
            || None,
            policy(),
            |_| {
                called = true;
                true
            },
        )
        .await;
        // Routed, but nothing serves it.
        let (proxy, stream) = create_proxy_and_stream::<fintl::PropertyProviderMarker>();
        drop(stream);
        let mut proxy = Some(proxy);
        watch(
            || proxy.take(),
            policy(),
            |_| {
                called = true;
                true
            },
        )
        .await;
        assert!(!called);
    }

    #[test]
    fn a_bare_tag_has_no_extensions() {
        assert_eq!(bare_tag("el-GR-u-fw-mon-hc-h23"), "el-GR");
        assert_eq!(bare_tag("en-US-x-fxdef"), "en-US");
        assert_eq!(bare_tag("zh-Hant-TW"), "zh-Hant-TW");
    }
}
