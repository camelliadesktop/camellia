// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Running a child to completion, shared by the test root and the `user` role.

use anyhow::{Error, anyhow, bail};
use fidl::endpoints::create_proxy;
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use futures::TryStreamExt;

/// Creates `name` in `collection` with `dynamic_offers`, starts it, and
/// waits for it to stop. Returns its exit code.
pub async fn run_child(
    collection: &str,
    name: &str,
    url: &str,
    dynamic_offers: Vec<fdecl::Offer>,
) -> Result<Option<i64>, Error> {
    let realm = fuchsia_component::client::connect_to_protocol::<fcomponent::RealmMarker>()?;
    let (controller, controller_server) = create_proxy::<fcomponent::ControllerMarker>();
    realm
        .create_child(
            &fdecl::CollectionRef { name: collection.into() },
            &fdecl::Child {
                name: Some(name.into()),
                url: Some(url.into()),
                startup: Some(fdecl::StartupMode::Lazy),
                ..Default::default()
            },
            fcomponent::CreateChildArgs {
                dynamic_offers: (!dynamic_offers.is_empty()).then_some(dynamic_offers),
                controller: Some(controller_server),
                ..Default::default()
            },
        )
        .await?
        .map_err(|e| anyhow!("CreateChild({collection}:{name}) refused: {e:?}"))?;

    let (execution, execution_server) = create_proxy::<fcomponent::ExecutionControllerMarker>();
    controller
        .start(fcomponent::StartChildArgs::default(), execution_server)
        .await?
        .map_err(|e| anyhow!("Start({collection}:{name}) refused: {e:?}"))?;
    let mut events = execution.take_event_stream();
    while let Some(event) = events.try_next().await? {
        if let fcomponent::ExecutionControllerEvent::OnStop { stopped_payload } = event {
            return Ok(stopped_payload.exit_code);
        }
    }
    bail!("{collection}:{name}: ExecutionController closed without OnStop")
}
