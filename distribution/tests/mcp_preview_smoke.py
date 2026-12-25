#!/usr/bin/env python3
"""Check that a staged MCP preview starts, reports its release and lists only synthetic tools."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
import tomllib

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "distribution"))
import mcp_preview

TIMEOUT_SECONDS = 30
EXPECTED_TOOLS = [
    "waypoint_connection_health",
    "waypoint_device_health",
    "waypoint_gateway_health",
    "waypoint_list_sites",
    "waypoint_release_access",
    "waypoint_request_access",
    "waypoint_route_status",
    "waypoint_service_health",
    "waypoint_session_status",
    "waypoint_site_health",
]


def expect(label, actual, expected):
    if actual != expected:
        raise SystemExit(f"Unexpected {label}: {actual!r}, expected {expected!r}")


def exchange(binary):
    process = subprocess.Popen([str(binary)], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    watchdog = threading.Timer(TIMEOUT_SECONDS, process.kill)
    watchdog.start()

    def send(message):
        process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}).encode("utf-8") + b"\n")
        process.stdin.flush()

    def request(request_id, method, params):
        send({"id": request_id, "method": method, "params": params})
        line = process.stdout.readline()
        if not line:
            raise SystemExit(f"{binary.name} closed stdout before answering {method}")
        reply = json.loads(line)
        expect(f"{method} reply id", reply.get("id"), request_id)
        if "result" not in reply:
            raise SystemExit(f"{method} failed: {reply}")
        return reply["result"]

    try:
        # The server drops queued requests at EOF, so stdin stays open until both replies arrive.
        initialized = request(
            1,
            "initialize",
            {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "waypoint-ci", "version": "0"},
            },
        )
        send({"method": "notifications/initialized"})
        listed = request(2, "tools/list", {})
        process.stdin.close()
        expect("trailing output", process.stdout.read(), b"")
        expect("exit status", process.wait(), 0)
    finally:
        watchdog.cancel()
        process.kill()
        process.wait()
    return initialized, listed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    directory = parser.parse_args().directory.resolve()
    system = "windows" if os.name == "nt" else "linux"
    version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]

    mcp_preview.verify_staged_dir(directory, version=version, system=system)
    mcp_name, broker_name = mcp_preview.binary_names(system)
    initialized, listed = exchange(directory / mcp_name)
    expect("serverInfo", initialized["serverInfo"], {"name": "waypoint-preview", "version": version})
    expect("tools", sorted(tool["name"] for tool in listed["tools"]), EXPECTED_TOOLS)
    print(f"{mcp_name} {version} lists {len(EXPECTED_TOOLS)} synthetic tools beside {broker_name}")


if __name__ == "__main__":
    main()
