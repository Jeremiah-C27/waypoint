import json
import shutil
import subprocess
import sys
import time
import tempfile
from pathlib import Path


def check(adapter, mode, shutdown=None):
    with subprocess.Popen(
        [adapter], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
    ) as child:
        sequence = 0
        def request(method, params, notify=False):
            nonlocal sequence
            message = dict(jsonrpc="2.0", method=method, params=params)
            if not notify:
                sequence += 1
                message["id"] = sequence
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
                    assert tool("session_status")["state"] == "active"
                    child.stdin.write(json.dumps(dict(jsonrpc="2.0",id=100,method="tools/call",params=dict(name="waypoint_service_health")))+"\n")
                    child.stdin.flush()
                    time.sleep(.02)
                    request("notifications/cancelled", {"requestId": 100}, True)
                    assert tool("session_status")["state"] == "active"
                    if shutdown:
                        child.stdin.write(json.dumps(dict(jsonrpc="2.0",id=101,method="tools/call",params=dict(name="waypoint_service_health")))+"\n")
                        child.stdin.flush()
                        time.sleep(.02)
                        for i in range(17 if shutdown=="overflow" else 1):
                            child.stdin.write(json.dumps(dict(jsonrpc="2.0",id=102+i,method="ping"))+"\n")
                        child.stdin.flush()
                        if shutdown=="eof":
                            child.stdin.close()
                        assert child.wait(timeout=5)==0
                        assert child.stdout.read()==""
                        return
                    tool("release_access")
                    for action in ("site_health", "device_health", "gateway_health",
                                   "connection_health", "route_status"):
                        assert tool("request_access", site="fixture_north", check=action)["state"] == "pending"
                        assert tool("service_health")["error"] == "denied"
                        expected = dict(site="fixture_north", check=action,
                                        synthetic=True, health="unavailable")
                        if action in ("site_health", "device_health", "gateway_health"):
                            expected["observed_at"] = 1700000000
                        assert tool(action) == expected
                        assert tool("release_access")["state"] == "released"
                elif mode == "denied":
                    assert tool("service_health")["error"] == "denied"
                    assert tool("request_access",site="fixture_north",check="site_health")["state"]=="pending"
                    tool("release_access")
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
import json, sys, time
for line in sys.stdin:
    op = json.loads(line)["op"]
    reply = dict(version={2 if mode == 'version' else 1}, synthetic=True,
                 seconds_left=10, state="{mode}")
    if op == "pair":
        reply.update(state="pending", pairing="ABCDEF12")
    if op == "read":
        time.sleep(.1)
        reply.update(health="unavailable", pairing="private-field", observed_at=1700000000)
    print(json.dumps(reply), flush=True)
""")
        broker.chmod(0o700)
        check(adapter, mode)
    check(adapter,"active","eof")
    check(adapter,"active","overflow")
    print("Eight synthetic MCP scenarios passed")
