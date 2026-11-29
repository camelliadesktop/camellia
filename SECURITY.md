# Security policy

## Status

Camellia is **pre-alpha** software, developed and tested on the Fuchsia
emulator. There are no supported releases yet, and it should not be used to
protect real data. Security reports are still very welcome: Camellia handles
accounts, encrypted per-user storage, app permissions and software updates,
and finding problems now is the point.

## Reporting a vulnerability

Please report vulnerabilities **privately**, never in a public issue or pull
request:

- by email to **security@camelliadesktop.org**, or
- through GitHub's private vulnerability reporting on this repository
  (the Security tab, "Report a vulnerability").

Include what you found, where (component, file or protocol), how to
reproduce it, and the Fuchsia and Camellia revisions you used. We will
acknowledge the report, keep you informed while we look into it, and credit
you in the fix unless you prefer otherwise.

## Scope

In scope: Camellia's own code in this repository, including its component
manifests and capability routing, the accounts daemon and its encryption,
the files service, the app host and permission grants, the Store and its
update path, and Camellia's patches to the Fuchsia tree
(`third_party_patches/`).

Out of scope here: vulnerabilities in Fuchsia itself, libcosmic, COSMIC's
applications or other upstream projects. Please report those to the
projects concerned (Fuchsia:
[fuchsia.dev/fuchsia-src/contribute/report-issue](https://fuchsia.dev/fuchsia-src/contribute/report-issue)).
If one affects Camellia, a note to us as well is appreciated.
