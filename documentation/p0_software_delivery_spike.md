# P0 — Software delivery: the architecture and the spike

Status: **spike done: P0a (§11.1-11.4) and P0b (§11.5); the release configuration and P0c next** (2026-11-21; decisions §4 agreed with the
operator the same day). Epic P, ROADMAP_WM.md. P0a (apps) and P0b (the system image)
are spikes: their deliverable is this document's §9 answered and the hand
proof (§10). P0c is the publishing pipeline. Inputs: SHELL_ARCHITECTURE.md
§3i, P1a (one identity per app, the app host), U4 (the user layer), H0b
(the live stick; H0c installs to disk).

## 1. Goals and non-goals

Goals:
- **One delivery system for the image and the apps**: a Camellia-owned,
  TUF-signed package repository at `camelliadesktop.org` (Cloudflare R2)
  holding the system update, every app and the catalogue.
- **The image updates itself**: it downloads in the background, then shows
  a "Restart to update" notification; A/B slots with the platform's
  commit-or-revert.
- **Apps install, update and uninstall at run time**, with no OTA. Every
  app in the library, the demo apps included, ships preinstalled in the
  image and is updatable from the repository.
- **Camellia's own namespace**: packages delivered from the repository are
  `fuchsia-pkg://camelliadesktop.org/<name>`. Camellia is a derivative
  product, not affiliated with Fuchsia or Google, and does not publish
  under `fuchsia.com`.
- Apps can be released independently of the image (not on day one: §6.4).

Non-goals:
- Third-party publishers, publisher signing, paid apps, user-added
  repositories (Epic P follow-ons). The operator is the only publisher.
- Release channels. Everything is alpha; §6.5 keeps stable and beta
  possible without building them (P8).
- The `user` build type. Eng and userdebug only for now (§2 row 3).
- The Store app (P5), the full catalogue format (P2), the metadata schema
  (P1). This document fixes only what they must agree on.

## 2. Facts (read from the tree, 2026-11-21)

