// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G3 -- the window manager's side of `camellia.settings`.
//!
//! The configuration used to be a file: `/data/camellia.toml`, copied once
//! from the package and re-read on a key event. It is now a **hanging get**
//! on the settings provider, which is what makes a change reach the window
//! manager the moment it is made (H8's keyboard-gated reload closes as a side
//! effect), makes a new packaged default reach a device that already has
//! settings (the provider layers user overrides over its defaults), and gives
//! the settings application one writer to talk to.
//!
//! Two shapes, both borrowed from things the tree already does:
//!
//! * **The first snapshot is part of bring-up**, awaited with a bound, exactly
//!   as a client awaits `WatchScale` (G1). The scale is startup-only and the
//!   cursor atlas is rasterized once, so the answer is needed before anything
//!   is allocated. Past the bound the compiled-in defaults apply and are
//!   reported: a missing provider degrades to today's look and today's
//!   bindings, never to a dead desktop.
//! * **Every later snapshot is a message** into the WM's loop
//!   (`MessageInternal::ConfigUpdated`), pumped by a detached task in
//!   `watch_tile`'s shape, so the apply runs on the loop with everything else.

use anyhow::{Context, Error};
use fidl_camellia_settings as fsettings;
use fuchsia_async as fasync;
use fuchsia_component::client::connect_to_protocol;
use futures::channel::mpsc::UnboundedSender;
use log::{info, warn};

use crate::wm::MessageInternal;

/// How long bring-up waits for the provider's first answer. The provider is
/// an eager session child and answers a first `Watch` immediately, so this is
/// only ever hit when it is absent or broken -- and then the defaults are the
/// right answer, promptly.
const FIRST_SNAPSHOT_TIMEOUT_MS: i64 = 3_000;

/// The provider connection, kept for the life of the WM.
pub(crate) struct SettingsClient {
    proxy: fsettings::ConfigProxy,
}

/// One snapshot, decoded.
pub(crate) struct ConfigDocument {
    pub generation: u64,
    pub text: String,
}

fn decode(snapshot: fsettings::ConfigSnapshot) -> Result<ConfigDocument, Error> {
    let generation = snapshot.generation.unwrap_or(0);
    let buffer = snapshot.config.context("snapshot carries no document")?;
    let mut bytes = vec![0u8; buffer.size as usize];
    buffer.vmo.read(&mut bytes, 0).context("read config vmo")?;
    let text = String::from_utf8(bytes).context("config is not UTF-8")?;
    Ok(ConfigDocument { generation, text })
}

impl SettingsClient {
    /// Connect and take the first snapshot, bounded.
    ///
    /// `None` means "no provider": the caller applies its defaults. A provider
    /// that answers with an undecodable snapshot is treated the same way, with
    /// the reason logged, because half a configuration is worse than the
    /// defaults.
    pub(crate) async fn connect_and_fetch() -> (Option<Self>, Option<ConfigDocument>) {
        let proxy = match connect_to_protocol::<fsettings::ConfigMarker>() {
            Ok(p) => p,
            Err(e) => {
                warn!("G3: camellia.settings.Config is not routed ({e:?}); using the defaults");
                return (None, None);
            }
        };
        let watch = proxy.watch();
        let timeout =
            fasync::Timer::new(fasync::MonotonicDuration::from_millis(FIRST_SNAPSHOT_TIMEOUT_MS));
        futures::pin_mut!(watch);
        futures::pin_mut!(timeout);
        match futures::future::select(watch, timeout).await {
            futures::future::Either::Left((Ok(snapshot), _)) => match decode(snapshot) {
                Ok(doc) => {
                    info!("G3: configuration generation {} received at bring-up", doc.generation);
                    (Some(Self { proxy }), Some(doc))
                }
                Err(e) => {
                    warn!(
                        "G3: the first snapshot could not be decoded ({e:?}); using the defaults"
                    );
                    (Some(Self { proxy }), None)
                }
            },
            futures::future::Either::Left((Err(e), _)) => {
                warn!("G3: Config.Watch failed ({e:?}); using the defaults");
                (None, None)
            }
            futures::future::Either::Right(_) => {
                warn!(
                    "G3: no configuration within {FIRST_SNAPSHOT_TIMEOUT_MS} ms; using the \
                     defaults. Later snapshots still apply if the provider appears."
                );
                (Some(Self { proxy }), None)
            }
        }
    }

