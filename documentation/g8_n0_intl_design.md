# G8 + Epic N -- Language, region, time zone and translations

Status: **done** (the close-outs are §18-§27); designed 2026-12-21, revised
three times the same day after review and simplification (§2 records every operator decision; §17 the reviews and
what became of each finding). Roadmap: [ROADMAP_WM.md](../ROADMAP_WM.md) G8
(the setting) and [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic N
(every app follows it), plus A12b (the keyboard indicator) and the clock
applet's formats (A20a's follow-up). This document is the N0 deliverable's
design half; the N0 spike (§11) verifies the facts marked **[N0]** and its
findings land here as a close-out.

## 0. Facts (verified in source, 2026-12-21)

1. **The platform already has the whole read path.** `setui_service`
   serves `fuchsia.settings.Intl` (`sdk/fidl/fuchsia.settings/intl.fidl`):
   `Watch` / `Set` of a table of `locales` (at most 10
   `fuchsia.intl.LocaleId`), `temperature_unit`, `time_zone_id` and
   `hour_cycle`. An absent field in `Set` means "no change". setui
   validates zones against ICU's list and locales with ICU's
   `for_language_tag` (`src/settings/intl/src/intl_controller.rs:161-190`),
   persists to its own `/data`, and **defaults to `en-US-x-fxdef`, `UTC`,
   Celsius and `hour_cycle: H12`** (`intl_controller.rs:41-48`).
   `HourCycle::Unknown` is a storable value (`types.rs:101-126`). It is
   **one value for the machine**. `Intl` is already in Camellia's setui
   interface list (`session/config/setui_interfaces.json`, F5), and
   `session_manager` already offers `fuchsia.settings.Intl` into the
   session (`session_manager.cml:193`). Nothing in Camellia uses it yet.
2. **`intl_services` turns setui's value into the profile everyone reads.**
   `core/intl` uses `fuchsia.settings.Intl` and serves
   `fuchsia.intl.PropertyProvider` (`GetProfile`, `OnChange`) and, with
   Camellia's `intl-timezones.patch`, `fuchsia.intl.TimeZones`.
   `GetUnicodeExtensionsForDenormalization`
   (`src/lib/intl/intl_property_provider_impl/intl_property_provider_impl.cc:61-92`)
   builds `-u-ca`, `-u-tz` and, for setui's `H12`/`H23` (not `Unknown`),
   `-u-hc`; `LocaleIdToIcuLocale` (`locale_util.cc:88-101`) applies that map
   **after** the stored tag, so those three keywords in a stored tag are
   **overwritten**. `ExpandLocaleId` (`locale_util.cc:116-195`) then fills
   `-u-fw`, `-u-hc`, `-u-ms`, `-u-nu` from CLDR only where absent. So a
   profile locale reads like
   `el-GR-u-ca-gregory-fw-mon-hc-h23-ms-metric-nu-latn-tz-grath`, and a
   `-u-rg` written into setui's tag survives into it.
3. **`PropertyProvider` is routed** to the WM (passed through, not used),
   the panel (offered on to `#clock` only, `camellia_panel.cml:209-213`),
   the clock applet and the user layer's `#elements` / `#files_app`
   (`camellia_user_session.cml:287`). WebEngine reads it itself, so the
   browser's `Accept-Language` follows with no work. Not routed to the
   other panel applets, `#applets`, `#settings`, `#store`, `#monitor`,
   `#about`, `#greeter`, the file chooser or the system services.