| Fact | Source | Consequence |
|---|---|---|
| pkg-cache keeps an **upgradable packages** map (unpinned URL to hash) set by `PackageCache.SetUpgradableUrls`. The mapped hash is protected from GC and resolves **before** the TUF repository, so it also works offline | `sdk/fidl/fuchsia.pkg/cache.fidl:98`, `pkg-cache/src/upgradable_packages.rs`, `full_package_resolver.rs:29` (order: base, upgradable, eager, TUF, cache) | "Installed" and "kept by GC" are one platform fact; no pkg-cache patch |
| The map is **not persisted**. The caller sets it once per boot; until then every non-base resolve and GC (so OTA) blocks | `cache.fidl:98-102` | The caller is a boot-time daemon that persists the set itself |
| `software_delivery.enable_upgradable_packages` routes `fuchsia.pkg.PackageCache` from core through session-manager to **the session** | `session_manager_enable_pkg_cache.core_shard.cml`, `session_manager.cml:208`, `platform_configuration/src/subsystems/session.rs:34` | The platform's intended caller is the session. Assembly allows it on **eng and userdebug only** |
| `SetUpgradableUrls` **inserts or replaces, never removes** | `upgradable_packages.rs:37-69` | Uninstall frees the blobs only after the next boot (§3.2) |
| An upgradable URL resolves with **no blob source**: its blobs must already be on disk | `full_package_resolver.rs:299-306` (`Ok((hash, None))`) | Pinning does not download. Fetch first, then pin |
| A **pinned** URL whose unpinned form is in the map is refused (`PinnedUpgradablePackage`) | `full_package_resolver.rs:302` | Fetching v2 of an installed app needs another URL (§3.3) |
| A **pinned** URL not in the map fetches that exact hash from the TUF repository's blob directory | `full_package_resolver.rs` (`url.hash().unwrap_or(merkle_root)`) | Fresh installs are a pinned resolve with the catalogue's hash |
| A base package can never be upgradable; a **cache** package can, and the upgraded hash then shadows the image's copy | `upgradable_packages.rs:54`, test `cache_fallback_then_upgrade` | Updatable apps ship in cache, not base |
| Base resolution does not wait for `SetUpgradableUrls` | test `set_upgradable_urls_does_not_block_base_packages` | Everything the image needs to work must be base (§4.1) |
| Base packages are always named `fuchsia-pkg://fuchsia.com/<name>` inside pkg-cache, whatever the build said | `pkg-cache/src/frozen_index.rs:63` | Base URLs stay `fuchsia.com`: an internal name, never fetched |
| An unpinned URL with no repository for its host, or an unreachable one, falls back to the image's cache copy (`RepositoryNotFound`, `UpstreamConnection`); a repository that answers wins over the cache copy | `full_package_resolver.rs:311-345` | Offline, preinstalled apps still run; online, an unpinned preinstalled app would run the repository's newest on every launch, so the store pins them (§3.4) |
| **Eng** builds ship the UI stack in cache (`scenic`, `scene_manager`, `text_manager`, `a11y-manager`, `ui`), a developer convenience so `fx serve` can update it without OTA; **userdebug and user** builds put the same packages in base | `platform_configuration/src/subsystems/ui.rs:44-90` (`ui_eng` vs `ui_user_and_userdebug`), the assembled `system_image/data/cache_packages.json` (step 2) | On eng, the display waits for the store's boot call (§4.3); a release image is built **userdebug**, where the display is base and updates only by OTA (§4.4) |
| **Pins steer resolution only through pkg-cache's own full resolver** (`fuchsia.pkg.PackageResolver-full`, `fuchsia.component.resolution.Resolver-full` served by `bootstrap/pkg-cache`), which nothing outside bootstrap reaches. The session's `fuchsia-pkg` resolver is core's legacy `pkg-resolver` (`core-env-full-resolver.core_shard.cml`), which goes base, TUF, image cache and never reads the pins; root's `Resolver-full` is pkg-resolver's, renamed (`core.cml:843`). What the pins do reach everywhere: GC protection (`gc_service.rs`), and the full resolver and GC wait for the first call | `pkg-cache/src/main.rs:226-485`, `pkg-resolver/src/resolver_service.rs:743`, `pkg-resolver-common.shard.cml:43` (found after step 2) | Without routing pkg-cache's full resolver to the session, an installed app launches the repository's newest online and fails offline. Step 2's apps launched through pkg-resolver's image-cache fallback, not the pins. §4.5 |
| pkg-cache's full resolver is offered `fuchsia.pkg.Authority` (TUF lookups) and `fuchsia.pkg.http.Client` (blob downloads) **from `void`** upstream: it resolves base, pinned and image-cache packages, never a repository's | `pkg-cache.bootstrap_shard.cml:41-48`; found on device (step 3: "fuchsia.pkg.Authority was closed: NOT_FOUND") | The routing patch also gives it both (§4.5) |
| pkg-resolver's `Authority` applies rewrite rules before the TUF lookup | `pkg-resolver/src/authority_service.rs:49` | A second repository name works as an alias (§3.3) |
| Cache packages keep the **repository host they were built with** | `assembly/base_package/src/base_package.rs:231` (`fuchsia-pkg://testrepository.com/...`), `fuchsia_package(repository = ...)`, `build/components/fuchsia_package.gni:188` | Cache packages can be `camelliadesktop.org` packages |
| Routing is not enough: component_manager's security policy allowlists `fuchsia.pkg.PackageCache` and names no session component. A product may add one (`product.component_policy.product_policies`, `platform_capabilities.session`), but not through developer overrides: assembly's `developer_provided_files` takes one path per field and that field is a list | `src/security/policy/component_manager_policy.json5:408`, `assembly/component_manager_config/src/compile.rs:79-110`; found on device (step 1) | Blessed one-entry patch to the eng policy (`third_party_patches/component-policy-package-cache.patch`); a real product config uses a product policy instead |
| `fuchsia.pkg.PackageResolver` is **not** routed to the session | `session_manager.cml` | The store needs a blessed route (§3.3, like U0's `Volumes`) |
| `fuchsia.update.installer.Installer` **is** routed to the session: `StartUpdate(url, options, monitor, reboot_controller)`; `RebootController.Detach()` holds the reboot indefinitely | `session_manager.cml:193`, `src/sys/pkg/fidl/fuchsia.update.installer/installer.fidl:41,97` | Camellia can stage an update and reboot when the user says so |
| `system-update-checker` **unblocks the reboot as soon as the update is staged** | `system-update-checker/src/apply.rs:160-180` | The stock checker cannot do "Restart to update"; it must not run |
| `software_delivery.update_checker: product_provided` installs `null-update-checker` and keeps the system-update realm | `swd.rs:222`, `bundles/assembly/BUILD.bazel:3625` | Camellia is the checker; the installer remains |
| `fuchsia.hardware.power.statecontrol.Admin` and `fuchsia.update.CommitStatusProvider` are routed to the session | `session_manager.cml:70,192` | Reboot and "is this boot committed" are available |
| Static repository configs (root keys and mirrors) come from `software_delivery.tuf_config_paths`; the `//local` override can set `platform` and `cache_packages` | `swd_config.rs:30`, `build/assembly/developer_overrides.gni:28,57` | Keys, checker, upgradable mode and the cache set all go in `//local` |
| Workbench ships the **devhost** keys | `products/workbench/BUILD.bazel:33` | Today any image trusts the dev keys; release images must not |
| `ffx target repository register --alias <host>` maps another host to the dev repository by rewrite rule | `ffx/plugins/target/repository/register/src/args.rs:46` | `fx serve` can answer for `camelliadesktop.org` during development |

## 3. Architecture

```
operator machine (this dev environment; keys encrypted with age)
  fx build -> package-tool repository publish -> sign -> catalogue
           -> rclone to R2 (blobs first; metadata no-cache, blobs immutable)
                                     |
            https://pkg.camelliadesktop.org/alpha/   (R2 + custom domain)
             repository/{N.root,targets,snapshot,timestamp}.json
             blobs/1/<hash>                 delivery blobs, content-addressed
             packages: update, catalog, one per app
                                     |
device (eng/userdebug, A/B on disk)  v
 core: pkg-cache (upgradable on) . pkg-resolver (our tuf_config + staging
       alias, §3.3) . system-updater . system-update-committer (stock)
       update_checker: product_provided (null-update-checker)
 camellia_session                                         [base]
  |- camellia_store  static, eager                         [base, subpackage]
  |    <- PackageCache, PackageResolver, Installer,
  |       statecontrol.Admin, CommitStatusProvider
  |    |- boot: /data/installed.ron -> reconcile -> SetUpgradableUrls
  |    |- armed timer: refresh catalogue, fetch app updates, repin
  |    |- system: StartUpdate(pinned update URL) + Detach -> notification
  |    `- serves camellia.apps.{Catalog, Installer, Updates} (P3)
  |- WM, accounts, settings, greeter, shell fleet, Settings app ... [base]
  `- user layer: Files, Text Editor, Media, Play, demo apps   [cache:
                 preinstalled, camelliadesktop.org, updatable]
```

### 3.1 One repository, one trust root

One TUF repository per channel (§6.5), one set of root keys in the image.
It holds three kinds of package:

- `update`: the system image (Fuchsia's update package: images for the
  paver plus the base and cache package lists).
- `catalog`: the signed index (P2). For every app, the versions on offer,
  each with its **pinned package URL**, its version, and the system
  releases it runs on; for the system, the current release's pinned
  `update` URL. The catalogue is the single authority on what is current:
  the store reads hashes from it and never asks the repository for an
  app's hash.
- One package per app, carrying the P1 `data/app.ron`.

`pkg-resolver` verifies everything with TUF; a tampered catalogue, app or
update fails resolution (so P2's acceptance falls out of this design).

### 3.2 `camellia_store`: the one owner of the installed set

A static child of `camellia_session`, started eagerly, a session
subpackage (so base, §4.1).

- **Persisted set**: `/data/installed.ron` holds the system-wide installed
  set as pinned URLs plus each account's installed list. The upgradable
  map is the **union**; an account's library is a filter over it (blobs
  are system-wide, the list is per user: SHELL_ARCHITECTURE.md §3i). An app
  leaves the union only when no account has it.
- **At boot**, before anything can resolve a cache package: read the set,
  reconcile it with the image (§3.4), call `SetUpgradableUrls` with only
  versions whose blobs are present. If the file is missing or corrupt,
  call it with the empty set (the preinstalled copies then resolve) and
  log it. Never leave resolution blocked; this is a watchdog input (§7).
- **Install** (not in the map): resolve the catalogue's pinned URL through
  `PackageResolver` (fetches only the blobs not on disk, keeps the package
  while the store holds it open), then add it to the set, persist
  atomically, `SetUpgradableUrls`.
- **Update** (in the map at the old hash): fetch through the staging alias
  (§3.3), then repin to the new hash. A running app keeps its version
  until the next launch (open packages are GC-protected).
- **Uninstall**: remove the app from the account's list at once (the
  library stops showing it). If the union loses it, it is left out of the
  next boot's `SetUpgradableUrls`; the map cannot remove an entry
  (§2), so the blobs are reclaimed by the first GC after that reboot. The
  app's storage is deleted in P3 (S0 §4.6).
