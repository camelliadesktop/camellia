# camellia_zoneinfo

The platform's prebuilt time-zone files (TZif), served as a read-only directory
to the apps that show local time. No code: a package, and a manifest that exposes
it. A static child of the session.

It is Camellia's own because F33's `zoneinfo-provider` exposes a folder its
package does not have. Design:
[g8_n0_intl_design.md](../documentation/g8_n0_intl_design.md) §6.3.