    /// Pump every later snapshot into the loop. The task ends when the
    /// provider goes away; the WM keeps the configuration it has.
    pub(crate) fn start_pump(&self, sender: UnboundedSender<MessageInternal>) {
        let proxy = self.proxy.clone();
        crate::scope::feeds().spawn_local(async move {
            loop {
                match proxy.watch().await {
                    Ok(snapshot) => match decode(snapshot) {
                        Ok(doc) => {
                            if sender
                                .unbounded_send(MessageInternal::ConfigUpdated {
                                    generation: doc.generation,
                                    text: doc.text,
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                        Err(e) => warn!("G3: a snapshot could not be decoded ({e:?}); ignored"),
                    },
                    Err(e) => {
                        warn!("G3: the settings provider went away ({e:?}); keeping the current configuration");
                        return;
                    }
                }
            }
        });
    }
}

/// The theme connection, kept for the life of the WM. The same two shapes as
/// [`SettingsClient`]: one bounded fetch at bring-up, then a pump.
pub(crate) struct ThemeClient {
    proxy: fsettings::ThemeProxy,
}

impl ThemeClient {
    /// Connect and take the first theme, bounded. `None` for the chrome means
    /// "no provider": the configuration's own `theme` values are the look.
    pub(crate) async fn connect_and_fetch()
    -> (Option<Self>, Option<fsettings::Chrome>, Option<fsettings::Fonts>) {
        let proxy = match connect_to_protocol::<fsettings::ThemeMarker>() {
            Ok(p) => p,
            Err(e) => {
                warn!("G3: camellia.settings.Theme is not routed ({e:?}); using the config's look");
                return (None, None, None);
            }
        };
        let watch = proxy.watch();
        let timeout =
            fasync::Timer::new(fasync::MonotonicDuration::from_millis(FIRST_SNAPSHOT_TIMEOUT_MS));
        futures::pin_mut!(watch);
        futures::pin_mut!(timeout);
        match futures::future::select(watch, timeout).await {
            futures::future::Either::Left((Ok(snapshot), _)) => {
                info!(
                    "G3: theme {:?} (generation {}) received at bring-up",
                    snapshot.name.as_deref().unwrap_or("?"),
                    snapshot.generation.unwrap_or(0)
                );
                (Some(Self { proxy }), snapshot.chrome, snapshot.fonts)
            }
            futures::future::Either::Left((Err(e), _)) => {
                warn!("G3: Theme.Watch failed ({e:?}); using the config's look");
                (None, None, None)
            }
            futures::future::Either::Right(_) => {
                warn!(
                    "G3: no theme within {FIRST_SNAPSHOT_TIMEOUT_MS} ms; using the config's look"
                );
                (Some(Self { proxy }), None, None)
            }
        }
    }

    pub(crate) fn start_pump(&self, sender: UnboundedSender<MessageInternal>) {
        let proxy = self.proxy.clone();
        crate::scope::feeds().spawn_local(async move {
            loop {
                match proxy.watch().await {
                    Ok(snapshot) => {
                        let Some(chrome) = snapshot.chrome else {
                            warn!("G3: a theme snapshot carried no chrome table; ignored");
                            continue;
                        };
                        if sender
                            .unbounded_send(MessageInternal::ThemeUpdated {
                                generation: snapshot.generation.unwrap_or(0),
                                name: snapshot.name.unwrap_or_default(),
                                chrome,
                                fonts: snapshot.fonts.map(Box::new),
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(e) => {
                        warn!(
                            "G3: the theme provider went away ({e:?}); keeping the current theme"
                        );
                        return;
                    }
                }
            }
        });
    }
}
