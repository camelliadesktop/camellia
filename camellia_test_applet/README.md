# camellia_test_applet

Test-only third-party applets, for the scenarios that check how the panel
treats an applet an installed app brings. **Never in a release image.**

Each is an app package (`camellia_app_package`) whose `app.ron` declares a
panel applet behind the `panel.applet` permission, published only to the test
repository the `repository` test stage creates.

| Package | Behaviour |
|---|---|
| `camellia_test_applet` | draws a label; a click opens a popup; a **right click panics** (the crash case) |
| `camellia_test_applet_hang` | never serves its view (the hang case: retired after the timeout and relaunched with backoff) |
| `camellia_test_applet_wide_*` | wide applets, to fill the third of the bar installed applets share |

The hang variant is the same binary started with
`CAMELLIA_TEST_APPLET_MODE=hang` by its own manifest.

## Tests

Used by the golden scenarios `third_party_applet`, `hanging_applet`,
`applet_overflow` and `applet_not_granted`, run with
`python3 src/camellia/testing/run_all.py --only repository`.

## Design

[documentation/f8_third_party_applets.md](../documentation/f8_third_party_applets.md)
§5.
