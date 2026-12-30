#!/usr/bin/env python3
"""Single-file entry point used by the embedded Account Desk helper.

Modes:
  --mode rebind        protocol login / email rebind helper
  --mode codex-export  protocol login + Codex OAuth export helper

The helper is packaged with PyInstaller so the Account Desk release does not
need a system Python installation or an external gpt-rebind-helper folder.
"""
from __future__ import annotations

import sys


def main() -> int:
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8", errors="replace")
        except Exception:  # noqa: BLE001
            pass

    args = sys.argv[1:]
    mode = "rebind"
    remaining: list[str] = []
    index = 0
    while index < len(args):
        if args[index] == "--mode" and index + 1 < len(args):
            mode = args[index + 1].strip().lower()
            index += 2
            continue
        remaining.append(args[index])
        index += 1
    sys.argv = [sys.argv[0], *remaining]

    if mode in {"codex-export", "codex_export", "export"}:
        import codex_export_helper

        return codex_export_helper.main()
    if mode in {"rebind", "protocol-rebind"}:
        import rebind_helper

        return rebind_helper.main()

    sys.stderr.write(f"unknown helper mode: {mode}\n")
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
