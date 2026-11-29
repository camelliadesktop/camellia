**What this changes, and why**

<!-- Link the issue, and the design document in documentation/ for a feature. -->

**Tests**

- [ ] The change has its test (a scenario, an end-to-end case or unit tests)
- [ ] `python3 src/camellia/testing/run_all.py` is green on FEMU
- [ ] Opt-in stages this change touches, if any: `--only matrix` / `gpu` / `repository`
- [ ] Checked on the emulator by hand where tests cannot see it (motion, timing)

Paste the summary of the run:

```
```

**Checklist**

- [ ] Commits are signed off (`git commit -s`, see CONTRIBUTING.md)
- [ ] Formatted with `python3 src/camellia/tools/format.py` (STYLE.md)
- [ ] New files carry the Camellia Contributors header; copied code keeps its own
- [ ] Changes outside `src/camellia` are recorded in `third_party_patches/`, and `sync-submodules.sh --verify-only` passes
- [ ] Docs updated where behaviour or setup changed (the README describes the current state only)
- [ ] My name is in CONTRIBUTORS.md
