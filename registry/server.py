#!/usr/bin/env python3
"""Small in-memory community registry for the AetherPanel prototype.

This is deliberately a prototype service, not a production identity system.
It stores entries in memory and is intended to be put behind HTTPS and an
authentication/authorization layer before public deployment.
"""

from __future__ import annotations

import argparse
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any
from urllib.parse import unquote, urlparse


class Registry:
    def __init__(self) -> None:
        self._entries: dict[str, dict[str, Any]] = {}
        self._lock = threading.Lock()

    @staticmethod
    def validate(entry: dict[str, Any]) -> dict[str, str | int]:
        if not isinstance(entry, dict):
            raise ValueError("JSON body must be an object")
        name = entry.get("name")
        address = entry.get("address")
        port = entry.get("port")
        if not isinstance(name, str) or not name.strip() or len(name) > 80:
            raise ValueError("name must be a non-empty string of at most 80 characters")
        if not isinstance(address, str) or not address.startswith("tc") or len(address) < 12:
            raise ValueError("address must be a Tailcat tc... address")
        if isinstance(port, bool) or not isinstance(port, int) or not 1 <= port <= 65535:
            raise ValueError("port must be an integer between 1 and 65535")
        return {"name": name.strip(), "address": address, "port": port}

    def put(self, server_id: str, entry: dict[str, Any]) -> dict[str, Any]:
        if not server_id or len(server_id) > 256 or any(c not in "0123456789abcdef" for c in server_id):
            raise ValueError("server id must be a hexadecimal identifier")
        clean = self.validate(entry)
        clean["id"] = server_id
        with self._lock:
            self._entries[server_id] = clean
            return dict(clean)

    def delete(self, server_id: str) -> bool:
        with self._lock:
            return self._entries.pop(server_id, None) is not None

    def list(self) -> list[dict[str, Any]]:
        with self._lock:
            return [dict(entry) for entry in self._entries.values()]


class Handler(BaseHTTPRequestHandler):
    server_version = "AetherRegistry/0.1"

    @property
    def registry(self) -> Registry:
        return self.server.registry  # type: ignore[attr-defined]

    def log_message(self, format: str, *args: Any) -> None:
        # Keep test output and production logs free of server addresses.
        return

    def send_json(self, status: int, payload: Any) -> None:
        body = json.dumps(payload, separators=(",", ":")).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def read_json(self) -> dict[str, Any]:
        length = int(self.headers.get("Content-Length", "0"))
        if length <= 0 or length > 16_384:
            raise ValueError("invalid request body length")
        value = json.loads(self.rfile.read(length).decode("utf-8"))
        if not isinstance(value, dict):
            raise ValueError("JSON body must be an object")
        return value

    def do_GET(self) -> None:  # noqa: N802 - BaseHTTPRequestHandler API
        path = urlparse(self.path).path
        if path == "/health":
            self.send_json(200, {"ok": True})
        elif path == "/servers":
            self.send_json(200, self.registry.list())
        else:
            self.send_json(404, {"error": "not found"})

    def do_PUT(self) -> None:  # noqa: N802 - BaseHTTPRequestHandler API
        path = urlparse(self.path).path
        if not path.startswith("/servers/"):
            self.send_json(404, {"error": "not found"})
            return
        server_id = unquote(path.removeprefix("/servers/"))
        try:
            entry = self.registry.put(server_id, self.read_json())
            self.send_json(200, entry)
        except (ValueError, json.JSONDecodeError) as error:
            self.send_json(400, {"error": str(error)})

    def do_DELETE(self) -> None:  # noqa: N802 - BaseHTTPRequestHandler API
        path = urlparse(self.path).path
        if not path.startswith("/servers/"):
            self.send_json(404, {"error": "not found"})
            return
        server_id = unquote(path.removeprefix("/servers/"))
        if self.registry.delete(server_id):
            self.send_json(200, {"ok": True})
        else:
            self.send_json(404, {"error": "not found"})


class RegistryHTTPServer(ThreadingHTTPServer):
    def __init__(self, address: tuple[str, int]) -> None:
        super().__init__(address, Handler)
        self.registry = Registry()


def main() -> None:
    parser = argparse.ArgumentParser(description="AetherPanel community registry prototype")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8787)
    args = parser.parse_args()
    server = RegistryHTTPServer((args.host, args.port))
    print(f"AetherPanel registry listening on http://{args.host}:{args.port}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
