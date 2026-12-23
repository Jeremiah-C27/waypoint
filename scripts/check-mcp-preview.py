import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


def check(adapter, mode):
    with subprocess.Popen(
        [adapter], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
    ) as child:
        def request(method, params, notify=False):
            message = dict(jsonrpc="2.0", method=method, params=params)
            if not notify:
                message["id"] = 1
            child.stdin.write(json.dumps(message) + "\n")
            child.stdin.flush()
            if notify:
                return
            line = child.stdout.readline()
            assert "ABCDEF12" not in line and "private-field" not in line
            return json.loads(line)["result"]

        def tool(name, **args):
            result = request("tools/call", dict(name="waypoint_" + name, arguments=args))
            return json.loads(result["content"][0]["text"])

        try:
            request("initialize", {"protocolVersion": "2025-06-18"})
            request("notifications/initialized", {}, True)
            result = tool("request_access", site="fixture_south", check="service_health")
            if mode == "missing":
                assert result["error"] == "broker_unavailable"
            elif mode == "version":
                assert result["error"] == "incompatible_broker"
            else:
                assert result == {"state": "pending", "synthetic": True}
                if mode == "active":
                    assert tool("site_health")["error"] == "denied"
                    assert tool("service_health") == dict(
                        site="fixture_south", check="service_health",
                        synthetic=True, health="unavailable"
                    )
                    request("notifications/cancelled", {"requestId": 1}, True)
                else:
                    assert tool("session_status")["error"] == mode
                assert tool("session_status")["error"] == "no_session"
            child.stdin.close()
            assert child.wait(timeout=5) == 0
        finally:
            if child.poll() is None:
                child.kill()


with tempfile.TemporaryDirectory() as directory:
    adapter = Path(directory) / "waypoint-mcp"
    shutil.copy2(sys.argv[1], adapter)
    check(adapter, "missing")
    broker = adapter.with_name("waypoint-broker")
    for mode in ["version", "expired", "revoked", "denied", "active"]:
        broker.write_text(f"""#!{sys.executable}
import json, sys
for line in sys.stdin:
    op = json.loads(line)["op"]
    reply = dict(version={2 if mode == 'version' else 1}, synthetic=True,
                 seconds_left=10, state="{mode}")
    if op == "pair":
        reply.update(state="pending", pairing="ABCDEF12")
    if op == "read":
        reply.update(health="unavailable", pairing="private-field")
    print(json.dumps(reply), flush=True)
""")
        broker.chmod(0o700)
        check(adapter, mode)
    print("Six synthetic MCP scenarios passed")
