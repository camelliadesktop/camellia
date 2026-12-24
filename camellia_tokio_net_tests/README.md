# camellia_tokio_net_tests

What tokio's network I/O does on Fuchsia, measured on the device (DEBT22):
traffic, wakeups and idle CPU over a hermetic netstack's loopback.

    fx test camellia_tokio_net_tests

It is a measurement for ported apps. Camellia's own networking uses
`fuchsia_async` (for example `fuchsia_hyper`); what works and what does not is in
[tech_debt.md](../documentation/tech_debt.md).
