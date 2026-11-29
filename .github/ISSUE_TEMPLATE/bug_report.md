---
name: Bug report
about: Something in Camellia does not work as it should
labels: bug
---

<!-- Security vulnerabilities: please do not report them here. See SECURITY.md. -->

**What happened**

**What you expected**

**How to reproduce**

1.
2.
3.

**Where**

- Device: FEMU (normal or `--uefi` boot) / Intel NUC / other:
- Fuchsia revision (`git -C $FUCHSIA_DIR log -1 --format=%h`):
- Camellia revision (`git -C $FUCHSIA_DIR/src/camellia log -1 --format=%h`):
- Does `python3 src/camellia/testing/run_all.py --only build` pass (the device runs your build)?

**Logs**

<!-- The relevant part of `ffx log`, a panic or crash backtrace (symbolized
with `ffx debug symbolize` if you can), or `ffx inspect show <component>`. -->

```
```

**Screenshot** (if it is visual)