- **Refresh**: an armed timer (P6), not a poll loop. The catalogue is
  resolved by its unpinned URL and never put in the map, so each refresh
  goes to TUF; the last good copy stays in `/data` for offline browsing.

### 3.3 Fetching a new version of an installed app

The map refuses a pinned resolve of a mapped URL (§2), and pinning does
not download. So a new version is fetched under a **staging alias**: a
second host, `staging.camelliadesktop.org`, that names the same repository
(a static rewrite rule to `camelliadesktop.org`, or a second repository
config with the same root and mirror; P0a picks one). The store resolves
`fuchsia-pkg://staging.camelliadesktop.org/<name>?hash=<new>`, which is not
in the map, so pkg-cache fetches the new blobs; then it calls
`SetUpgradableUrls` with `fuchsia-pkg://camelliadesktop.org/<name>?hash=<new>`
and the blobs are already there. The alias is only ever used by the store.

Nothing is hosted under the alias: in a `fuchsia-pkg://` URL the host names
a repository *config* (mirror URL plus root keys), not a DNS name. On FEMU
the alias is a rewrite rule (`ffx ... --alias
staging.camelliadesktop.org`, §11.4); a release image ships it as a second
repository config with the same mirror and keys (`tuf_config_paths`, P0b),
which needs no config-data plumbing.

