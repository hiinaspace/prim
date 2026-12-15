#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy", "scikit-image", "fast-simplification", "xatlas", "pillow"]
# ///
"""Lightweight local HTTP sidecar for live on-the-fly Godot theater procgen hot-reload.

Endpoints (127.0.0.1 only):
  GET  /health   -> {"ok": true, "defaults": ..., "last": ...}
  POST /generate -> JSON param overrides -> rebuilds changed stages (cached rock!) -> {"ok": true, "glb_path": ..., ...}
"""
from __future__ import annotations

import argparse
import json
import os
import sys
import threading
import traceback
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import workbench_gen as wg  # noqa: E402


class SidecarState:
    def __init__(self, out_dir: Path, workers: int):
        self.out_dir = out_dir
        self.workers = workers
        self.lock = threading.Lock()
        self.last_stats: dict | None = None
        stats_file = out_dir / "theater_workbench.json"
        if stats_file.exists():
            try:
                self.last_stats = json.loads(stats_file.read_text())
            except Exception:
                pass


def make_handler(state: SidecarState):
    class Handler(BaseHTTPRequestHandler):
        def _send_json(self, code: int, payload: dict):
            body = json.dumps(payload).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, fmt, *args):
            print(f"[sidecar] {fmt % args}", flush=True)

        def do_GET(self):
            if self.path == "/health":
                self._send_json(200, {"ok": True, "defaults": wg.DEFAULT_PARAMS, "last": state.last_stats})
            else:
                self._send_json(404, {"ok": False, "error": "not found"})

        def do_POST(self):
            if self.path != "/generate":
                self._send_json(404, {"ok": False, "error": "not found"})
                return
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length) if length > 0 else b"{}"
            try:
                overrides = json.loads(raw.decode("utf-8")) if raw else {}
            except Exception as exc:
                self._send_json(400, {"ok": False, "error": f"invalid json: {exc}"})
                return
            params = wg.merge_params(overrides)
            with state.lock:
                try:
                    stats = wg.build_workbench_glb(params, state.out_dir, n_workers=state.workers)
                    state.last_stats = stats
                    self._send_json(200, {"ok": True, **stats})
                except Exception as exc:
                    traceback.print_exc()
                    self._send_json(500, {"ok": False, "error": str(exc)})

    return Handler


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=8765)
    ap.add_argument("--out", default=str(HERE / "workbench_out"))
    ap.add_argument("--workers", type=int, default=min(6, os.cpu_count() or 4))
    ap.add_argument("--ensure-initial", action="store_true", help="Build initial glb if missing before serving")
    a = ap.parse_args()

    out_dir = Path(a.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    state = SidecarState(out_dir, a.workers)

    if a.ensure_initial and not (out_dir / "theater_workbench.glb").exists():
        print("[sidecar] building initial theater_workbench.glb ...", flush=True)
        state.last_stats = wg.build_workbench_glb(wg.merge_params(None), out_dir, n_workers=a.workers)

    srv = ThreadingHTTPServer((a.host, a.port), make_handler(state))
    print(f"[sidecar] listening on http://{a.host}:{a.port} (out={out_dir}, workers={a.workers})", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        srv.server_close()


if __name__ == "__main__":
    main()
