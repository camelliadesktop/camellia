// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F4b: wlancfg's client side (`fuchsia.wlan.policy`), converted to
//! [`crate::wifi`]'s types. The skeleton: built, routed and unit-tested in
//! its conversions; exercised only on a machine with Wi-Fi (the NUC, H0a).
//!
//! **`ClientProvider` is the machine's single controller** (f4 §6): a second
//! `GetController` closes the new caller's channel. So [`Controller`] is
//! acquired for an action and dropped after it, never held. wlancfg's
//! read-only `ClientListener` is not offered to sessions, so the client state
//! the section shows is what the controller's own update channel reports
//! while it is held ([`Outcome::Scanned`]).

use crate::wifi::{ClientState, Connection, NetworkId, Security, Seen};
use anyhow::{Context as _, Error, anyhow};
use fidl_fuchsia_wlan_policy as wlan;
use fuchsia_component::client::connect_to_protocol;
use futures::{Future, TryStreamExt};

fn security_of(t: wlan::SecurityType) -> Security {
    match t {
        wlan::SecurityType::None => Security::None,
        wlan::SecurityType::Wep => Security::Wep,
        wlan::SecurityType::Wpa => Security::Wpa,
        wlan::SecurityType::Wpa2 => Security::Wpa2,
        wlan::SecurityType::Wpa3 => Security::Wpa3,
    }
}

fn security_to(s: Security) -> wlan::SecurityType {
    match s {
        Security::None => wlan::SecurityType::None,
        Security::Wep => wlan::SecurityType::Wep,
        Security::Wpa => wlan::SecurityType::Wpa,
        Security::Wpa2 => wlan::SecurityType::Wpa2,
        Security::Wpa3 => wlan::SecurityType::Wpa3,
    }
}

fn id_of(id: &wlan::NetworkIdentifier) -> NetworkId {
    NetworkId { ssid: id.ssid.clone(), security: security_of(id.type_) }
}

fn id_to(id: &NetworkId) -> wlan::NetworkIdentifier {
    wlan::NetworkIdentifier { ssid: id.ssid.clone(), type_: security_to(id.security) }
}

fn connection_of(c: wlan::ConnectionState) -> Connection {
    match c {
        wlan::ConnectionState::Connected => Connection::Connected,
        wlan::ConnectionState::Connecting => Connection::Connecting,
        wlan::ConnectionState::Disconnected => Connection::Disconnected,
        wlan::ConnectionState::Failed => Connection::Failed,
    }
}

/// wlancfg's state summary in the model's terms.
pub fn state_of(summary: &wlan::ClientStateSummary) -> ClientState {
    ClientState {
        enabled: summary.state.map(|s| s == wlan::WlanClientState::ConnectionsEnabled),
        networks: summary
            .networks
            .iter()
            .flatten()
            .filter_map(|n| Some((id_of(n.id.as_ref()?), connection_of(n.state?))))
            .collect(),
    }
}

/// One scan result in the model's terms (`None` without an identity).
pub fn seen_of(result: &wlan::ScanResult) -> Option<Seen> {
    Some(Seen {
        id: id_of(result.id.as_ref()?),
        rssi: result.entries.iter().flatten().filter_map(|b| b.rssi).collect(),
        supported: result.compatibility != Some(wlan::Compatibility::DisallowedInsecure)
            && result.compatibility != Some(wlan::Compatibility::DisallowedNotSupported),
    })
}

/// Acknowledge every state update on `stream`, passing each to `on_update`
/// until it returns `false` or the stream ends.
async fn serve_updates(
    mut stream: wlan::ClientStateUpdatesRequestStream,
    mut on_update: impl FnMut(ClientState) -> bool,
) {
    while let Ok(Some(wlan::ClientStateUpdatesRequest::OnClientStateUpdate {
        summary,
        responder,
    })) = stream.try_next().await
    {
        let _ = responder.send();
        if !on_update(state_of(&summary)) {
            return;
        }
    }
}

/// The machine's Wi-Fi controller, held for one action (module docs).
pub struct Controller {
    proxy: wlan::ClientControllerProxy,
}