### 3.4 Base and cache

The rule (decided 2026-11-21): **everything a functioning image needs is
base and updates by OTA.** What is left, the applications, ships in cache
and is updatable from the repository.

| Set | What | Package host | Updates by |
|---|---|---|---|
| **base** | `camellia_session` and its subpackages (WM, accounts, settings, the store, supervisor, clipboard, fonts, icons, wallpapers, the user layer: files service, file chooser, element manager), the greeter, the shell fleet (panel, dock, launcher, bg, clock and notification applets), the Settings app, the `*_ctl` tools | `fuchsia.com` (internal, §2) | OTA |
| **cache** | Files, Text Editor, Media player, Play, Gallery, Hello, Windows, Counter, the open-dialog example | `camelliadesktop.org` | the store, or the next OTA |

`base_packages.gni` splits into `camellia_base_packages` and
`camellia_cache_packages`; `//local` passes the second as
`cache_packages`. Each cache package's `fuchsia_package` gets
`repository = "camelliadesktop.org"`, and every URL naming it moves with it
(`apps.ron`, Camellia's `element_manager` config for `#files_app`, the
golden harness, tests). P1 later derives those URLs from the package
metadata.

**Preinstalled is installed.** At boot the store reads the image's cache
index (`PackageCache.CachePackageIndex`) and pins every
`camelliadesktop.org` package in it at the image's hash, unless the
installed set has a version of it. Without that pin, a launch would ask
the repository first (§2) and run its newest version, silently and only
when online. With it, a launch is offline and runs the version the store
chose; an update is something the store does.

**Reconciliation after an OTA**: a pin shadows the image's copy (priority
2 over 5). If an OTA brings an image whose copy of an app is newer than
the pinned one, the store must drop the pin or the user keeps the older
app. At boot the store compares, per app, the pinned version with the
image's (from the P1 metadata the image carries, read through
`PackageCache.CachePackageIndex`) and keeps the newer. P0a proves the
shadowing; P1 supplies the versions.

### 3.5 System updates: Camellia is the update checker

`update_checker: product_provided`, so the stock checker does not run
(§2: it reboots unasked). The store:

1. reads the catalogue's pinned `update` URL; if it differs from the
   running release, calls `Installer.StartUpdate(url, initiator = SERVICE,
   ...)` with a `RebootController` and sends `Detach` at once;
2. on `WaitToReboot`, posts an E5 notification "Restart to update"
   (Settings > About shows the same state);
3. on the user's click, `statecontrol.Admin.PerformReboot` with reason
   system update;
4. after the reboot, the stock `system-update-committer` commits the new
   slot after its health checks, or the bootloader falls back.

## 4. Decisions and their reasons

### 4.1 Everything the image needs is base (operator, 2026-11-21)

Two reasons, one from the platform and one from the operator.
- A non-base resolve blocks until `SetUpgradableUrls` is called, and the
  store that calls it is a child of the session. An upgradable session
  would wait for its own child: deadlock at boot. The WM is a session
  subpackage, so it is base too.
- A store fault must never leave a machine without a login, a panel or
  Settings. So the greeter, the shell fleet and the Settings app are base,
  which also removes any version skew between the WM and the shell (they
  change together, by OTA). An OTA is differential, so updating them that
  way costs only their changed blobs.

### 4.2 Camellia's namespace (operator, 2026-11-21)

Everything delivered from the repository is `camelliadesktop.org`. Base
packages keep `fuchsia.com` because pkg-cache names every base package so
(§2); that name is internal and never resolved over the network.

### 4.3 A boot-time dependency on the store

Clients of pkg-cache's full resolver, and GC, wait for the store's first
`SetUpgradableUrls`. The session's legacy resolver does not wait (§2), so
today nothing on the display's path does, eng or not. Once Camellia's apps
resolve through the full resolver (§4.5), the applications wait for the
store, and on a release (userdebug) image nothing the display needs is
outside base (§4.4). Guards: it is eager and in base, does no network work before that
call, reads one small file and the cache index, falls back to the empty
set on any read error, and answers in about 3 ms on FEMU (1.2 s after
boot). It makes exactly one call with the whole set: an early empty call
to unblock sooner would also let a boot-time GC run before installed
(non-image) apps are pinned, and delete them.

### 4.4 Release images are userdebug (operator, 2026-11-21)

Anything the display needs must be base and change only with a signed
system update. Assembly already does this for userdebug and user builds
(§2), so release images are built **userdebug**, not eng; eng stays the
development configuration, where the UI stack in cache is Fuchsia's own
convenience. P0b defines the release configuration and must also:
- grant `PackageCache` to the store there: the eng policy patch does not
  apply to userdebug without sl4f (`component.rs:166-175` picks
  `component_manager_policy_userdebug.json5`), so a release product sets
  it as a product policy (`platform_capabilities.session`), in a real
  product config rather than a developer override (§2);
