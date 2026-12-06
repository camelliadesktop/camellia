# BR3 — Camellia Browser: connection badge and web profile

Status: **done** (2026-12-04; close-out §5). Follows BR1 and BR2.

Operator decisions (2026-12-04): show whether a page's connection is secure
(1), and keep browsing state between runs (2). Sign-in popups as new windows
(3) is a later task (§6).

## 1. Connection badge

`fuchsia.web` reports no TLS state: a navigation carries the URL and the page
type (`NORMAL` / `ERROR`), nothing about the certificate. The badge is
therefore derived from the scheme (`address::security`, unit-tested), which
is sound because **WebEngine refuses a page whose certificate does not
verify, with no interstitial to click through** (measured: `expired.badssl.com`
logs `net_error -201` -- `CERT_DATE_INVALID` -- and shows the engine's blank
error page). So a loaded HTTPS page was fetched over a verified, encrypted
connection.

| Page | Badge (in the address field) | Inspect `browser/security` |
|---|---|---|
| `https://` | padlock (`connection-secure-symbolic`) | `secure` |
| `http://` to another machine | warning shield + "Not secure" (`security-low-symbolic`) | `not_secure` |
| `http://` to this machine (`localhost`, `*.localhost`, `127.x`, `[::1]`), `data:`, `about:` | none | `neutral` |
| the engine's error page | none, and the message below | `neutral` |

`http://127.0.0.1@evil.example/` is `not_secure` (the user-info is dropped
before the host is read). The badge shows only while the address is the
page's, not while the user is typing.

The engine's error page is blank, so the browser shows "This page could not
be loaded. The site may be unreachable, or its secure connection could not be
verified." over it (`browser/notice`), cleared by the next page that loads.

## 2. Web profile

`CreateContextParams.data_directory` is `/data/web`, the app's own `data`
storage (a new `use` in the manifest): per account, on its encrypted volume,
removed with the app. `data_quota_bytes` is 512 MiB. Inspect
`browser/profile`: `kept`, `cleared` or `none` (no storage, as when started
without an app id: everything is forgotten at exit).

**What persists, measured on this WebEngine (158.0.8112.0):** site storage
(`Local Storage`, IndexedDB, `Session Storage` directories), the GPU and
shader caches, `blob_storage`. **Not cookies.** A cookie with a one-day
`Max-Age`, set over HTTPS and left for 75 s (past Chromium's 30 s cookie
commit), was gone after a restart, and no `Cookies` database, nor any other
file of a disk-backed network context (`Network Persistent State`,
`TransportSecurity`), was ever written: this WebEngine runs its network
context in memory whatever the profile. `fuchsia.web.CookieManager` only
reads and observes cookies, and page script cannot recreate an `HttpOnly`
cookie, so the app cannot persist them itself. Consequence: **a login held
in a cookie (most) ends when the browser closes; a site that keeps its
session in site storage stays logged in.** The profile is kept because it is
correct and costs nothing, and a later WebEngine that persists cookies needs
no change here.

**Clearing.** The browser menu (the toolbar's last button) has "Clear
browsing data and quit": it writes `/data/clear-browsing-data` and closes the
browser; the next start removes `/data/web` before the context is created.
The engine owns the profile while it runs and `fuchsia.web` says nothing
when it has let go of it (`CreateContextParams`, fxbug.dev/42104730), so it
is never removed under a running engine. The menu is drawn over the page,
which is covered while it is open (BR2).

## 3. Security

- The profile is the app's own storage: no other app, and no other account,
  can read it; the account's volume is encrypted at rest.
- One browser per account (the app host brings a running one forward), so
  the profile is never shared between two contexts, as `fuchsia.web`
  requires.
- No new capability: `data` storage reaches every app in `#elements`.

## 4. Test plan

- `fx test camellia_browser_tests`: `address::security` (HTTPS, HTTP to
  another machine, this machine and origin-less pages, error pages, user-info).
- T3 `browser`: a `data:` page is `neutral`; `http://localhost:1/` shows the
  load-failed message and is `neutral`.
- T3 `browser_clear_data`: a fresh start is `kept`; the menu covers the page;
  its item quits the browser; the next start is `cleared`.
- By hand (network): `https://example.com` padlock, `http://neverssl.com`
  "Not secure", `https://expired.badssl.com` refused with the message;
  cookie persistence as in §2.

## 5. Close-out (2026-12-04)

All of §4 passes. Screens checked by hand on FEMU at 1.35: the badge in the
field, the menu over the page, the message over a failed page.

## 6. Next: sign-in popups (BR4)

A page's `window.open` (e.g. "Sign in with Google") does nothing today: no
`PopupFrameCreationListener` is set, so the engine drops the popup. The
engine hands each popup over as its own `Frame`
(`Frame.SetPopupFrameCreationListener`, `OnPopupFrameCreated`), and
libcosmic opens real extra windows on Camellia (`iced::window::open`, as
`cosmic_multi_window_app` does). What the runtime lacks is per-window embedded
views: child viewports attach to the main window only, and the pointer
router and key sink are one per process. BR4: child viewports, the router and
the key sink per window; the engine serves `input3.Keyboard` per view (one
listener per `AddListener` `ViewRef`); each popup Frame gets a window with its
own toolbar-less page, closed when the popup calls `window.close()` (the
Frame closes).