impl Controller {
    /// Take the controller. Returns it and a future that acknowledges its
    /// state updates, passing each to `on_update` (the caller drives it beside
    /// the action).
    pub fn acquire(
        on_update: impl FnMut(ClientState) -> bool,
    ) -> Result<(Controller, impl Future<Output = ()>), Error> {
        let provider = connect_to_protocol::<wlan::ClientProviderMarker>()
            .context("fuchsia.wlan.policy.ClientProvider")?;
        let (proxy, requests) = fidl::endpoints::create_proxy::<wlan::ClientControllerMarker>();
        let (updates, stream) =
            fidl::endpoints::create_request_stream::<wlan::ClientStateUpdatesMarker>();
        provider.get_controller(requests, updates).context("ClientProvider.GetController")?;
        Ok((Controller { proxy }, serve_updates(stream, on_update)))
    }

    /// Client connections on or off (the section's toggle).
    pub async fn set_enabled(&self, on: bool) -> Result<(), Error> {
        let status = if on {
            self.proxy.start_client_connections().await
        } else {
            self.proxy.stop_client_connections().await
        }
        .context("Start/StopClientConnections")?;
        accepted(status)
    }

    /// Scan, and every result (the iterator drained).
    pub async fn scan(&self) -> Result<Vec<Seen>, Error> {
        let (iterator, server) = fidl::endpoints::create_proxy::<wlan::ScanResultIteratorMarker>();
        self.proxy.scan_for_networks(server).context("ScanForNetworks")?;
        let mut seen = Vec::new();
        loop {
            let batch = iterator
                .get_next()
                .await
                .context("ScanResultIterator.GetNext")?
                .map_err(|e| anyhow!("scan failed: {e:?}"))?;
            if batch.is_empty() {
                return Ok(seen);
            }
            seen.extend(batch.iter().filter_map(seen_of));
        }
    }

    /// The saved networks (identities only: the credentials never leave
    /// wlancfg's side for this caller).
    pub async fn saved(&self) -> Result<Vec<NetworkId>, Error> {
        let (iterator, server) =
            fidl::endpoints::create_proxy::<wlan::NetworkConfigIteratorMarker>();
        self.proxy.get_saved_networks(server).context("GetSavedNetworks")?;
        let mut ids = Vec::new();
        loop {
            let batch = iterator.get_next().await.context("NetworkConfigIterator.GetNext")?;
            if batch.is_empty() {
                return Ok(ids);
            }
            ids.extend(batch.iter().filter_map(|c| c.id.as_ref().map(id_of)));
        }
    }

    /// Join an open or saved network.
    pub async fn connect(&self, id: &NetworkId) -> Result<(), Error> {
        accepted(self.proxy.connect(&id_to(id)).await.context("Connect")?)
    }

    /// Save a secured network with its password (wlancfg then joins it).
    /// The password is wiped here, sent or not.
    pub async fn save(&self, id: &NetworkId, mut password: Vec<u8>) -> Result<(), Error> {
        let mut config = wlan::NetworkConfig {
            id: Some(id_to(id)),
            credential: Some(wlan::Credential::Password(password.clone())),
            ..Default::default()
        };
        wipe(&mut password);
        let result = self.proxy.save_network(&config).await;
        if let Some(wlan::Credential::Password(p)) = config.credential.as_mut() {
            wipe(p);
        }
        result.context("SaveNetwork")?.map_err(|e| anyhow!("wlancfg refused the network: {e:?}"))
    }

    /// Forget a saved network.
    pub async fn forget(&self, id: &NetworkId) -> Result<(), Error> {
        self.proxy
            .forget_network(&id_to(id))
            .await
            .context("ForgetNetwork")?
            .map_err(|e| anyhow!("wlancfg refused to forget: {e:?}"))
    }
}

/// One thing the section asks wlancfg to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Scan, and read the saved networks.
    Scan,
    SetEnabled(bool),
    Connect(NetworkId),
    Forget(NetworkId),
}

/// What an [`Action`] came back with.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The scan, the saved networks and wlancfg's client state as the
    /// controller's channel last reported it (`None`: not yet).
    Scanned {
        seen: Vec<Seen>,
        saved: Vec<NetworkId>,
        state: Option<ClientState>,
    },
    Done,
}