- drop `with_synthetic_device_support` (the `wm-ctl input` helper);
- swap the devhost keys for Camellia's root (§6.3).

### 4.5 Pin-aware resolution for Camellia's apps (operator, 2026-11-21)

The pins must decide what an app launch runs (§2). Of three ways (route
pkg-cache's resolver to Camellia's app collections; patch pkg-resolver to
read the pins; switch the whole session environment), the operator chose
the first, the narrowest:

- pkg-cache's `Resolver-full` and `PackageResolver-full` leave bootstrap
  renamed `...-pkg-cache` (pkg-cache's bootstrap shard), root offers them
  to core (`core.root_shard.cml`), `//local`'s
  `camellia_store.core_shard.cml` to session-manager, and
  `session_manager.cml` to the session: one blessed patch,
  `third_party_patches/pkg-cache-full-resolver.patch`. No policy entry is
  needed (neither name is allowlisted).
- `camellia_store` declares the resolver capability
  `camellia_app_resolver` and hands each connection to
  `Resolver-pkg-cache` unchanged (`connect_channel_to_protocol_at_path`).
- The user layer's `#elements` and `#files_app` run in `apps-env`, whose
  `fuchsia-pkg` resolver is that one. Everything else in the session keeps
  the platform's resolver.
- Step 3 found the full resolver cut off from repositories upstream
  (`Authority` and `http.Client` from `void`, §2). The same patch has core
  expose both (pkg-resolver, network), root add them to its existing weak
  core-to-bootstrap offer, and pkg-cache's shard take them from its parent.

pkg-cache's full resolver is the platform's own direction ("most non-OTA
packages on products that support ephemeral resolution"), so a later
Fuchsia upgrade is expected to absorb the routing.

## 5. Publishing and hosting (P0c)

- **Build**: in-tree, as today. A release is a build plus `package-tool
  repository publish` into a local repository directory holding every
  version still offered.
- **Host**: Cloudflare R2 behind `pkg.camelliadesktop.org`. Cache rules:
  `blobs/*` immutable (`max-age=31536000, immutable`);
  `repository/*.json` `no-cache` (TUF needs fresh metadata).
  `pkg-resolver` fetches over HTTPS with the image's root certificates.
- **Upload**: `rclone sync`, blobs before metadata, so a device never
  sees metadata naming a blob that is not there yet.
- **Cleaning up old blobs**: the repository is append-only, so cleanup is
  ours. `tools/repo_gc.py` computes the **live set**: the blobs of every
  package version the current catalogue offers, the current and previous
  `update` (a device mid-update, or one that rolled back), and anything
  published in the last N days (grace for devices holding older metadata).
  Everything else is deleted from R2 and the local repository after the
  new metadata is live. Dry-run by default.
- `tools/release.py`: build, publish, sign, regenerate the catalogue,
  upload, GC dry-run, in one command.

## 6. Security and keys

### 6.1 TUF roles

| Role | Signs | Lives | Expiry |
|---|---|---|---|
| root | the other roles' keys | encrypted (`age`) on the build machine, backed up offline | 1 year |
| targets | which packages exist and their hashes | encrypted (`age`) on the build machine | 1 year (alpha) |
| snapshot | the set of targets metadata | build machine | 1 year (alpha) |
| timestamp | freshness | build machine (later CI), re-signed on a schedule | 30 days (alpha) |

### 6.2 Keys on the build machine (operator, 2026-11-21)

For the alpha, all keys live on this dev environment, encrypted with
`age`:
1. Outside the Fuchsia tree and any git repository; never uploaded to R2.
2. The root key backed up offline in two places (an encrypted USB stick
   and a password manager). Losing root means every installed device must
   be reflashed by hand.
3. Rotation planned: devices follow a chain of signed root versions
   (`N.root.json`, signed by the old and new keys), so root can move to a
   hardware key before the beta with no reflash. Do it before anyone
   else's machine runs Camellia.

The accepted risk: whoever owns the build machine can sign an update for
every device, which for a single publisher is already true of the machine
that builds the image.

### 6.3 What a device trusts

Release images carry our root (`tuf_config_paths`) and **not** the devhost
keys. Developer images keep the devhost repository so `fx serve` works,
with `--alias camelliadesktop.org` (§2) so cache packages resolve from it.

### 6.4 Independent app releases (future)

Apps are built in-tree against one Fuchsia revision, so an app from a
later build runs on any image of the same revision. Each catalogue entry
carries a `system` range (the releases it runs on); a Fuchsia upgrade
(third_party_patches recipe) starts a new range. The catalogue may list
several versions of an app and the store installs the newest whose range
contains the running release. Day one: one version per app, built with the
image.

### 6.5 Channels (P8, not built)

A channel is a repository path (`/alpha/`, later `/beta/`, `/stable/`)
with its own catalogue and `update`, signed by the same root. Switching
channel changes the repository mirror, which needs
`fuchsia.pkg.RepositoryManager` (privileged; Settings only). Day one: one
channel, `alpha`, fixed in the image.

## 7. Performance and observability

- Boot: one file read and one FIDL call before cache packages resolve.
  P0a measures the delay to the first app launch after login.
- Updates fetch only changed blobs (content addressing). The store's
  Inspect reports bytes fetched per update, the installed set, the last
  catalogue refresh, the update state, and `set_upgradable_urls` latency
  at boot.
- No polling: the refresh timer is armed (P6).

## 8. Threat model

- **Repository or CDN compromise without keys**: TUF refuses unsigned or
  stale metadata and mismatched blobs; rollback to old metadata is refused
  (version numbers); a freeze is bounded by the timestamp expiry.
- **Key compromise**: §6.2; mitigated by an offline backup and rotation.
- **Privilege**: `PackageCache`, `PackageResolver`, `Installer` and
  `statecontrol.Admin` are routed to `camellia_store` alone. The shell and
  Settings get `camellia.apps` (P3); the privileged half (install,
  uninstall, apply update) goes to the Store app, Settings and the
  notification action, never to `#elements`.
- **One account learning another's apps**: the union is visible only to
  the store; each account sees its own list.

## 9. The spike's questions

Answered by reading the code (§2), to be confirmed on device:
- ~~Q1 repository naming~~: cache packages built with
  `repository = "camelliadesktop.org"`; base stays `fuchsia.com`.
- ~~What pins an installed package against GC~~: the upgradable map.
- ~~Can the session be offered `PackageCache`~~: yes, by assembly flag.

P0a (apps):
1. With `enable_upgradable_packages` and the cache set in `//local`, does
   `SetUpgradableUrls` from a static session child work, and does the boot
   wait behave as §2 says (cache waits, base does not)?
2. Does the rewrite rule from `ffx target repository register --alias
   camelliadesktop.org` apply to a URL the upgradable map has *not* got,
   and does the map match the original (unrewritten) host?
3. Route `fuchsia.pkg.PackageResolver` to the store (a `//local` core shard
   plus a blessed `session_manager.cml` offer, as U0 did for `Volumes`).
   Does a pinned resolve fetch the exact hash?
4. The staging alias (§3.3): rewrite rule or second repository config?
   Does a resolve through it fetch the blobs, and does the following
   `SetUpgradableUrls` find them?
5. Does an upgraded cache package launch through `element_manager` and the
   app host unchanged? After a reboot, offline?
6. GC: after an update and `fuchsia.space.Manager.Gc`, are the old
   version's blobs gone and the pinned ones kept? After uninstall and a
   reboot?
7. Does a v2 publish fetch only changed blobs (bytes from Inspect)?

P0b (the image):
8. `update_checker: product_provided` and our `tuf_config_paths` in
   `//local`: does `Installer.StartUpdate` with `Detach` stage an update
   from our repository on FEMU and wait, and does `PerformReboot` boot the
   new slot and commit it?
9. On the NUC, H0c (install to disk) comes first; the live stick cannot
   take an update.
10. How does the store learn the running release (build info) to compare
    with the catalogue?

## 10. Hand proof (acceptance)

On FEMU, eng, first against `fx serve` (with the alias), then once against
R2:

1. Boot an image whose apps are cache packages under `camelliadesktop.org`;
   they launch as before.
2. Install an app that is not in the image; it launches.
3. Publish v2 of an installed app (one change); the store fetches only the
   changed blobs; the next launch is v2.
4. Reboot with the network off: v2 still launches.
5. OTA to an image carrying a newer copy of an app pinned at an older
   version: the image's copy wins (§3.4).
6. Uninstall, reboot, GC: the blobs are gone (blob count from Inspect).
7. A tampered blob or catalogue in the repository is refused.
8. OTA: publish image v2; it downloads in the background; "Restart to
   update" appears; nothing reboots until it is clicked; after the click v2
   runs and is committed.

## 11. Implementation plan for the spike

Each step builds and leaves the desktop working:

1. **The store at boot.** `camellia_store` (session subpackage, eager):
   reads `/data/installed.ron` (empty if absent) and calls
   `SetUpgradableUrls`; Inspect `installed`, `set_latency_ms`. In the same
   change, `//local` turns on `enable_upgradable_packages`, since without a
   caller every non-base resolve blocks. `fx test` packages are non-base,
   so `run_all.py` must still pass.
2. **Cache packages.** Split `base_packages.gni`; the cache apps get
   `repository = "camelliadesktop.org"`; move their URLs; register the dev
   repository with the alias. Goldens unchanged.
3. **Install and update by hand.** The `PackageResolver` route; a
   `store-ctl` (`install <pinned-url>`, `update <name> <hash>`,
   `uninstall <name>`, `list`) ahead of P3's FIDL. Proof steps 2-7.
4. **The image.** Our keys and `tuf_config_paths`, `product_provided`, the
   store's `StartUpdate` + `Detach`, a notification, reboot on click.
   Proof step 8.

### 11.1 Step 1 results (2026-11-21)

- `camellia_store` (session subpackage, eager) reads `/data/installed.ron`,
  plans the set (`installed.rs`, unit-tested: missing or corrupt file is an
  empty set, unpinned, foreign-repository, duplicate and unused entries
  are left out), and calls `SetUpgradableUrls`. Inspect `root/boot`:
  `set_upgradable_urls` (`ok` / `partial` / `refused` / `not_offered` /
  `error`), `set_latency_ms`, `installed_file_corrupt`, `rejected`,
  `pinned/<i>`.
- `//local` sets `platform.software_delivery.enable_upgradable_packages`
  in `camellia_standalone` and `camellia_live`.
- First boot: the route resolved but the security policy refused it
  (§2); the store logged `not_offered`, as designed, and nothing visible
  broke because every Camellia package is still base. With the eng policy
  patch: `set_upgradable_urls = ok`, `set_latency_ms = 2` on FEMU.

### 11.2 Step 2 results (2026-11-21)

- `base_packages.gni` splits into `camellia_base_packages` and
  `camellia_cache_packages`; `//local` passes the second as
  `cache_packages` for the standalone and live images.
- The eight applications (Files, Text Editor, Play, Gallery, Hello,
  Windows, Counter, the open-dialog example) set
  `repository = "camelliadesktop.org"`; the image's cache index names
  them so. Every URL naming them moved: `apps.ron`, `element_manager`'s
  `#files_app` mapping, the golden harness and scenarios, the READMEs.
- The store pins the image's versions (§3.4): Inspect `image_packages =
  57` (the platform's cache packages included, not pinned),
  `pinned_from_image = 8`, `set_latency_ms = 3`.
- Correction found after the commit: the session's resolver does not read
  the pins (§2), so the suite's launches went through pkg-resolver's
  image-cache fallback (no repository serves `camelliadesktop.org`). The
  pins protect from GC; steering launches waits on §4.5.

### 11.3 Pin-aware launches (2026-11-21)

- §4.5 built. Full suite GREEN (50/50 packages, 76 scenarios). pkg-cache's
  Inspect (`fuchsia.pkg.PackageResolver-full/recent`) records the app
  launches with `authority = upgradable`, so they run the pinned version;
  the store's `resolver_connections` counts them (1 after a hand launch,
  `resolver_forward_failures = 0`).
- This supersedes §11.2's correction: launches no longer depend on
  pkg-resolver's image-cache fallback.

### 11.4 Step 3: install, update, uninstall by hand (2026-11-21)

Built: `camellia.apps.Installer` (`Install`, `Uninstall`, `List`; served by
the store, routed to `store-ctl` only), the store's install path (fetch
under `STAGING`, persist `installed.ron` atomically, pin) and `store-ctl`
(`camellia_store_ctl/README.md`).

The test repository, standing in for R2 (own keys, its own server, so
`fx serve` is untouched):

```sh
R=<dir>; ffx repository create $R
# v2 of an image app: change it, build its package, publish, revert, rebuild
ffx repository publish --trusted-keys $R/keys --package <package_manifest.json> $R
ffx repository server start --address "[::]:8084" --repository camellia-test \
    --repo-path $R --trusted-root $R/repository/1.root.json \
    --alias camelliadesktop.org --alias staging.camelliadesktop.org
# after a device restart: ffx target repository register -r camellia-test \
#     --alias camelliadesktop.org --alias staging.camelliadesktop.org
```

Hand proof on FEMU (§10):

| # | Check | Result |
|---|---|---|
| 2 | Install an app not in the image (`spinning-square-rs`) | Fetched under the staging name in 82 ms, only 2 blobs (the rest were on disk from other packages); its launch resolves with `authority = upgradable`. It then cannot draw: Carnelian needs `fuchsia.ui.composition.FlatlandFactory`, which Camellia's app collections do not offer (app compatibility, not delivery) |
| 3 | Update an image app (Counter v1 -> v2, title changed) | The repository server served exactly the 2 blobs v2 does not share with v1 (`meta.far` and the binary: 5.7 of 17.3 MB); the next launch shows "Camellia Counter v2" |
| 4 | Reboot with Camellia's repository unreachable | The store pins 8 (7 image + Counter v2 from `installed.ron`); Counter launches as v2 |
| 6 | Uninstall, reboot, GC | `spinning-square-rs` left out of the pins; `pkgctl gc` deleted exactly 2 blobs (1623 -> 1621); Counter v1 (image) and v2 (pinned) kept |
| 7 | A tampered blob in the repository | Refused while writing: fxblob `IO_DATA_INTEGRITY`; `Install` returns `FETCH_FAILED`, nothing pinned |
| 5 | An OTA bringing a newer image copy than the pin | Not yet: needs P1's versions (§3.4) and P0b's OTA |
| 8 | System update | P0b |

Notes: an emulator restart wipes `/data` (accounts, `installed.ron`); use
`ffx target reboot` to test persistence. `ffx component explore` needs
`ffx component resolve` first for a never-started `*_ctl` namespace.

### 11.5 Step 4 (P0b): the updatable image (2026-11-21)

Built:
- `//local` sets `software_delivery.update_checker = "product_provided"`:
  `null-update-checker` replaces the stock checker, and the system-update
  realm (`system-updater`, `system-update-committer`) stays.
- The store (`system_update.rs`): `Installer.StartSystemUpdate(url)`
  starts `fuchsia.update.installer.Installer.StartUpdate` (initiator
  SERVICE) with a `RebootController` it **detaches at once**, follows the
  `Monitor` to `wait_to_reboot`, then posts a critical, resident
  notification "Restart to update" with **Restart now** / **Later**; Restart
  now (or `RestartForUpdate`, `store-ctl restart`) calls
  `statecontrol.Admin.PerformReboot(SYSTEM_UPDATE)`. Inspect:
  `system_update` (idle / running / waiting_for_restart / failed) and
  `system_update_installer_state`.
- Routes: the installer and `statecontrol.Admin` from the session's parent
  (already offered to it) and `Notifier` from the daemon, to the store.
  Neither platform protocol is policy-restricted.

Proof on FEMU (§10 #8), image v2 to v3 (one WM log line, so the WM's merkle
root tells them apart; `run_all.py --only build`):

| Step | Result |
|---|---|
| `store-ctl system-update fuchsia-pkg://fuchsia.com/update?hash=<v3>` | `prepare` ... `wait_to_reboot` in about 15 s (only changed blobs) |
| Wait a minute | Still on v2 (build check: device `a43fd755`, build `e744f476`): the reboot is held |
| The notification | `notify-ctl active`: `[critical] Camellia: Restart to update ... actions: restart=Restart now, later=Later` |
| Press Restart now (`notify-ctl invoke 1 restart`) | The device reboots into v3 (build check GREEN); `system-update-committer`: "Committed system." |

Findings:
- **FEMU OTA needs a UEFI boot.** The default FEMU boot has no partitioned
  disk, so the paver fails `stage` (`DataSink.WriteFirmware ... BAD_STATE`;
  the store reported `fail_stage`). `ffx emu start --uefi --vbmeta-key
  third_party/android/platform/external/avb/test/data/testkey_atx_psk.pem
  --vbmeta-key-metadata .../atx_metadata.bin` boots from a full disk and
  updates. The target then has a generated name (`fuchsia-5254-...`), and
  `ffx target screenshot` hangs, so goldens stay on the default boot.
- QEMU reports the reboot as `Cold`, not `SystemUpdate`; the reason is not
  carried across in the emulator (not checked on hardware).
- **The update package names its contents `fuchsia.com`**, the platform's
  base naming (§2). The proof fetched them from `fx serve`, which answers
  for `fuchsia.com`. A release device must map `fuchsia.com` to Camellia's
  repository too: a repository config with that name and our mirror and
  keys, or a static rewrite rule. Part of the release configuration below.
- The update URL is given by hand; the catalogue names it (P2) and an armed
  timer checks it (P6).

Release configuration (what a `userdebug` release image needs, beyond this
eng spike; §4.4):
1. Camellia's root keys and repository configs in the image:
   `camelliadesktop.org`, `staging.camelliadesktop.org` and `fuchsia.com`,
   all with mirror `https://pkg.camelliadesktop.org/alpha/` and our root.
   `software_delivery.tuf_config_paths` is a list, which developer overrides
   cannot carry (§2), so this needs a Camellia product config (or a small
   assembly fix to `developer_provided_files`).
2. `PackageCache` for the store as a product policy, not the eng patch.
3. No `with_synthetic_device_support`; no devhost keys.

Keys (the operator's choice: `age`, on the build machine). `age` is not
installed here (`pacman -S age`); the procedure, for P0c's release script:

```sh
ffx repository create --keys /tmp/camellia-keys <repo>   # root, targets, snapshot, timestamp
tar -C /tmp -c camellia-keys | age -p > ~/secure/camellia-repo-keys.tar.age
shred -u /tmp/camellia-keys/*; rmdir /tmp/camellia-keys
# copy camellia-repo-keys.tar.age to two offline places (USB, password manager)
# to publish: age -d ~/secure/camellia-repo-keys.tar.age | tar -x -C /dev/shm
```

## 12. Open items

- R2 bucket and domain: `pkg.camelliadesktop.org/alpha/` assumed.
- App compatibility: Carnelian apps need `FlatlandFactory` in the app
  collections (found installing `spinning-square-rs`); a P7 question.
- The update notification's wording, and whether Settings > About also
  offers "Check now".
