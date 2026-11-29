# camellia_cml (test-only)

Reads component manifests for routing tests (P7c), parsed with
`serde_json5` rather than matched as strings. Privilege in Camellia is a
fact of the component graph, so the tests that guard it must read the graph
as component_manager will.

```rust
let session = camellia_cml::Manifest::parse(include_str!("../../session/meta/camellia_session.cml"));
assert_eq!(session.targets_of("camellia.apps.Grants"), ["#camellia_app_host"]);
assert!(session.offers_of("camellia.accounts.UserState.store")[0].dependency.as_deref() == Some("weak"));
```

`offers()`, `offers_of(name)`, `targets_of(name)`, `offered_to(target)`,
`uses()`, `use_of(name)`, `declares`, `exposes`, `collections()`,
`collection(name)`. Shard includes are not followed.

Used by `camellia_store/src/routing.rs` (who may install, browse, decide
permissions, grant, restart; no ambient authority for apps) and
`camellia_accounts/src/volume.rs` (the `UserState` names). A test that
`include_str!`s a manifest lists it in its BUILD `inputs`.