4. **Apps ask POSIX, not Fuchsia.**
   - The template (`pop-os/cosmic-app-template`, `src/main.rs`) calls
     `i18n_embed::DesktopLanguageRequester::requested_languages()`, which in
     the vendored `i18n-embed` 0.16 is exactly `sys_locale::get_locales()`
     (`requester.rs:288`). Fuchsia is `target_family = "unix"`, so
     `sys-locale` 0.3.2 takes `unix.rs`: `LANGUAGE`, `LC_ALL`,
     `LC_MESSAGES`, `LANG`. All unset, so every app falls back to `en`.
   - cosmic-files' date formatting reads **`LC_TIME`, `LC_ALL`, `LANG`**
     straight from the environment (`localize.rs`, `LOCALE`).
   - libcosmic's iced builds its `FontSystem` with `new_with_fonts`, whose
     locale is `sys-locale`'s; it drives cosmic-text's Han-unification
     fallback (`camellia_fonts/src/companions.rs:124`).
   - jiff (libcosmic's calendar widget, cosmic-files) finds the system zone
     from `TZ` then `/etc/localtime`, caches it for 5 minutes, and finds
     the tz database from `TZDIR` then `/usr/share/zoneinfo`
     (`jiff/src/tz/system/`, `tz/db/zoneinfo/enabled.rs:44`). On Fuchsia
     jiff has **no database**: its bundled one (`jiff-tzdb-platform`) is
     compiled only for Windows and wasm. So every app shows UTC.
5. **The platform ships a TZif database.** `zoneinfo-provider`
   (`src/intl/tzdata_provider/meta/zoneinfo_provider.cml`) exposes the
   directory `tzdata-zoneinfo`; assembly includes it with
   `platform.intl.include_zoneinfo_files: true`
   (`assembly/.../subsystems/intl.rs:71`). Its core shard declares the
   child only; nothing offers the directory to `session_manager`.
6. **Translations exist upstream.** libcosmic (75 locales), cosmic-files and
   cosmic-edit (76 each) ship Fluent catalogues, Greek included. Files and
   the Text Editor already compile all of theirs in (`rust-embed` with the
   tree's `debug-embed`, `//third_party/rust_crates/Cargo.toml:278`).
   libcosmic compiles only `en`: our fork replaced `RustEmbed` with an
   `include_bytes!` before `debug-embed` was on
   (`forks/libcosmic/src/localize.rs`, A8 phase 5). `fl!` checks message ids
   and arguments against the fallback catalogue **at compile time**.
7. **ICU4X 2.3 with compiled data** (`icu_datetime`, `icu_decimal`,
   `icu_calendar`, `icu_time`, `icu_plurals`, `icu_list`,
   `icu_experimental`) is vendored; cosmic-files already formats with it.
   `icu_time` carries the IANA zone list in its compiled data.
8. **Time.** workbench sets timekeeper's `first_sampling_delay_sec: 86400`
   (`products/workbench/BUILD.bazel:164`): no network sample for the first
   day of uptime. The field and `back_off_time_between_pull_samples_sec`
   are assembly settings (`assembly/.../subsystems/timekeeper.rs:97-115`).
   `fuchsia.time.external.Adjust` is served only when
   `fuchsia.time.config.WritableUTCTime` is set
   (`timekeeper/config.shard.cml:12`) and is security-sensitive.
9. **Keyboard labels disagree with A12 §3.1.** 23 of 25 are the layout's
   country code; Greek is `EL` and Slovenian `SL` (language codes)
   (`layout_names.rs`, `layout_data/generated.rs`).
10. **Other English in the WM and lifecycles.** The WM opens privileged
    windows with hard-coded titles (`privileged.rs:96,114,136,159`), but
    only as placeholders (`privileged.rs:235`, the tile's initial title):
    Settings, the Store, the Monitor and About set their own titles through
    `WindowSelf.SetTitle` as they start. The WM has no other user-visible
    text. Among the services, only `camellia_store` makes text ("Restart to
    update", "Some apps did not close", `system_update.rs:276-281`, and the
    low-space warning): `camellia_accounts` returns `AccountError` codes
    whose words come from `camellia_session_client::error_text` (rendered
    in the greeter and Settings), and `camellia_notifications` stores and
    forwards callers' strings. The greeter shows no clock.
    `camellia_file_chooser` is a static child of the user layer
    (`camellia_user_session.cml:44`). The WM relaunches the shell fleet on
    an account change (`dispatch.rs:1005-1014`) but never the greeter.
11. **app.ron** already has `languages: ["en"]` and one `name` / `summary`.

## 1. Goals and non-goals

### Goals

- **One language, formats and time-zone setting** that every component
  follows: Camellia's shell and apps, ported libcosmic apps, the browser,
  the system services' own text.
- **Ported libcosmic apps need no i18n changes.** A template-shaped app's
  `i18n.rs`, `i18n/<lang>/*.ftl` and `DesktopLanguageRequester` work
  unchanged, and its dates follow the user's zone and formats.
- **Per user** (U6): each account has its own languages and formats; the
  time zone and the login screen's language are the machine's.
- **Fuchsia-native source of truth**: `fuchsia.settings.Intl` /
  `fuchsia.intl.PropertyProvider`, so non-Camellia components (WebEngine,
  anything upstream) agree with Camellia.
- Ship **English and ten European languages** (§7.3) for Camellia's own strings; offer **every
  language libcosmic has**, with missing strings in English.
- Settings: **Date & Time** and **Region & Language** pages.
- Correct UTC: network time on.
- The clock applet formats by locale; the keyboard indicator gets one
  consistent label rule and a layout list.

### Non-goals

- **Live relabelling of running apps.** A language change
  applies to the shell fleet at once (relaunched) and to apps at their next
  launch (operator decision, the macOS model).
- **A first-boot setup step.** The login screen starts in `en-US` and UTC
  until an admin sets the login language and time zone in Settings. A real
  setup wizard belongs with the appliance image and real devices (H0d,
  P0d).
- **Manual date and time** (`Adjust`): deferred (§4.4).
- **Separate first-day-of-week and temperature choices**: the first
  language decides both.
- **The `en-XA` pseudo-locale** (deferred until translation happens at
  scale).
- **RTL layout mirroring.** Arabic, Hebrew and Persian are offered marked
  *preview*: text shapes right to left, layouts stay left to right.
- **CJK input** (A12's deferred IME layer). CJK *display* is in scope.
- **Per-app language overrides**; a language menu on the login screen.
- **Automatic time zone from location** (later).
- **Language-specific goldens.** Goldens stay pinned to `en-US`.
- Adding a language never adds a keyboard layout.

## 2. Decisions (operator, 2026-12-21)

| # | Decision |
|---|---|
| 1 | Languages and formats are **per user**; written through to setui. |
| 2 | Language and formats changes apply **at relaunch**; the shell fleet relaunches at once, apps at their next launch. |
| 3 | Ship **English and ten European languages** (§7.3; first decided as English and Greek); ask for contributions for the rest. Claude drafts, the operator reviews Greek. |
| 4 | Offer **every libcosmic language**; RTL as *preview*; English fallback. |
| 5 | ~~Language separate from Formats~~ -- superseded by 20 after N0 (§18.1). |
| 6 | **Manual time zone + network time**; automatic zone later; manual time deferred. |
| 7 | "Time & Language" in Settings. **No first-boot step** (second revision). |
| 8 | The clock applet's formats come from the locale. |
| 9 | Keyboard indicator: **the layout's code** (`GR`, `SI`), uppercase, small font; a click opens the layout list. |
| 10 | App names localised in `app.ron` and the catalogue. |
| 11 | System-made text is translated. |
| 12 | Goldens stay `en-US`; a host-stage catalogue check instead. |
| 13 | **Only a language change relaunches the shell.** Time zone and 24-hour clock apply live in Camellia's own components; Camellia code formats through `camellia_l10n` (live), ported apps use their start-up environment. |
| 14 | **The greeter's language is fixed when it starts**: the login language (it starts at boot, logged out). The lock screen therefore shows the login language, not the locked user's; a change applies at the greeter's next start. (Second revision; replaces "the locked user's language".) |
| 15 | **The login screen's language is a machine setting**, set by an admin on Region & Language. |
| 16 | **No first-day-of-week or temperature settings**; the first language decides. |
| 17 | **The file chooser keeps its language until next login**; no idle exit. |
| 18 | **No notification** after a language change; the Region & Language banner says it. |
| 19 | **No `en-XA` pseudo-locale.** |
| 20 | **Formats follow the first language** (N0, §18.3): no Formats row; the language list offers regional variants where CLDR has data (English UK, Ireland, Europe, ...), and 24-hour time stays its own switch. |

## 3. Architecture

```
          Settings app (Date & Time, Region & Language)        settings-ctl
                        │ camellia.settings ConfigManager
                        ▼ (U6 layers; time_zone, login_language: admin keys)
camellia_settings ── effective intl ── serialized reconciler ── fuchsia.settings.Intl.Set ──▶ setui (core)
                                                                                              │
                                                            core/intl (intl_services) ◀───────┘
                                                                  │ fuchsia.intl.PropertyProvider
        ┌──────────────────────────┬──────────────────────────────┼──────────────────────────┐
        ▼                          ▼                              ▼                          ▼
  WM: IntlGate (§5.3)     every libcosmic process (apps,  Camellia components:           WebEngine
  relaunches the shell    shell, greeter):                camellia_l10n (live zone and   (reads it
  on a language change   camellia_posix_locale before    hour cycle; live language in   itself)
  (and gates the greeter  main -> LANGUAGE, LANG, LC_*,   camellia_store only)
  at boot)
                          TZ, TZDIR (start-up snapshot)
```

Three rules hold it together:

1. **One writer.** `camellia_settings` is the only component offered
   `fuchsia.settings.Intl`, and one serialized task in it does every `Set`.
2. **One read source.** Everything else reads `PropertyProvider` (or the
   environment derived from it at process start). No component reads
   `camellia.settings` for its language.
3. **A process's language is fixed when it starts; Camellia code formats
   time live.** The profile is translated once, before `main`, into the
   environment a Linux app expects (§6); that fixes the language of every
   app, shell surface and the greeter. Camellia's own code never formats
   dates and times from that environment; it uses `camellia_l10n` (§7-§8).
   Only `camellia_store`, the one service that makes text, switches
   language live.

## 4. The setting (G8a)

### 4.1 Configuration

A new `intl` section in `camellia_settings/data/defaults.ron`. Every scalar
is a string (the "setting the Settings app edits is a string" rule);
`languages` is a list, like `input.layouts`:

```ron
intl: (
    // G8: interface languages, BCP-47, most preferred first; at most 10
    // (setui's limit). Empty = the login language. The first also sets
    // the formats: date order, first day of week, units, number grouping
    // (`en-GB` formats as the UK does).
    languages: [],
    // "auto" (from the first language), "h23", "h12".
    hour_cycle: "auto",
    // Admin keys (§4.2): the device's zone, and the login screen's language
    // (also every account's until it chooses its own).
    time_zone: "UTC",
    login_language: "en-US",
),
```

**Formats follow the first language** (decision 20). N0 found that ICU4X
takes date patterns and the default hour cycle from the language's data and
`-u-rg` changes only the first day of week (§18.1), so there is no separate
Formats setting: `en-GB` formats as the UK does, `el-GR` as Greece does.
The language list offers the regional variants CLDR has data for (§9), and
the 24-hour switch overrides the clock for any language.

### 4.2 Layers and privilege

- `languages`, `hour_cycle`: **per user** (U6: `defaults < machine <
  user`).
- `time_zone` and `login_language`: **admin keys** -- machine layer only,
  an admin to change them (`SetError.NOT_ADMIN`), read-only rows for
  others. `machine_keys.rs`'s `DISPLAY_KEYS` becomes `ADMIN_KEYS` (the
  display's keys plus these two); the `schema.rs` test that every such key
  is a Settings row follows. With no account yet, the operator's tools
  write them (the machine layer, as today).
- **Effective languages:** the user's `languages` if set, else
  `login_language`. Logged out: `login_language`. So an account starts in
  the login screen's language without copying anything.
- **Locked:** the locked user's values stay in the profile (nothing is
  rewritten at lock); the greeter shows its own start-up language (§5.4).

### 4.3 Write-through to setui

A pure function in `camellia_settings` (`intl.rs`), unit-tested:

```rust
fn effective_intl(layers: &Layers, session: SessionView) -> fsettings::IntlSettings
```

- `locales`: each effective language, canonicalised, with no keywords
  (setui's `hour_cycle` field carries the hour cycle, §0.2).
- `hour_cycle`: **always written**: `H23`, `H12`, or `Unknown` for "auto",
  which makes `intl_services` leave `hc` out so CLDR fills it from the
  first language. (setui's default is `H12`; never writing the field would
  force 12-hour time on every fresh device.) **[N0: `Unknown` clears a
  stored `H12` in the profile]**
- `time_zone_id`: the machine's `time_zone`.
- `temperature_unit`: always written, from the first language's region
  (likely subtags for a bare language: `el` is Greece): Fahrenheit
  for CLDR's Fahrenheit regions (US, BS, BZ, KY, PW, LR, FM, MH), else
  Celsius (a table in `intl.rs`; setui's default is Celsius).

**Validation is synchronous**, before the layer is committed: each tag
parses as BCP-47, is at most 128 bytes after canonicalisation, ASCII; a zone
is in **ICU4X's compiled IANA list** (`icu_time`, §0.7) -- no directory is
routed to `camellia_settings`. ICU4X's list can lag the system's database by
a release, so a brand-new zone would be refused until Camellia updates
ICU4X; that is rare and has an obvious workaround (a neighbouring city).
Date & Time's picker lists the **same** ICU4X list, so it never offers a
zone the check would refuse (§9); N0 confirms setui accepts its names
(§11). A bad value is `SetError.INVALID` and changes nothing.

**One serialized reconciler** owns setui: a task in a named
`fuchsia_async::Scope` (DEBT14) that waits on a generation counter and, on
each wake, computes `effective_intl` from the *current* state and `Set`s it
if it differs from setui's last `Watch` value (a no-op `Set` would publish
`OnChange` to every listener). It reconnects with backoff (OSS1/OSS3) and
retries the latest value, never a stale one, so a quick edit followed by an
account switch can never write the earlier account's languages. It is
woken on **startup** (so a power loss while a Greek user was logged in does
not leave the next boot in Greek: setui's `/data` survived, and
`camellia_settings` restores the machine values; §5.4 for the greeter's
start), `ConfigManager.Set` / `Reset`, and every account switch (login,
logout).

### 4.4 Time (G8c)

- **Network time:** `//local` overrides timekeeper's
  `first_sampling_delay_sec` and `back_off_time_between_pull_samples_sec`
  (assembly settings, §0.8), so the first sample comes within a minute of
  connectivity; `use_connectivity` is not needed (§20).
  Blessed with `third_party_patches/local-BUILD.gn` and added to P0d's
  release-config checklist.
- **Manual date and time: deferred.** `Adjust` needs `WritableUTCTime`,
  another core route, and a clock a user can move can break TUF metadata
  expiry (the store, pkg-resolver) and TLS (WebEngine). Revisit for
  offline devices. Date & Time shows the line "Set automatically from the
  network" and no sync status: the UTC clock's `ZX_CLOCK_STARTED` is set
  by the RTC as well as by a network sample, so it cannot tell them apart,
  and an honest status is not worth its cost now.

### 4.5 settings-ctl

`settings-ctl intl show|set-languages el,en-US|set-time-zone Europe/Athens|set-login-language el|set-hour-cycle
auto|h23|h12`, through `ConfigManager` (scenarios use it; §14).

## 5. Applying a change

| Change | Ported apps | Shell fleet | Greeter | `camellia_store` | File chooser, Settings app |
|---|---|---|---|---|---|
| Language | next launch | relaunched (§5.3) | next start (§5.4) | live | next login / when reopened |
| Time zone, hour cycle | next launch | live (§5.2) | -- (no times shown) | live | next login / live previews |
| Login language | -- | -- | next start (reboot) | -- | -- |

### 5.1 Apps: at next launch

An app reads its language and zone once, at process start (§6). Nothing is
restarted for the user and no notification is posted: after a language
change, Region & Language shows a banner, "Apps use the new
language when they next start". The Settings app that made the change and
the file chooser keep their language until reopened (Settings) or the next
login (the chooser, a static child of the user layer).

### 5.2 Live in Camellia's components

The clock applet, the notifications applet (toast and history times),
Settings' previews and `camellia_store`'s text format through
`camellia_l10n`, which watches `PropertyProvider` (§7.1). A zone or
hour-cycle change reaches them on `OnChange` with no relaunch and no
flicker.

### 5.3 The shell fleet: relaunched by `IntlGate`

The WM uses `PropertyProvider` itself (a new optional `use`) and keeps a
pure `IntlGate` in `src/layout/` (unit-tested). Its key is the **profile's
interface languages** -- nothing else:

- **Seeded before the first shell launch** from one `GetProfile`, so an H7
  WM restart launches the fleet once.
- **Account change** (U4 already relaunches): the expected key comes from
  `camellia.settings.Config`'s `intl` section for the new account's epoch.
  If the *current* profile already matches (same language for both
  accounts: setui sends no `OnChange`), relaunch at once; else on the
  matching `OnChange`, or after 2 s. Both branches logged.
- **Otherwise**, a profile whose key differs from the running fleet's
  relaunches it once. Zone-only and hour-cycle-only changes never do.

### 5.4 The greeter: fixed at its start

The greeter is a libcosmic process like any other: its language is the
profile's when it starts (§6). The WM starts it at boot, logged out, after
`camellia_settings`' startup reconcile has put the machine values in
setui -- so it starts in the **login language** and keeps it. Nothing
relaunches it for a language change (the WM never relaunches it on an
account change, §0.10), so the lock screen shows the login language too,
which also keeps a user's choice of language off the lock screen (as
`MachineTheme` keeps their look off it). An admin's change of the login
language applies at the next boot. If the greeter crashes while a user is
logged in, its relaunch starts in that user's language until the next boot
-- harmless, and documented rather than engineered around.

The ordering at boot -- the greeter starts after the startup reconcile -- is
the one requirement, and it needs no new signal: the WM launches the
greeter **through `IntlGate`** (§5.3). Logged out, the expected key is the
machine layer's from `camellia.settings.Config`; the WM launches the
greeter once the profile matches it, or after 2 s, behind the curtain's
opaque fill. After a power loss with a Greek user logged in, that is the
moment `camellia_settings` has written the login language back.

### 5.5 The WM and `camellia_store`

The WM has no user-visible text (§0.10), so it gets no catalogue: it reads
`PropertyProvider` for `IntlGate` only. It gains a catalogue with its first
real text (G4c's "not responding" dialog). `camellia_store`, the one
service that makes text, uses `Catalogue::follow()`, which re-selects
the language on `OnChange`, so a notification is in the current user's
language when it is made.

## 6. Apps: the POSIX locale environment (N1)

### 6.1 Where and how

A new crate `camellia_posix_locale`, a dependency of
`winit_fuchsia_runtime` (and `iced_fuchsia`), so every libcosmic app links
it with no change of its own. It is
built for Fuchsia only and registers a constructor in `.init_array`
(`#[used] #[unsafe(link_section = ".init_array")]`), referenced from the
runtime's `bootstrap` so the linker keeps it. It runs **before `main`,
single-threaded**, so setting the environment is sound (`set_var` is
`unsafe` in edition 2024 because of threads, and there are none yet).
Fuchsia's libc sets up fdio's namespace in pre-init
(`sdk/lib/c/startup/processargs-preinit.cc`), before constructors, so
`/svc` is reachable. **[N0: in `--balanced` builds, under
`--gc-sections`]**

The constructor:

1. Connects to `PropertyProvider` with a synchronous proxy and calls
   `GetProfile` with a **250 ms deadline** -- never infinite, so a realm
   without `core/intl` (a hermetic test) starts at once.
2. Sets, from the profile:

   | variable | value | read by |
   |---|---|---|
   | `LANGUAGE` | the languages with every extension (`-u-*`, `-x-*`) removed, `:`-separated (`el:en-US`) | sys-locale → i18n-embed, cosmic-text's locale |
   | `LANG`, `LC_MESSAGES` | the first of those (`el-GR`) | sys-locale fallbacks, ports |
   | `LC_TIME`, `LC_NUMERIC`, `LC_MONETARY`, `LC_MEASUREMENT` | the first profile locale without `-x-*` (it carries the profile's `-u-fw`, `-u-hc`, `-u-ms`) | cosmic-files' `LOCALE` (ICU4X parses BCP-47 extensions), ports |
   | `TZ` | the IANA zone (`Europe/Athens`) | jiff, anything POSIX |
   | `TZDIR` | `/config/tzdata/zoneinfo/tzif2` (§6.3; the files sit in `tzif2/`, §18 item 2) | jiff's database |

   Values are BCP-47 with `-`, which every consumer in the tree accepts
   (sys-locale, unic-langid, ICU4X, cosmic-files' cleaner). A variable
   already set by the manifest's `program.environ` is left alone, so a test
   can pin a locale. Each value is validated (BCP-47, ≤ 128 bytes, ASCII)
   before `setenv`.
3. Records the outcome (success, or why not) in a `OnceLock`. The logger
   does not exist yet, so the runtime's `bootstrap()` logs it once. On
   failure only `TZDIR` is set and the app runs in English and UTC, as
   today.

**Why not fork `sys-locale` and jiff with Fuchsia backends:** they would
cover the UI language and the zone, but not code that reads `LC_TIME`
itself (cosmic-files does), and each further crate with its own POSIX
lookup would need another fork. One shim covers them all, and the source of
truth stays Fuchsia's -- the translation starnix does for Linux programs.
If N0 finds the pre-main call impossible, the fallback is exactly those two
forks plus a one-line cosmic-files patch.

### 6.2 What a ported app needs

- Its manifest includes `winit_fuchsia_runtime/meta/intl.shard.cml` (uses
  `fuchsia.intl.PropertyProvider` and `tzdata-zoneinfo` at
  `/config/tzdata/zoneinfo`). One line in `LIBCOSMIC_APPS_PLAN.md`'s
  porting checklist.
- Nothing else. Its catalogues are compiled in by `RustEmbed`, as on Linux.

### 6.3 The time-zone database

- `camellia_zoneinfo`, a static session child with no program, exposes the
  platform's prebuilt files (`//prebuilt/third_party/zoneinfo`) as the
  directory `tzdata-zoneinfo`. Why not the platform's provider: §21.
- From the session: to the WM (on to `#shell`, `#settings`, `#store`,
  `#monitor`, `#about`, `#greeter`), the panel's static applets, and the
  user layer (`#elements`, `#files_app`, `#applets`, the file chooser).

The database is updated with the system; apps carry none.

### 6.4 libcosmic's own catalogues

Drop the fork's Fuchsia-only `include_bytes!` and return to upstream's
`#[derive(RustEmbed)] #[folder = "i18n/"]`: all 75 locales, a smaller fork
diff. Size is not measured (operator: negligible against the goal).

### 6.5 Fonts follow the locale

With `LANGUAGE` set before iced starts, cosmic-text's fallback picks the
right Han glyphs for zh-Hans / zh-Hant / ja / ko from the locale
(`camellia_fonts::companions`). N5 measured it and found it wrong for
`zh-Hant`, and for every CJK heading: §27.

## 7. Camellia's own strings (N2, N3)

### 7.1 `camellia_l10n`

One crate for Camellia-authored components, in the template's shape so a
Camellia app reads like a ported one:

- each component has `i18n.toml` and `i18n/<lang>/<crate>.ftl`, embedded
  with `RustEmbed`, and uses `fl!` (compile-time id checks, §0.6);
- `catalogue!()` declares the calling crate's catalogue; its `BUILD.gn`
  lists the `.ftl` files as inputs, which the catalogue check holds it to
  (no GN helper: §22);
- **`Catalogue::follow()`** re-selects the interface language while the
  process runs, **for `camellia_store` only**. It stands on
  `camellia_intl::watch_profile`, which hands out the live profile and
  reconnects with backoff; `format` (§8) takes the live zone and hour cycle
  from the same function;
- **shell surfaces, the greeter and apps** (panel, dock, launcher,
  applets, OSD, Settings, Store, Monitor, About, file chooser) select their
  interface language once at start, like any ported app;
- **`camellia_store`**, the only service whose text a user sees (§0.10;
  N3's inventory confirms), produces it in the current language when it is
  made ("Restart to update", "Storage is almost full"). The WM gets no
  catalogue yet (§5.5).

### 7.2 Application names (P1)

`app.ron` gains optional per-language `name`, `summary` and permission
`reasons` (as built: §24). The library carries the names alone, so
`LibrarySnapshot` stays small:

```ron
name: "Files",
summary: "Browse and organise your files",
translations: {
    "el": (name: "Αρχεία", summary: "Περιηγηθείτε και οργανώστε τα αρχεία σας"),
},
languages: ["en", "el", ...],   // what the app's UI is translated into
```

`camellia_apps::metadata` parses it (absent = English only);
`camellia.settings.Library` and the catalogue carry the map; the dock,
launcher, Store and Settings > Apps choose by the reader's language with the
same order of preference as `fl!`. Ported apps take their names from the upstream
`.desktop` file's `Name[xx]=` / `Comment[xx]=` (a step in the porting
script).

### 7.3 The languages (decided 2026-12-22)

Camellia's own text comes in English and ten more languages, the most spoken
in the European Union after it: **German, French, Italian, Spanish, Polish,
Romanian, Dutch, Greek, Portuguese and Swedish** (`de fr it es pl ro nl el
pt sv`; `tools/check_catalogues.py`'s `LANGUAGES`). libcosmic, Files and the
Text Editor already have all of them. Any other language is still offered:
ported apps use it where they have it, and Camellia's text shows in English.

- `pt` is European Portuguese and also serves Brazil until someone
  contributes `pt-BR`; `es` serves Latin America.
- Claude drafts every catalogue and app.ron. The operator reviews Greek as a
  native reader; the other nine are **drafts no native reader has checked**,
  and corrections are welcome.
- A fix to an upstream catalogue goes to COSMIC's translation project, not
  our forks.
- A new catalogue starts with all eleven; the check reports what is missing
  and does not fail on it.

## 8. Formatting dates, times and numbers (N4)

`camellia_l10n::format` wraps ICU4X with the formats locale fixed at start
and the **live** zone and hour cycle from `camellia_intl` -- never the process
environment's `TZ`, which is a start-up snapshot:

- date-time styles for the clock (§8.1), notification times ("14:23",
  "Yesterday", "Mon 14:23") and Settings previews;
- `icu_decimal` for numbers (sizes in Settings > Apps, the Monitor);
- weekday and month names, and the first day of week, for the calendar.

It is the only formatter in Camellia's code (a review rule, like
`camellia_hanging_get`).

### 8.1 The clock applet

The ten English formats (A20a §1.1) become **six locale-driven styles**,
cycled by right click as before and persisted by index:

| | Style | en-GB / h23 | el-GR / h23 |
|---|---|---|---|
| 1 | weekday, day, month, time (default) | Wednesday 30 September 14:23 | Τετάρτη 30 Σεπτεμβρίου 14:23 |
| 2 | short weekday, day, short month, time | Wed 30 Sept 14:23 | Τετ 30 Σεπ 14:23 |
| 3 | long date | 30 September 2026 | 30 Σεπτεμβρίου 2026 |
| 4 | ISO date and time (locale-independent) | 2026-09-30 14:23 | 2026-09-30 14:23 |
| 5 | weekday and time | Wednesday 14:23 | Τετάρτη 14:23 |
| 6 | time | 14:23 | 14:23 |

The 12-hour variants go: the hour cycle is the profile's (Date & Time), and
a change applies on `OnChange`. A persisted index from the old cycle maps
to the nearest style (`clock.rs` tests pin the mapping). The calendar
popup's month and weekday names come from the locale and its week start
from the first language's region (the profile's `-u-fw`); the popup's "Week starts
on Monday" toggle is removed. The minute tick and zone handling are
unchanged (A20a).

## 9. Settings (G8b)

Two pages under a **Time & Language** heading in the navigation. Admin
rows are read-only, with a one-line reason, for other accounts.

**Date & Time**
- *Time zone* (admin): a searchable list ("Athens -- Europe/Athens --
  UTC+02:00"), zone ids from ICU4X's compiled list (the same list
  `camellia_settings` validates against, §4.3), offsets from jiff over the
  routed zoneinfo database, exemplar cities localised by ICU4X.
- *24-hour time*: Automatic (from the first language) / On / Off.
- *Date and time*: the line "Set automatically from the network" (§4.4).
- A preview: today's date and the time in the current formats.

**Region & Language**
- *Languages*: the ordered list (A12's Layouts editor shape: move up /
  down / remove, at most 10), each row the language's own name and the
  reader's ("Ελληνικά -- Greek"); RTL languages carry a *Preview* tag; an
  *Add language* dropdown over every language libcosmic has, plus the
  regional variants CLDR has data for, which set the formats (English: US,
  UK, Ireland, Australia, Canada, India, Europe `en-150`; Spanish: Spain,
  Latin America, Mexico; Portuguese: Portugal, Brazil; and so on). After a
  change, a banner: apps use it when they next start. Emptying the list
  means "the login language".
- A preview line in the first language's formats: date, time, first day of
  week, number `1 234 567,89`, temperature unit.
- *Login screen language* (admin): one language, shown from the next
  boot; also every account's until it chooses its own.

Display names come from ICU4X's display-names data (`icu_experimental`,
vendored), else a generated table **[N0]**. No row shows a name in a
script the font collection cannot draw (§11, N5).

## 10. Keyboard indicator (A12b)

- **Labels:** the layout's code, uppercase, for all 25: `GR` replaces `EL`,
  `SI` replaces `SL`. Changed in `gen_camellia_layouts.py` and regenerated
  (both generated files), never hand-edited; the A12 §3.1 sentence about
  language codes is corrected.
- **Size:** the panel's caption size, not body text.
- **Click:** opens a popup owned by the panel (it already holds
  `WindowManager`, so A12 §3.5's privilege question does not arise) listing
  the installed layouts in order, full names in the interface language,
  the active one checked. Choosing one calls `WindowManager.SetLayout`,
  which runs the same WM function as `Mod+Shift+Space`'s cycle (one
  persistence path to `keyboard_layout.ron`, one Inspect counter). The
  popup closes on a click elsewhere or Escape (A8).

## 11. N0 -- the spike

Each item ends as a recorded fact in this document:

1. The pre-main constructor reaches `/svc` in a `--balanced` build (it
   survives `--gc-sections`), `GetProfile` answers, and `sys-locale`,
   cosmic-files' `LOCALE` and jiff in `cosmic_gallery_app` read the
   variables (log all three); in a hermetic realm with no
   `PropertyProvider` the app starts without waiting.
2. `tzdata-zoneinfo` routed to an app; jiff resolves `Europe/Athens` with
   `TZDIR`, summer time included.
3. setui keeps `-u-rg` in a stored locale and the profile shows it; ICU's
   expansion honours `-u-rg` for `fw` / `hc` / `ms`; `hour_cycle =
   Unknown` replaces a stored `H12` and the profile's `hc` then follows the
   region.
4. ICU4X formats `en-GB-u-rg-grzzzz` with Greek conventions (else §4.1's
   fallback); `icu_time`'s compiled zone list validates zones, and setui
   accepts its names for `UTC`, `Europe/Athens`, `America/New_York` and
   `Asia/Tokyo` (setui checks against Fuchsia's ICU, so an alias mismatch
   shows here).
5. libcosmic with `RustEmbed`: Greek strings on the About page.
6. The timekeeper overrides take effect from `//local`; whether
   `use_connectivity` is needed.
7. `icu_experimental` display names cover libcosmic's 75 languages, and
   the font collection draws every language's own name (else the picker
   shows the reader's name only for that row).

## 12. Performance

- Per process start: one local FIDL call before `main` (sub-millisecond,
  bounded at 250 ms), a few `setenv`s. Catalogue parsing is i18n-embed's,
  once, for the selected language.
- Nothing per frame. Services and live formatters act only on `OnChange`.
- A language change relaunches the shell fleet once (a login's
  cost); a zone change relaunches nothing.
- The clock keeps one wake-up a minute.

## 13. Security and routing

| Component | Uses | Why |
|---|---|---|
| `camellia_settings` | `fuchsia.settings.Intl` (from the session's parent) | the only writer |
| `camellia_wm` | `fuchsia.intl.PropertyProvider` (optional) | `IntlGate` (the shell fleet and the greeter's boot start) |
| `camellia_panel` | `PropertyProvider`; offers it and `tzdata-zoneinfo` to **every** static applet | applet strings and live formatting |
| `#shell`, `#settings`, `#store`, `#monitor`, `#about`, `#greeter` | `PropertyProvider`, `tzdata-zoneinfo` | via the WM |
| `#elements`, `#files_app`, `#applets`, `camellia_file_chooser` | `PropertyProvider`, `tzdata-zoneinfo` | the user layer |
| `camellia_store` | `PropertyProvider` | its notifications' language (§5.5) |

- Apps never get `fuchsia.settings.Intl`: an app cannot change the
  desktop's language or zone. The greeter gets no write path at all.
- The time zone and the login language need an admin (admin keys); an
  account's languages and formats are its own.
- `Adjust` is not routed (§4.4).
- Locale strings are validated in `camellia_settings` before they reach
  setui, and again by the shim before `setenv`.
- Translations are compiled data; a broken `.ftl` falls back to English at
  load and fails the host check (§14.1).
- **U8:** `camellia_settings` publishes `intl/setui_is_machine` (after a
  logout, setui holds the login language); `intl_per_user` checks it
  (§19).

## 14. Tests

### 14.1 Host and unit

- `camellia_settings::intl`: `effective_intl` -- no keywords in the tags,
  `hour_cycle` always present (`Unknown` for auto), the temperature table,
  user over login language, logged out; validation (bad tag, 129-byte tag,
  unknown zone); the reconciler writes only on difference and always the
  latest generation (an edit then an account switch never writes the first
  account's value); startup reconciles.
- `camellia_posix_locale`: profile → environment (`-u-*` and `-x-*` gone
  from `LANGUAGE`, `-x-*` gone from `LC_TIME`; manifest-set variables
  kept; failure sets only `TZDIR`; deadline honoured).
- WM `IntlGate`: seeded launch is single; at boot, logged out, the greeter
  launches when the profile matches the machine layer or after 2 s (a
  profile left in a user's language by a power loss waits); same-language
  account switch
  relaunches at once; mismatch waits for `OnChange` or 2 s; zone and
  hour-cycle changes never relaunch; one relaunch per real change.
- `camellia_l10n::format`: the six clock styles in `en-GB`, `en-US`, `el`,
  `h12` / `h23`; old-index mapping; a zone change alters the output with no
  new formatter.
- `camellia_apps::metadata`: `translations` parse and negotiation.
- A12b: generator golden for the labels; the popup's model.
- **Catalogue check** (`run_all.py` host stage, seconds): every Camellia
  `.ftl` parses; no `el` id the `en` file lacks; coverage of §7.3's languages
  reported per catalogue as a warning. Ids used in code are checked by `fl!` at
  compile time.

### 14.2 Scripted (T3) and e2e (T4), no new goldens

- `intl_language_relaunch`: `settings-ctl intl set-languages el` → the WM's
  Inspect `intl/shell_languages` reads `el` and the fleet relaunched once;
  back to `en-US`. Screenshots stay `en-US`.
- `intl_time_zone`: `set-time-zone Asia/Tokyo` → the clock applet's Inspect
  `time_zone` and `offset_seconds` follow within a second, and the fleet's
  relaunch counter does not move.
- `intl_hour_cycle_auto` (G8a's first; N0 could not send `Unknown`):
  from setui's default `H12`, set `en-GB` with `hour_cycle: "auto"` and
  assert the profile's first locale switches to `hc-h23`.
- `intl_numeric_region`: set `en-150` (a UN M.49 numeric region, offered in
  §9) and assert setui accepts it and the profile expands it (`fw`, `hc`,
  `ms`) -- `ExpandLocaleId`'s calendar, pattern-generator and measurement
  lookups must not fail on a numeric region.
- `intl_per_user`: two accounts, different languages; each login puts its
  languages in the profile; logout restores the login language;
  `logout_audit` passes.
- T4: a puppet app reports its `LANGUAGE`, `LC_TIME`, `TZ` and jiff's zone
  over `camellia.test.puppet`; a second case with no `PropertyProvider`
  starts promptly with English/UTC.

### 14.3 FEMU QA (operator)

Greek end to end: `el-GR`, 24-hour time on (CLDR's Greek default is
12-hour, §18.1), `Europe/Athens`; panel, dock,
launcher, Settings and Store in Greek; a newly started Files in Greek with
Greek-ordered dates in Athens time; libcosmic's About page in Greek; a zone
change updates the clock with no flicker. Login language `el` set by an
admin: after a reboot the login and lock screens are in Greek. Japanese:
Files and libcosmic strings in Japanese with Japanese glyphs, Camellia's
own strings in English. Arabic listed as *preview*. The keyboard indicator
`GR`, small, and its layout list.

## 15. Tasks and order

| Task | Scope | Depends |
|---|---|---|
| **N0** | §11 spike; close-out here | -- |
| **G8a** | `intl` section, admin keys, validation, the reconciler, routing (§13), settings-ctl, `IntlGate` (shell fleet and the greeter's boot start), U8 audit | N0 |
| **G8c** | network time (timekeeper overrides and P0d's checklist) | N0 |
| **N1** | `camellia_posix_locale`, `intl.shard.cml` in every app, the zoneinfo route, libcosmic back to `RustEmbed` | N0, G8a |
| **N2** | `camellia_l10n` (`catalogue!`, `fl!`, `follow`), `camellia_intl`, the catalogue check | N1 |
| **G8b** | the two Settings pages | G8a, N2 |
| **N3** | Camellia's strings into catalogues (shell fleet, Settings, Store, Monitor, About, greeter, file chooser, `camellia_store`, `camellia_session_client::error_text`), app.ron translations, drafts in §7.3's languages | N2 |
| **N4** | `camellia_l10n::format`; the clock applet, notification times, Settings previews | N2 |
| **A12b** | keyboard labels, size, layout list popup | -- (any time) |
| **N5** | script coverage per offered language and per language name, ink-measured (CJK weights: Plex JP/KR/SC/TC have Regular and Bold only) | N1 |

Each task gets its own close-out section here (or its own doc if it grows),
and a ROADMAP.md line when done.

## 16. Files (expected)

- `camellia_settings/{data/defaults.ron, src/intl.rs, src/machine_keys.rs,
  src/main.rs, meta/*.cml}`; `camellia_settings_ctl`.
- `camellia_posix_locale/` (new); `winit_fuchsia_runtime/{BUILD.gn,
  meta/intl.shard.cml, src/lib.rs}`; every libcosmic app's manifest.
- `camellia_l10n/` (new); `i18n/` + `i18n.toml` in each Camellia app,
  `camellia_store` and `camellia_session_client`.
- `camellia_wm/src/{layout/intl_gate.rs, dispatch.rs, curtain.rs}`.
- `camellia_settings_app/src/{date_time_page.rs, region_language_page.rs,
  schema.rs, pages.rs}`.
- `camellia_clock_applet/src/{clock.rs, main.rs}`;
  `camellia_notifications_applet`.
- `camellia_apps/src/metadata.rs`, `camellia_catalog`, each `app.ron`.
- `third_party_patches/gen_camellia_layouts.py` and its two outputs;
  `camellia_panel/src/main.rs`.
- Out of tree (blessed): the libcosmic fork's `localize.rs`;
  `//local`
  (timekeeper settings).
- `session/meta/{camellia_session,camellia_user_session}.cml`,
  `camellia_wm/meta/camellia_wm.cml`, `camellia_panel/meta/
  camellia_panel.cml`, `camellia_greeter/meta/camellia_greeter.cml`: §13.
- `testing/golden/scenarios.toml`, `testing/run_all.py` (the catalogue
  check), the settings `logout_audit` gauge.

## 17. Reviews (2026-12-21) and what became of them

### 17.1 First review (of the first draft)

Every claim checked in source:

| # | Finding | Outcome |
|---|---|---|
| 1 | setui defaults `hour_cycle` to `H12`, and the profile's extension map overwrites a tag's `-u-hc` | **Accepted**; the first draft's "never write `hour_cycle`" would have forced 12-hour time. §4.3. |
| 2 | First-boot setup must not route `ConfigManager` to the greeter (SEC1) | Resolved first by a narrow `SetupIntl`; **moot** after the second revision dropped the first-boot step. |
| 3 | The WM cannot see the greeter's screen; a blind relaunch could lose a recovery key | Resolved first by a greeter self-exit; **moot** after the second revision: the greeter's language is fixed at its start and nothing relaunches it for a language change. §5.4. |
| 4 | Missing routes (`#applets`, panel applets, the WM's own use) | **Accepted.** §13. (`Notifier` for settings dropped with the notification; `TimeZones` for `#settings` not needed.) |
| 5 | Pre-main call: deadline, logger, `-x-*`, linker GC | **Accepted.** §6.1, §11. |
| 6 | Write-through races and divergence | **Accepted:** synchronous validation, one serialized reconciler, reconcile at startup. §4.3. |
| 7 | The file chooser is long-lived | **Accepted as a known limit:** it changes language at the next login (decision 17). |
| 8 | Power loss leaves setui in a user's language; lock screen | **Accepted:** startup reconcile, U8 audit; the lock screen shows the login language (decision 14). |
| 9 | `Adjust` is risky and not needed for v1 | **Accepted:** deferred. §4.4. |
| 10 | `IntlGate` edge cases; no relaunch for a zone change | **Accepted** (decision 13). §5.3. |
| 11 | A Camellia core shard instead of patching upstream's | **Accepted.** §6.3. |
| 12 | Tag bound too tight; schema wording; display keys | **Accepted.** §4.1-4.3. |
| 13 | DEBT14 / OSS1 / OSS3 patterns in `Localizer` | **Accepted.** §7.1. |
| 14 | app.ron translations bloat `LibrarySnapshot` | **Modified:** name and summary only. §7.2. |
| 15 | Language names in their own scripts need font coverage | **Accepted.** §9, §11. |
| 16 | Two more N0 checks | **Accepted.** §11. |
| 17 | The layout popup must use the same switch as the chord | **Accepted.** §10. |

### 17.2 Second review, and the simplification pass

| Finding / proposal | Outcome |
|---|---|
| A fresh greeter after setup cannot tell step 1 from step 2 | **Moot:** no first-boot step (decision 7). |
| `camellia_settings` needs the zoneinfo directory to validate zones | **Changed:** validated against ICU4X's compiled IANA list; no route. §4.3. |
| `SetupIntl` must fail closed before `SessionObserver` reports | **Moot:** no `SetupIntl`. |
| A greeter self-exit could stall behind the WM's relaunch backoff | **Moot:** the greeter never self-exits. §5.4. |
| Simplify: drop first-boot step, greeter fixed at start, ICU4X zone list, no first-day / temperature settings, no chooser idle exit, no notification, no `en-XA` | **All accepted** (decisions 7, 14, 16-19). Removed: one protocol, a FIDL field, two routes, a restart path, and three N0 checks. |

### 17.3 Third pass (simplifications)

| Proposal | Outcome |
|---|---|
| Gate the greeter's boot start with `IntlGate` instead of a new readiness signal from `camellia_settings` | **Accepted.** §5.4; N0's former item 8 dropped. |
| Check that setui accepts ICU4X's zone names | **Accepted**, and the Date & Time picker lists the same ICU4X list. §4.3, §9, §11 item 4. |
| No catalogue in the WM until it has text | **Accepted:** its titles are placeholders the apps replace. §0.10, §5.5. |
| Only `camellia_store` needs a live `Localizer` | **Accepted** (verified: accounts' words live in `camellia_session_client::error_text`, notifications forward callers' text, settings has none after decision 18). §7.1. |
| Date & Time sync state from `ZX_CLOCK_STARTED` | **Rejected as a measure** (the RTC starts the clock too); the sync state is dropped instead. §4.4. |
| The greeter shows no clock | **Accepted:** no live formatter in the greeter. §5.2. |

## 18. N0 close-out (2026-12-21)

The probe is `testing/n0_intl_probe` (testonly, in `:tests`): `n0_ctor`, the
prototype of `camellia_posix_locale` as a crate of its own, and a test
binary run twice -- hermetic (`n0_intl_probe`, no `PropertyProvider`) and as
a system test (`n0_intl_probe_system`, the device's profile). Run:
`fx test n0_intl_probe n0_intl_probe_system --output` (lines `N0|...`).
N1 removed it: its lasting cases are `camellia_posix_locale_tests`.
FEMU, `workbench_eng.x64`, `--balanced`.

| # | Check | Result |
|---|---|---|
| 1 | Pre-main constructor | **Confirmed.** In its own crate, kept by the linker in a `--balanced` build (the binary calls `outcome()`). Reads the profile in 1-4 ms and sets every variable; `DesktopLanguageRequester::requested_languages()` (the template's call) returns them; `LC_TIME` parses as an ICU4X `Locale`. Hermetic: `GetProfile` fails `PEER_CLOSED` in under 1 ms, only `TZDIR` is set, nothing waits. Variables set by the manifest (`TZ`, `TZDIR`) are left alone. |
| 2 | jiff over Fuchsia's TZif | **Confirmed** over zoneinfo-provider's files packaged into the probe: 597 zones, `Europe/Athens` +02 in January and +03 in July; with `TZ` and `TZDIR` set, `jiff::Zoned::now()` is Athens time. Without a database jiff fails even for `TZ=UTC` (`Etc/Unknown`), so the route (N1) is required, not optional. **Layout:** the zoneinfo template packages the files at `tzdata/zoneinfo/tzif2/...`, so `TZDIR` ends in `/tzif2`; N1 checks how zoneinfo-provider's `subdir` maps onto it on the real route. |
| 3 | setui and `intl_services` | **Confirmed on device** (`ffx setui intl`): setui keeps `-u-rg-grzzzz`; the profile carries it and the platform's expansion applies it to the first day (`fw-mon`) and units (`ms-metric`) even for `en-US`; `-h h23` reaches the profile at once; the stored `H12` default is what makes every fresh profile `hc-h12`. `HourCycle::Unknown` cannot be sent with `ffx setui` (h11/h12/h23/h24 only); from source it is stored as `Some(Unknown)` (`types.rs:28,111`), not validated, and `intl_services` adds no `hc` for it (`intl_property_provider_impl.cc:79-90`). G8a's first scenario confirms it on device. The emulator was restored to `en-US`, UTC, H12. |
| 4 | ICU4X formats and zones | **Zones confirmed:** ICU4X has 450 zones, resolves `UTC`, `Europe/Athens`, `America/New_York`, `Asia/Tokyo` and the alias `Europe/Kiev`, refuses junk; setui accepts the same four names and refuses `Not/AZone`. **`-u-rg` only half works** -- see 18.1. |
| 5 | libcosmic's catalogues | **By composition:** libcosmic's `localize()` calls `DesktopLanguageRequester` (item 1), `rust-embed` is already among its GN deps, and cosmic-files embeds all 76 locales with it on this device. The on-screen Greek check is N1's acceptance. |
| 6 | timekeeper from `//local` | **From source:** developer overrides are merged into the product config (`product_assembly.rs:53-58`), as `ui` and `setui` already are; both delays are assembly integers; httpsdate is already the primary source. Device check with G8c's build. |
| 7 | Language names and fonts | ICU4X's display names are not exposed (`icu`'s `unstable` feature is off; `icu_experimental` is visible inside `rust_crates` only). **Instead:** a generated table from the host's glibc locale data (`language` and `lang_name`): 72 of libcosmic's 75 languages; Interlingue, Javanese and Kurmanji by hand; about ten regional rows corrected by hand (`de` reads "Austrian German", `sr-Latn` is in Cyrillic, both Chinese rows are "中文"). **Fonts** (cmap coverage over the 271 files the font server can serve): every name is covered except **Punjabi** (Gurmukhi) and **Santali** (Ol Chiki) -- neither script is in the collection, so their whole interface would be tofu. N5 decides: add Noto Sans Gurmukhi and Ol Chiki, or do not offer them. |

### 18.1 The formats finding

ICU4X takes **date patterns and the default hour cycle from the language's
data**; `-u-rg` changes only the first day of week (and the platform's
expansion, units):

| tag | formatted | first day |
|---|---|---|
| `en-US` | Wednesday, September 30, 2026 at 2:23 PM | Sunday |
| `en-US-u-rg-grzzzz` | Wednesday, September 30, 2026 at 2:23 PM | Monday |
| `en-GB` | Wednesday, 30 September 2026 at 14:23 | Monday |
| `en-US-u-hc-h23` | Wednesday, September 30, 2026 at 14:23 | Sunday |
| `el-GR` | Τετάρτη 30 Σεπτεμβρίου 2026 στις 2:23 μ.μ. | Monday |
| `en-GR` | Wednesday, September 30, 2026 at 2:23 PM (no CLDR data: falls back to `en`) | Monday |
| `en-DE`, `en-FR`, `en-150` | Wednesday, 30 September 2026 at 14:23 | Monday |
| `en-IE` | Wednesday 30 September 2026 at 14:23 | Monday |
| `el-GB` | as `el-GR` | Monday |

So §4.1's "Formats as a region" cannot deliver "English with Greek
conventions": the date order stays the language's, and `language-REGION`
helps only where CLDR has that pair (`en-DE` yes, `en-GR` no). What works
for every combination is the first day of week (region) and an explicit
hour cycle. CLDR's own Greek default is 12-hour (`2:23 μ.μ.`), so a
Greek-speaking user who wants 14:23 sets 24-hour time. Decided in §18.3.

### 18.2 Other facts found

- cosmic-files sets the hour cycle from its own "military time" setting
  (`tab.rs:383-408`), so the system's 24-hour choice does not reach Files'
  dates; its language, date order and zone do.
- The profile's default locale is `en-US-x-fxdef`; the constructor strips
  private use (`-x-*`) from every value.
- `ffx setui intl` with no arguments watches forever; scripts must pass a
  setting or use a timeout.

### 18.3 Decision: Formats (operator, 2026-12-21)

**Option 1** (decision 20): formats follow the first language; regional
variants in the language list; 24-hour time its own switch. §4, §9 and §14
are updated; `-u-rg` is gone from the design. The options considered:

1. **Formats follow the first language** (no separate Formats row). The
   language list offers regional variants where CLDR has data -- English
   (US, UK, Ireland, Australia, Canada, India, Europe), Spanish (Spain,
   Latin America, Mexico), Portuguese (Portugal, Brazil) and so on --
   with 24-hour time as its own switch. Exactly what setui can carry; no
   `-u-rg`.
2. **GNOME's model**: Formats is a whole locale (dates in that locale's
   language). setui has no field for it, so it needs a second channel to
   every app beyond `PropertyProvider`.
3. **Formats as a region, honestly scoped**: it sets the first day of week
   and units; date order stays the language's.

## 19. G8a close-out (2026-12-21)

**Built.**

- `camellia_settings`: the `intl` section in `defaults.ron` (§4.1);
  `intl.time_zone` and `intl.login_language` are machine keys
  (`machine_keys::INTL_KEYS`, `NOT_ADMIN` for a standard account).
  `intl.rs` (pure): the section, validation (BCP-47 via ICU4X, at most 10
  languages, 128 bytes, ASCII; zones against ICU4X's compiled list; hour
  cycle `auto`/`h23`/`h12`), and `desired` -- the account's languages or the
  login language, canonical, no extensions; `Unknown` for auto; Fahrenheit
  from CLDR's regions over the likely region. `ConfigManager.Set` writes a
  copy and commits it only if the `intl` section it leaves in force
  validates; a write that leaves the section alone is never refused for it.
  `setui.rs`: the one writer -- a task in the component's scope, woken at
  its connection, by `Set`, `Reset` and every account switch; it reads the
  state at the moment of writing, writes only on a difference from setui's
  last `Watch`, follows setui's own changes (not fought until the next
  wake), and reconnects with `camellia_relaunch`'s backoff -- but stops if
  setui never answered (an unrouted protocol still connects; only the first
  call fails) or the state is gone. Zones must also be spelled in ICU4X's
  own case: ICU4X matches without case, setui does not. Inspect
  `intl/`: `setui_locales`, `setui_hour_cycle`, `setui_time_zone`,
  `writes`, `failures` and U8's `setui_is_machine`.
- Session: `fuchsia.settings.Intl` from the parent to `camellia_settings`
  alone (`session_manager` already offers it).
- WM: `layout/intl_gate.rs` (pure) and `intl.rs` (the profile feed, the
  boot wait, the deadline). The first launch -- the greeter's too -- waits
  until the profile holds what the settings service writes, or 2 s; U4's
  relaunch on an account change waits for the account's languages
  (`SameLanguage` at once when the profile already matches, else `Profile`
  on the matching `OnChange`, else `Timeout`). The settings service follows
  the accounts daemon on its own, so its configuration can arrive before the
  change: one received within 2 s before it counts, so neither order waits
  for the timeout (when the profile also came first, the fleet relaunches
  twice, the second at once: the change's relaunch is kept for the
  account's own state); otherwise a profile whose
  languages differ from the running fleet's relaunches it (`Changed`). The
  key is languages alone, so a zone or hour-cycle change relaunches
  nothing. The WM `use`s `PropertyProvider` (optional). Inspect `intl/`:
  `profile_locale` (as the profile has it, with its keywords),
  `shell_languages`, `relaunches`, `last_reason`, and `relaunch_profile`
  (the profile the fleet last relaunched on). The boot read is bounded as a
  whole: every call to `core/intl` is inside the 2 s.
- `settings-ctl intl show|set-languages|set-hour-cycle|set-time-zone|
  set-login-language` (§4.5).
- The Settings app's schema test lists the four `intl` keys as structured
  until G8b's pages edit them.

**Measured on FEMU.**

- **`HourCycle::Unknown` clears setui's stored `H12`** (§18 item 3, now
  confirmed): from `h12`, `en-GB` with `auto` reaches the profile as
  `hc-h23`; `en-US` on auto stays `hc-h12` (CLDR's US default).
- **Numeric regions expand cleanly:** `en-150` gives
  `fw-mon-hc-h23-ms-metric`, `es-419` gives `fw-mon-hc-h12-ms-metric`.
  `en-GB` gives `ms-uksystem`.
- Refused and unchanged: `not a tag`, `h99`, `Mars/Olympus`.
- The gate in the log over the four scenarios: every account change took
  `Profile` or `SameLanguage`, none `Timeout`; one relaunch per change; a
  zone change to Tokyo reached the profile (`-tz-jptyo`) and relaunched
  nothing. After a session restart the boot launch went at once (the
  profile already held the login language).

**Review (2026-12-21), all fixed:** the reconciler's retry without setui
and its reconnect on a clean stop; `setui_is_machine` recorded on every
wake; the unbounded boot `get_profile`; the configuration-before-change
ordering (above); zone case; "a machine key needs an admin"; and the zone
step's assertion, which could not tell a relaunch from none until
`relaunch_profile`.

**Tests.** Unit: 8 in `intl.rs`, 3 in `setui.rs`, 16 in `intl_gate.rs`.
T3: `intl_hour_cycle_auto`, `intl_numeric_region` (with the refusals),
`intl_language_relaunch` (with the zone change: `relaunch_profile` keeps
the pre-change zone), `intl_per_user` (two
accounts, the standard one refused the zone, logout to the login language,
`setui_is_machine`). `intl_time_zone` as written in §14.2 needs the clock
applet's Inspect and moves to N4.

**Left for N1** (§13's other rows): `PropertyProvider` and
`tzdata-zoneinfo` to `#shell`'s applets, `#settings`, `#store`,
`#monitor`, `#about`, `#greeter` and the user layer -- what the pre-main
shim reads; and the `TZDIR` path in §6.1 once the mounted layout is
confirmed (`tzif2/`, §18 item 2).

## 20. G8c close-out (2026-12-22)

**Built.** `//local/BUILD.gn` (blessed as
`third_party_patches/local-BUILD.gn`): one `_camellia_timekeeper` scope in
both override targets, `first_sampling_delay_sec = 0` and
`back_off_time_between_pull_samples_sec = 3600` (workbench: 86400 for
both). No Camellia code, no core shard, no route.

- **0 for the first sample:** until its first valid sample timekeeper
  retries a failure every 10 s (`RESTART_DELAY_INITIAL`), so an offline boot
  needs no delay to wait out. `0` is the schema's default, and survives:
  assembly merges the override as raw JSON before typing it.
- **Hourly after that:** at the assumed 30 ppm worst case a clock drifts
  about 0.1 s in an hour, 2.6 s in a day. A failure after the first sample
  is retried every 5 minutes.
- **`use_connectivity` stays off:** the retry already does its work, and
  with it a network that blocks the reachability probe would never sync.
- **The source** is the platform's: the date in HTTPS answers from
  `clients3.google.com` (`time_source_endpoint_url`). Workbench asked it
  daily; Camellia now asks at every boot and hourly. P0d decides whether the
  release image asks a Camellia host instead.

**Measured on FEMU.** A normal boot: first valid sample 9 s after boot, the
next scheduled in an hour. RTC two days back and the network link down for
the first 40 s: failed at 5 s and retried; the clock **stepped** from
2026-12-20 to the right time at 49 s, about 6 s after the link came up, and
the RTC was corrected (so the next boot starts right). The panel clock reads
the time every minute, so it follows a step within one.

**Tests.** T3 `network_time` pins the two settings as timekeeper reports
them, through a new `platform = "<moniker>"` on `value` steps; the sampling
itself needs the internet and was checked by hand as above.

## 21. N1 close-out (2026-12-22)

**Built.**

- `camellia_posix_locale`: §6.1's constructor, from N0's prototype. Both
  runtimes link it and call `outcome()`, which keeps it in the link.
  Languages repeated once their extensions are gone are merged.
- `winit_fuchsia_runtime` logs one `locale:` line and publishes Inspect
  `locale/` in every app: `language`, `formats`, `time_zone`, `zoneinfo`
  (whether the zone's file is there) and `error`.
- `winit_fuchsia_runtime/meta/intl.shard.cml` in every app, applet and shell
  surface that links a runtime. The browser names the directory itself:
  WebEngine's shard already uses `PropertyProvider`, and cmc refuses a
  second `use` of it.
- Routes as in §13; `PropertyProvider` now reaches every applet and
  privileged window, the greeter, `#applets` and the file chooser.
- libcosmic's `localize.rs` is upstream's again: all 75 languages, and the
  fork no longer touches the file. `gen_render_variants.py` takes globs, so
  a new catalogue is an input by itself.

**The zone files are Camellia's own child, not the platform's provider.** In
F33 that path is broken twice: `platform.intl.include_zoneinfo_files` asks
for a bundle `zoneinfo.icu_<...>` that is never built (the bundle is plain
`zoneinfo`), and `zoneinfo-provider` exposes `data/tzdata/zoneinfo` from a
package whose files are at `tzdata/zoneinfo`, so the route resolves and the
directory does not open. `camellia_zoneinfo` packages the same prebuilt
files; with it there is no core shard, no `session_manager` patch and no
assembly setting (§6.3 as first written had all three).

**Seen on FEMU** (`el, en-US`, `Europe/Athens`): the Text Editor and Files in
Greek with no change to either; Files' dates in Greek and in Athens time
("Σήμερα, 1:24 μ.μ." at 11:24 UTC); libcosmic's About page
("Προγραμματιστές", "Άδεια χρήσης", "Κλείσιμο") in an app with no catalogue of
its own. Still English: the names of the user's folders (Music, Pictures,
Application Data -- real folder names, and Camellia's own labels: N3), and
"1 item" in Files, which the Greek catalogue leaves to the fallback.

**Tests.** `camellia_posix_locale_tests` (6: the constructor in a linked
binary without a provider, manifest variables kept, jiff over the files,
the mapping; a zone must be a relative path, since it is joined onto
`TZDIR`). The panel's routing test now requires both capabilities for every
applet. T4 `locale` (2: a realm with a profile, one without). T3
`intl_apps`: the Text Editor, the panel and the clock applet report the
language, the zone and its file.

## 22. N2 close-out (2026-12-22)

**Built.**

- `camellia_l10n`: `catalogue!()` at a crate's root and `fl!` anywhere in
  it. The language is chosen at the first string, from N1's environment, so
  there is no start-up call to forget. How to translate a component:
  `camellia_l10n/README.md`.
- `camellia_intl`: `watch_profile`, the reconnecting `PropertyProvider` loop
  that was the WM's own (G8a). The WM now uses it, and so does
  `Catalogue::follow()`. The clock applet keeps its own until N4 rewrites it.
- The power applet is the first component translated (16 strings, in
  §7.3's ten languages), and the pattern for N3.
- `tools/check_catalogues.py`, in the host stage: syntax, ids and arguments
  against English, `BUILD.gn`'s lists, coverage.

**Changed from the design.**

- **No GN helper.** A template cannot add inputs to another target, so each
  target lists its files and the check fails on one left out.
- **No `Localizer` type.** Its two halves have different users: `follow()`
  (the store, N3) and the live zone and hour cycle (`format`, N4).
- **Each catalogue has a `Cargo.toml` that is only a comment.** `fl!` refuses
  to run without one; the crate's name comes from `CARGO_PKG_NAME`.

**Facts for N3.** Fluent puts two invisible marks (U+2068, U+2069) round each
argument; they leave no ink (the power popups' goldens are unchanged), and
tests compare `camellia_l10n::plain`. Fixed-size popups must fit every
language: translations run longer than English, and the English "Charging --
less than a minute until full" was itself too wide, so all eleven now say
"Full in 1 h 20 min". A duration can be "less than 1 minute", so the text
round it must not need a plural ("Autonomia: ...", not "Restano ...").

**A G8a fault found on the way.** After a language change the new panel
stayed off screen until the pointer moved or something else caused a frame:
`relaunch_shell_fleet` attached the new viewports and asked for no present
(the crash-relaunch path does). It now lays out and queues one. `intl_apps`
waits for the panel's applets before it does anything else; that step fails
on the old build.

**Tests.** `camellia_intl_tests` (a change, a reconnect, no provider),
`camellia_l10n_tests` (selection, the English fallback per string and per
language), `test_check_catalogues.py` (8). T3 `intl_apps` reads the power
applet's status in Greek. The full golden suite has not run since G8a: it is
due after G8b, by the operator's decision.

## 23. G8b close-out (2026-12-22)

**Built** (`camellia_settings_app`): the two pages (`intl.rs`), one
searchable drawer for a language or a zone (`chooser.rs`), the languages
offered (`languages.rs`) and the zones (`zones.rs`). The pages' text is in
§7.3's languages; the rest of Settings is N3's.

**Changed from §9.**

- **A searchable drawer instead of dropdowns.** There are 80-odd languages
  and over 400 zones. It matches any part of the own name, English name or
  tag (a zone: city or IANA name), ignoring case and accents; Enter takes
  the first match. It draws 40 rows and reads offsets only for those.
- **The language table is written by hand**, not generated: §18 found about
  ten of glibc's rows wrong, and a table this size is easier to review than
  a generator with corrections. A host test holds it to libcosmic's
  languages.
- **`pt-PT`, not `pt`**: CLDR's plain `pt` is Brazil's formats.
- **Punjabi and Santali are not offered** until a font can draw them (N5;
  offered since, §27).
- **No previews yet**: they need `camellia_l10n::format` (N4).
- **No "Time & Language" heading**: the toolkit's navigation bar has none.
  The two pages sit together, after Keyboard.
- The "when they next start" note is always shown, not a banner after a
  change.

**Right-to-left names** start with a left-to-right mark (U+200E): a line
takes its direction from its first letter, so "العربية — Arabic" otherwise
shows with the two names swapped.

**Tests.** Unit: every tag canonical and offered once, search, zones and
offsets, resets with and without an administrator. T3 `intl_settings` adds
Greek and picks Athens by typing, checks setui and the shell, and resets
each page. `accounts_page`, `apps_page` and `remove_account` click 80 px
lower for the two new entries.

## 24. N3 close-out (2026-12-22)

**Built.** Camellia's own text is in catalogues, in §7.3's eleven languages:
the shell fleet, Settings, the Store and its service, the System Monitor,
About, the greeter, and what `camellia_session_client`, `camellia_network`
and `camellia_monitor` say for them. The file chooser already had
cosmic-files' own translations, and the volume OSD has no text.

- **`camellia_app_text`**: the permission titles the Store and Settings both
  show. A crate of its own because `camellia_apps` is also built without a
  user interface; a test holds its English to `camellia_apps::permissions`.
- **`camellia_store` follows a language change** (`CATALOGUE.follow`), the
  only service that does (§7.1). It needs `fuchsia.intl.PropertyProvider`,
  now routed to it.
- **App names** (`camellia_apps::translate`): `translations` in `app.ron`,
  and `names` in `apps.ron` for Settings, the Store and the System Monitor.
  The language is picked once, by whoever hands the words on: the store
  service for the Store, Settings > Apps and the update notification; the
  library's `watch` pump for the dock, launcher and Monitor; Files for its
  Open With menu. The launcher finds an app by its translated name and by its
  English one.
- **Errors**: the Store and the network applet show a plain sentence; the
  technical detail goes to the log.

**A map field needs naming in `camellia_settings`.** The settings service
merges documents untyped and restores RON's map syntax from a list
(`store.rs`, `MAP_PATHS`). `names` was missing from it, so every reader
refused the library and the dock came up empty; a test now reads the served
library back.

**Changed from §7.2.** Permission reasons are translated too: a consent
dialog with a translated title and an English reason reads as a fault. The
names were drafted like the catalogues, not taken from the `.desktop` files:
ours are Camellia's own ("Files", not "COSMIC Files").

**Left in English on purpose.** Keyboard layout names (A12b); numbers, sizes,
percentages, notification times, month and day names and "Week starts on
Monday" (N4); font script names, wallpaper titles, theme names, key caps, Hex
and RGB; the Store's descriptions, release notes, categories and age-rating
keys; the demo apps' names; the folder names in "Application Data >
Uninstalled", which are real folders; and the name in an app's launch
annotation, which the app replaces with its own window title.

**Drafts.** The operator reviews Greek. No native reader has checked the other
nine.

**Also fixed.** The dock position cards in Settings had no visible labels: the
Transparent button class hides its text, so the label goes beside the button.

**Tests.** Unit: 76/76 packages. The operator checked the language change and
the Greek text by hand. T3 `intl_apps` now also reads the dock's app names
(`dock/names`); it failed on the `MAP_PATHS` fault above and has not been rerun
since the fix. The full golden suite is still due for N1, N2, G8b and N3, after
the next task.

## 25. N4 close-out (2026-12-22)

**Built.** `camellia_l10n::format`, the one formatter: dates, times, week
start and numbers as the first language writes them, from ICU4X's data, and
units and "Yesterday" from the crate's own catalogue (French has "Gio").
`current()` starts from the environment; `follow()` keeps the zone and the
24-hour setting live, and `follow_time()`, for what shows the time now, adds
one timer a minute and the UTC clock's `ZX_CLOCK_UPDATED`: before it, a clock
corrected at boot stayed wrong in the bar for up to a minute. Its users: the clock and its calendar, notification
times, the System Monitor and its applet, the volume popup, Settings, and the
store's disk-space notifications.

- **The clock** has §8.1's six styles, kept as `style=N`; an older `format=N`
  maps to its nearest. Its calendar arithmetic is jiff's, and the offset comes
  from the zone files every app has, so `fuchsia.intl.TimeZones` (and
  `intl-timezones.patch`, since removed) is no longer
  routed. The language decides the week start and the weekend.
- **Settings**: Region & Language has a Formats section (date and time, first
  weekday, numbers); Date & Time shows the time. Both change with the first
  language at once, as a preview; Settings' own words, units included, wait
  for its next start, so until then a size can read "1,50 GiB" in English.

**Changed from §8 and §9.**

- **Notification times are the time itself**, not "4 min ago": the list is not
  redrawn as time passes, so an age went stale. "14:23", "Yesterday 14:23",
  "Mon 14:23", then "30 Sept".
- **The bar joins date and time with a space.** CLDR's long pattern says
  "Wednesday 30 September at 14:23", too long for a bar.
- **No temperature preview**: nothing in Camellia shows one.

**No formatter is cached**: a size costs 1.3 us and a time 1.8 us on FEMU
(ICU's data is compiled in), about 0.01% of a core for the System Monitor's
busiest page, and ICU's types are not `Sync` as this tree builds them.

**Not converted**: whole pixel sizes ("48px") and the calendar's day and year
numbers, which are the same in all eleven languages; logs and Inspect, always
English.

## 26. A12b close-out (2026-12-23)

**Built** as §10 has it. The labels are the layouts' own names in capitals
(`GR`, `SI`), at caption size. A click opens the installed layouts in a popup
of the panel's, the active one ticked; a choice calls
`WindowManager.SetLayout`. The model is `camellia_panel/src/layouts.rs`.

- **`camellia_layouts`** holds the 25 codes and their names in eleven
  languages, for the panel and for Settings > Keyboard, which showed English
  names until now. The generator writes its list; the names are Fluent's.
- **`WindowManager.CycleLayout` is removed**: the click was its only caller.
  `Mod+Shift+Space` cycles inside the window manager.

**Spanish tables not regenerated.** This host's xkeyboard-config is newer than
the one the tables came from, and moves the accents on three Spanish keys at
AltGr+Shift. The two labels were changed in `generated.rs` as the generator
writes them, and a scratch run differs from the file in those three lines
alone. The next regeneration will bring them in, to be reviewed as a data
change.

**Drafts.** The names in every language but English; the operator reviews
Greek.

**Tests.** Unit: 77/77 packages. T3 `keyboard_layouts` (new, with a golden of
the list): choose a layout, Escape, the shortcut. The system menu, whose
surface the list shares, the audio, workspace and language scenarios and the
four installed-applet ones pass. The list was viewed in English, Greek and
Polish.

**The full golden suite** ran just before A12b, on the tree with N1, N2, G8b,
N3, N4 and the H7 fix: no picture changed. One scenario failed, `volume_keys`
(the first volume key never reached the on-screen display), and passed three
times out of three run alone; the cause was not found.

## 27. N5 close-out (2026-12-23)

**Measured first**, off the device: the character tables of every served file,
then the real cosmic-text over the real collection, per language, at the
weights the interface uses (Regular 400, Medium 500, SemiBold 600, Bold 700).

| Found | Cause | Now |
|---|---|---|
| Punjabi and Santali: every letter a box | no Gurmukhi or Ol Chiki font; IBM publishes no Plex for either | Noto Sans Gurmukhi and Ol Chiki, Regular and Bold (static, 88 KB in all), and both languages offered |
| CJK headings (SemiBold) in Noto **Serif** CJK JP, for Chinese and Korean too | cosmic-text takes a script's fallback family only at the exact weight; Plex JP, KR, SC and TC have Regular and Bold alone, so the last resort won: any font with a SemiBold | the script's own family at its nearest weight: Plex Bold |
| CJK text (Medium) in Noto Sans CJK, not Plex | the same | Plex Regular |
| `zh-Hant` and `yue-Hant` in Simplified shapes | cosmic-text matches whole tags (`zh-TW`, `zh-HK`) | chosen by subtag |
| Window titles always in Simplified shapes | the WM's font system was fixed to `en-US` | `ChromeFonts::set_language`, from each profile, live |

- **Where.** The weight and the tags are two small edits to the cosmic-text
  fork, so the WM and every app get them, whichever interface font is chosen.
  Latin, Greek and Cyrillic have no script fallback family in cosmic-text
  and are not touched by either.
- **Not changed.** The interface weight and the choice of static or variable
  files. Plex and Noto are static, one file per weight. Scripts Noto serves in
  Regular alone (Georgian, Ethiopic, Bengali, Gujarati, Kannada, Malayalam,
  Tamil) have headings no heavier than their text.
- **Kept true** by the font server's integration test
  `every_offered_language_is_drawn_in_its_family_at_every_weight`: it reads the
  Settings app's table, so a language cannot be offered that the collection
  cannot draw.
- **A trade-off at Medium.** Plex has no Medium for CJK, so its Regular sits
  beside Medium Latin and looks a little lighter. K11 (stem darkening, then a
  Regular interface) removes the difference.

**Tests.** Host GREEN; unit 77/77 packages, the new integration test and a WM
unit test for the language among them. Viewed on FEMU: Region & Language with
Traditional Chinese, Japanese, Korean, Punjabi and Santali listed, and the
clock's calendar in Japanese, Traditional Chinese and Punjabi. The WM logged
each language change; a window title in Chinese or Japanese was not viewed.

## 28. N6 close-out (2026-12-23)

Camellia Play (16 strings) and Camellia Browser (13, shared by its CPU and GPU
builds) have catalogues in the eleven languages. No manifest changed: both
already had the profile and the zone files.

- **Errors.** Both showed raw error text, which cannot be translated. The
  window now says what happened in one sentence; the reason is in the log.
- **Permission names** in the browser's notices come from `camellia_app_text`,
  so they are the words Settings > Apps shows.
- **Web pages** are told the account's first language: `navigator.languages`
  is `el` for Greek, then English. WebEngine reads the profile itself. The
  `Accept-Language` header was not looked at.
- **Still English:** the browser's bundled home page (a description of the
  demo), and the test and demo apps, on purpose.

**Tests.** T3 `intl_play_and_browser`; unit: every language's Play errors name
the file. Both windows viewed in Greek on FEMU.
