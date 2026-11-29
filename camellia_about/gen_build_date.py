#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
"""Write the current UTC build date (YYYY-MM-DD) for Camellia About."""

import argparse
import datetime
import pathlib


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", required=True)
    args = parser.parse_args()
    date_str = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
    out = pathlib.Path(args.output)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(f"{date_str}\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