/// Do one action: take the controller, act, and drop it (module docs). Fails
/// if another holds the controller (wlancfg closes this caller's channel).
pub async fn perform(action: Action) -> Result<Outcome, Error> {
    let latest = std::cell::RefCell::new(None);
    let (controller, acks) = Controller::acquire(|state| {
        *latest.borrow_mut() = Some(state);
        true
    })?;
    let work = async {
        match &action {
            Action::Scan => {
                let seen = controller.scan().await?;
                let saved = controller.saved().await?;
                Ok(Outcome::Scanned { seen, saved, state: latest.borrow_mut().take() })
            }
            Action::SetEnabled(on) => controller.set_enabled(*on).await.map(|()| Outcome::Done),
            Action::Connect(id) => controller.connect(id).await.map(|()| Outcome::Done),
            Action::Forget(id) => controller.forget(id).await.map(|()| Outcome::Done),
        }
    };
    futures::pin_mut!(work);
    futures::pin_mut!(acks);
    match futures::future::select(work, acks).await {
        futures::future::Either::Left((result, _)) => result,
        futures::future::Either::Right(((), _)) => {
            Err(anyhow!("the Wi-Fi controller was closed (another holds it?)"))
        }
    }
}

fn accepted(status: wlan::RequestStatus) -> Result<(), Error> {
    match status {
        wlan::RequestStatus::Acknowledged => Ok(()),
        other => Err(anyhow!("wlancfg: {other:?}")),
    }
}

/// Overwrite a secret in place, in a way the optimiser keeps (the tree's
/// `zeroize` is a no-op fork: CLAUDE.md; the accounts daemon's
/// `secret::wipe` is the same loop).
pub fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: `b` is a valid, exclusive reference to a byte.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fidl_id(ssid: &str, t: wlan::SecurityType) -> wlan::NetworkIdentifier {
        wlan::NetworkIdentifier { ssid: ssid.as_bytes().to_vec(), type_: t }
    }

    #[test]
    fn a_state_summary_converts() {
        let summary = wlan::ClientStateSummary {
            state: Some(wlan::WlanClientState::ConnectionsEnabled),
            networks: Some(vec![
                wlan::NetworkState {
                    id: Some(fidl_id("Home", wlan::SecurityType::Wpa2)),
                    state: Some(wlan::ConnectionState::Connected),
                    ..Default::default()
                },
                wlan::NetworkState {
                    id: None,
                    state: Some(wlan::ConnectionState::Failed),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        };
        let s = state_of(&summary);
        assert_eq!(s.enabled, Some(true));
        assert_eq!(
            s.networks,
            [(
                NetworkId { ssid: b"Home".to_vec(), security: Security::Wpa2 },
                Connection::Connected
            )],
            "an entry without an identity is dropped"
        );
        assert_eq!(state_of(&wlan::ClientStateSummary::default()).enabled, None);
    }

    #[test]
    fn a_scan_result_converts_and_unsupported_is_marked() {
        let result = wlan::ScanResult {
            id: Some(fidl_id("Cafe", wlan::SecurityType::None)),
            entries: Some(vec![
                wlan::Bss { rssi: Some(-60), ..Default::default() },
                wlan::Bss { rssi: None, ..Default::default() },
                wlan::Bss { rssi: Some(-50), ..Default::default() },
            ]),
            compatibility: Some(wlan::Compatibility::Supported),
            ..Default::default()
        };
        let s = seen_of(&result).unwrap();
        assert_eq!(s.rssi, [-60, -50]);
        assert!(s.supported);
        let old = wlan::ScanResult {
            id: Some(fidl_id("Old", wlan::SecurityType::Wep)),
            compatibility: Some(wlan::Compatibility::DisallowedInsecure),
            ..Default::default()
        };
        assert!(!seen_of(&old).unwrap().supported);
        assert!(seen_of(&wlan::ScanResult::default()).is_none());
    }

    #[test]
    fn identities_round_trip() {
        for s in [Security::None, Security::Wep, Security::Wpa, Security::Wpa2, Security::Wpa3] {
            let id = NetworkId { ssid: b"x".to_vec(), security: s };
            assert_eq!(id_of(&id_to(&id)), id);
        }
    }

    #[test]
    fn wipe_zeroes() {
        let mut secret = b"hunter2".to_vec();
        wipe(&mut secret);
        assert!(secret.iter().all(|b| *b == 0));
    }
}
