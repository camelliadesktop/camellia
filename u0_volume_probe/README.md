# u0_volume_probe

The probes from the encrypted-volumes spike (U0), which proved that a
session can create, lock, remount and remove per-user encrypted Fxfs volumes
before the accounts daemon was built on the same approach.

## The probes

- **`volume-probe`** (`src/main.rs`): creates, locks, remounts and removes
  encrypted volumes, with its own crypt service. It ran as a session child
  during the spike; the accounts daemon now has that role, so the session no
  longer includes it and it cannot be run there.
- **`cf_probe/`**: the component-framework half of the spike, as a hermetic
  test (`fx test camellia_cf_probe_tests`). It checks that a per-login user session,
  created as a dynamic child, can receive the user's volume by dynamic offer
  and back its apps' storage with it: the shape the user layer now has.

Both are kept as the spike's evidence and still build and test. Nothing
else depends on this folder: the core shard that carries `Volumes` to the
session lives with the accounts daemon
(`camellia_accounts/meta/camellia_volumes.core_shard.cml`).

## Tests

`fx test camellia_volume_probe_tests`, `fx test camellia_cf_probe_tests`.

## Design

[documentation/u0_encrypted_volumes_spike.md](../documentation/u0_encrypted_volumes_spike.md)
(§2.4 and §7.2: the crypt child; §7.4: the component-framework probe). The
accounts daemon built on it is
[camellia_accounts](../camellia_accounts/README.md).
