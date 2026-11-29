# `camellia_web_view_app` — **NOT WORKING (Upstream Chromium V8 Sandbox OOM)**

> [!CAUTION]
> **Status: NOT WORKING** — included in the Alpha build strictly as an
> experimental test harness for Fuchsia's Chromium WebEngine. It is listed in
> the launcher as **Demo: Web View (not working)**.
>
> Re-tested on **Fuchsia F33** with **Chromium `158.0.8112.0`**:
> `context_provider`, `web_instance`, `LoadUrl(https://www.bbc.com)`, and
> Flatland view attachment all succeed, but the renderer subprocess still
> crashes immediately with:
> `V8 process OOM (SegmentedTableBase::Initialize (r/o segments allocation))`
> (previously `ExternalEntityTable::InitializeTable`).

---

## Current Status of Investigation

*   **Font Provider Crash (RESOLVED)**: Resolved by enabling `"open-fonts-collection"` and mapping the assets in the platform product configuration.
*   **Browser Process Crash (RESOLVED)**: Resolved via the custom `/svc` directory proxy in `src/main.rs`, P7 `network` grants (including `fuchsia.net.interfaces.State`), and the `tzdata-icu` offer in `meta/camellia_chromium_extras.core_shard.cml`.
*   **Renderer Process Crash (BLOCKED — NOT WORKING)**: Even on Fuchsia F33's Chromium `158.0.8112.0` prebuilt, `web_engine_exe:renderer` crashes immediately with `V8 process OOM (SegmentedTableBase::Initialize (r/o segments allocation))` inside V8's Fuchsia page allocator.

---

## What this code does

A minimal Camellia element that hosts a `fuchsia.web` frame, navigates it to a configured URL, and presents it to the workbench session:

1.  Component starts, hosts `fuchsia.ui.app.ViewProvider`, and waits for the session's `CreateView2` call.
2.  On `CreateView2`, connects to `fuchsia.web.ContextProvider`, creates a `Context` with `NETWORK | AUDIO` and JIT-less `DISABLE_DYNAMIC_CODE_GENERATION` features, and opens a `Frame`.
3.  `NavigationController.LoadUrl(config.url, ...)` initiates the navigation.
4.  `Frame.CreateView2(view_creation_token)` hands the rendered surface to the session.

---

## Default URL

Set in `config/default_values.json5` (currently pointing to `https://www.bbc.com`).

---

## Layout

```
.
├── BUILD.gn
├── README.md                                    (this file)
├── config/default_values.json5
├── meta/
│   └── web_view_app.cml                         component manifest
└── src/main.rs                                  Rust binary with custom directory proxy
```

---

## Current Workarounds Under Investigation

We have extracted and patched the prebuilt `web_engine.far` to test sandbox bypasses:
1.  **Patched manifests**: Recompiled `web_instance.cm` and `web_instance_with_svc_directory.cm` to inject `--no-sandbox` and `--single-process`.
2.  **CIPD Swapping**: We are testing if swapping the active prebuilt (CIPD package `111`) with an older version (`107`) bypasses the crash by having the V8 sandbox disabled compile-time.

