#!/usr/bin/env python3
"""CLI entry for the ChatGPT login-email rebind helper.

Usage:
  python rebind_helper.py --request request.json
  python rebind_helper.py --stdin            (request JSON on stdin)

Stdout: one JSON object per line (NDJSON):
  {"type":"stage", ...} / {"type":"login_ok", ...} / ...
  last line: {"type":"result", "ok": true|false, "code": "...", "message": "...", ...}

Exit code: 0 if result.ok is true, otherwise 1.
"""
from __future__ import annotations

import argparse
import json
import sys

try:  # Windows console / pipe -> UTF-8
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
except Exception:  # noqa: BLE001
    pass

from rebind_core import rebind_account  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description="ChatGPT login-email rebind helper")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--request", help="path to request JSON file")
    group.add_argument("--stdin", action="store_true", help="read request JSON from stdin")
    args = parser.parse_args()

    try:
        if args.stdin:
            raw = sys.stdin.buffer.read().decode("utf-8-sig")
        else:
            with open(args.request, "r", encoding="utf-8-sig") as fh:
                raw = fh.read()
        request = json.loads(raw or "{}")
    except Exception as exc:  # noqa: BLE001
        print(json.dumps({"type": "result", "ok": False, "code": "invalid_request",
                          "message": f"request JSON 读取失败：{exc}"}, ensure_ascii=False), flush=True)
        return 1

    def emit(event: dict) -> None:
        print(json.dumps(event, ensure_ascii=False), flush=True)

    try:
        result = rebind_account(request, emit)
    except Exception as exc:  # noqa: BLE001
        result = {"type": "result", "ok": False, "code": "unexpected_error",
                  "message": f"{type(exc).__name__}: {str(exc)[:300]}"}
        emit(result)
    return 0 if result.get("ok") is True else 1


if __name__ == "__main__":
    raise SystemExit(main())
