# testing

Camellia's test harness and test helpers.

| Path | What |
|---|---|
| `run_all.py` | **One command for every test**, with one summary and a non-zero exit on any failure (README section 7) |
| `test_run_all.py` | `run_all.py`'s own tests (host only) |
| `golden/` | Screenshot goldens and scripted scenarios on the live desktop, driven from the host over `ffx` ([golden/README.md](golden/README.md)) |
| `camellia_cml/` | A test-only Rust library that parses component manifests, for the routing tests ([camellia_cml/README.md](camellia_cml/README.md)) |
| `vk_probe/` | A device test: can this device's Vulkan do what the GPU path needs? (sysmem images, external semaphores, a wgpu draw) |
| `k4_font_probe/` | A measurement probe from the font architecture work; it logs `K4|` lines rather than asserting |

## run_all.py

```bash
python3 src/camellia/testing/run_all.py                 # host, build, unit, golden
python3 src/camellia/testing/run_all.py --only unit     # one stage
python3 src/camellia/testing/run_all.py --only matrix,gpu,repository   # the opt-in stages
python3 src/camellia/testing/run_all.py --golden-repeat 3
```

| Stage | What |
|---|---|
| `host` | the harness's own tests (`golden/test_golden.py`, `test_run_all.py`, the tools' tests) and the format check (`tools/format.py --check`, [STYLE.md](../STYLE.md)) |
| `build` | the device runs this build (the running window manager's Merkle root against the build's); fails fast otherwise |
| `unit` | `fx test //src/camellia`: every unit test and the hermetic end-to-end tests (`camellia_e2e_tests/`) |
| `golden` | every scenario in `golden/scenarios.toml`, with `--reset` |
| `matrix` (opt-in) | the scale matrix: every theme at scales 1.0, 1.35 and 2.0 |
| `gpu` (opt-in) | scenarios that draw on the device's (software) Vulkan |
| `repository` (opt-in) | Store installs from a throwaway test repository it creates |

Set `FUCHSIA_NODENAME` when more than one device is visible. Host-side
Python is standard library only.

## Design

[documentation/t5a_t6_t7_commands_one_command_debt.md](../documentation/t5a_t6_t7_commands_one_command_debt.md)
(`run_all.py`) and
[documentation/t2_t3_waits_and_scenarios.md](../documentation/t2_t3_waits_and_scenarios.md)
(scenarios).
