# camellia_polling_tests

Device tests of the `polling` fork's Zircon-port backend (DEBT19), through
polling's own API and through compio, the runtime Files uses; and of compio's
current-runtime slot (DEBT10, `src/current_runtime.rs`).

    fx test camellia_polling_tests

The code under test is
`third_party_patches/forks/polling-3.11.0/src/fuchsia.rs`. Why a port and not
`poll`: [tech_debt.md](../documentation/tech_debt.md).
