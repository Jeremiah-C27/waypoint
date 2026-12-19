#!/usr/bin/env python3
"""Synthetic UniFi-style IF-MIB for the isolated Net-SNMP desktop tests.

Net-SNMP owns the encrypted transport. This pass_persist process only answers
get/getnext on a fixed table. There is no connection to a physical switch.
"""
import bisect
import sys
import time

BASE = (1, 3, 6, 1, 2, 1)
IF = BASE + (2, 2, 1)
IFX = BASE + (31, 1, 1, 1)
BRIDGE = BASE + (17, 1, 4, 1, 2)
PVID = BASE + (17, 7, 1, 4, 5, 1, 1)
DUPLEX = BASE + (10, 7, 2, 1, 19)
POWER = BASE + (105, 1, 3, 1, 1)
rows = {}
start = time.monotonic()


def counter(port, direction):
    def read():
        seconds = time.monotonic() - start
        rate = (port * 1543 + direction * 6101) % 21000
        if port > 48:
            rate *= 70
        return int((seconds + 60) * rate * 125) % 2**32
    return read


def port(number, index, name, label, kind=6):
    disabled = number in (6, 19, 32, 38)
    up = not disabled and number not in (3, 8, 10, 11, 15, 21, 25, 28, 29, 34, 41, 46, 51)
    speed = 10000 if number > 48 else (2500 if number % 5 == 0 else 1000)
    rows[IF + (1, index)] = "integer", index
    rows[IF + (2, index)] = "string", name
    rows[IF + (3, index)] = "integer", kind
    rows[IF + (4, index)] = "integer", 1500
    rows[IF + (5, index)] = "gauge", min(speed * 1000000, 4294967295) if up else 0
    rows[IF + (6, index)] = "octet", f"02 00 00 00 01 {number:02x}"
    rows[IF + (7, index)] = "integer", 2 if disabled else 1
    rows[IF + (8, index)] = "integer", 1 if up else 2
    rows[IF + (9, index)] = "timeticks", 0
    for direction, column in enumerate((10, 16)):
        rows[IF + (column, index)] = "counter", counter(number, direction) if up else 0
        rows[IF + (column + 3, index)] = "counter", 0
        rows[IF + (column + 4, index)] = "counter", 0
    if number == 7:
        rows[IF + (14, index)] = "counter", lambda: 3 + int(time.monotonic() - start)
    rows[IFX + (1, index)] = "string", name
    rows[IFX + (15, index)] = "gauge", speed if up else 0
    rows[IFX + (17, index)] = "integer", 1 if kind == 6 else 2
    if label:
        rows[IFX + (18, index)] = "string", label
    rows[IFX + (19, index)] = "timeticks", 0
    if kind == 6:
        rows[DUPLEX + (index,)] = "integer", 3 if up else 1
        rows[BRIDGE + (number + 80,)] = "integer", index
        if number != 48:
            rows[PVID + (number + 80,)] = "gauge", 10 if number <= 20 else 20


labels = {1: "Lobby AP", 2: "Reception", 3: "Spare", 4: "Office AP",
          5: "Studio", 7: "Front desk", 9: "Print room", 12: "Access point",
          24: "Workshop", 49: "Core uplink", 50: "Storage", 52: "Backup uplink"}
for n in range(1, 53):
    family = "GigabitEthernet" if n <= 48 else "SFP+"
    port(n, 1000000 + n, f"{family} 1/{n}", labels.get(n))
port(53, 2010003, "lag3", "Aggregation", 161)
port(54, 3010001, "VLAN 10", "Management", 135)
rows[POWER + (2, 1)] = "gauge", 400
rows[POWER + (4, 1)] = "gauge", 117

# PortList bit 0 represents bridge port 1 in the high bit of the first
# octet. Deliberately use a third numbering scheme for bridge ports.
def bitmap(members):
    bits = bytearray(17)
    for member in members:
        bridge_bit = member + 80 - 1
        bits[bridge_bit // 8] |= 0x80 >> (bridge_bit % 8)
    return " ".join(f"{b:02x}" for b in bits)


for vlan, name, native, tagged in [
        (10, "Staff", set(range(1, 21)), {49, 52}),
        (20, "Voice", set(range(21, 53)), {1}),
        (300, "Guests", set(), {1, 4, 49, 52})]:
    rows[BASE + (17, 7, 1, 4, 3, 1, 1, vlan)] = "string", name
    rows[BASE + (17, 7, 1, 4, 2, 1, 4, 0, vlan)] = "octet", bitmap(native | tagged)
    rows[BASE + (17, 7, 1, 4, 2, 1, 5, 0, vlan)] = "octet", bitmap(native)

LAG = (1, 2, 840, 10006, 300, 43, 1, 2, 1, 1)
for jack, group, actor, partner in [(49, 2010003, "bc", "3c"), (50, 2010003, "3c", "3c"),
                                    (52, 0, "a2", "00")]:
    rows[LAG + (13, 1000000 + jack)] = "integer", group
    rows[LAG + (21, 1000000 + jack)] = "octet", actor
    rows[LAG + (23, 1000000 + jack)] = "octet", partner
# The test adapter is learned on bridge 129, physical jack 49.
for column, value in [(2, 129), (3, 3)]:
    rows[BASE + (17, 4, 3, 1, column, 2, 0, 0, 0, 0, 49)] = "integer", value
# A shared forwarding database is independent of the VLAN number.
for tag in (10, 300):
    rows[BASE + (17, 7, 1, 4, 2, 1, 3, 0, tag)] = "gauge", 5044
for last_octet, bridge in [(2, 82), (49, 129)]:
    for column, value in [(2, bridge), (3, 3)]:
        rows[BASE + (17, 7, 1, 2, 2, 1, column, 5044, 2, 0, 0, 0, 0, last_octet)] = "integer", value
if sys.argv[1:] == ["pro48"]:
    # A second layout based on FASTPATH-style UniFi interface names. This
    # agent deliberately does not expose dot3adAggPortAttachedAggID.
    rows.clear()
    for n in range(1, 53):
        port(n, n, f"0/{n}", labels.get(n))
        rows[IF + (2, n)] = "string", f"Slot: 0 Port: {n} " + ("SFP+" if n > 48 else "Gigabit")
    for n in range(1, 5):
        port(52 + n, 65 + n, f"3/{n}", None, 1)
        rows[IF + (2, 65 + n)] = "string", f" Link Aggregate {n}"
    rows[IF + (7, 69)] = rows[IF + (8, 69)] = "integer", 2
    rows[IF + (8, 68)] = "integer", 2
    port(57, 110, "VLAN 10", "Management", 135)
    # Parent, child. Ignore inactive, zero boundary, and VLAN stack rows.
    for parent, child, status in [(0, 66, 1), (1, 0, 1), (66, 49, 1),
                                  (66, 50, 1), (66, 51, 2), (110, 2, 1), (110, 66, 1)]:
        rows[BASE + (31, 1, 2, 1, 3, parent, child)] = "integer", status
    fastpath = (1, 3, 6, 1, 4, 1, 4413, 1, 1, 1, 2, 2, 3, 1, 4)
    rows[fastpath + (67, 51)] = "integer", 2
    # The active-state column is absent for the other member. A mismatched
    # port value on a third row must never make port 2 a member.
    for jack, value in [(51, 51), (52, 52), (2, 99)]:
        rows[fastpath[:-1] + (2, 67, jack)] = "integer", value
    # The actor port numbers differ from both ifIndex and bridge number.
    for jack, actor in [(45, 1), (46, 10)]:
        rows[LAG + (14, jack)] = "integer", actor
    rows[(1, 2, 840, 10006, 300, 43, 1, 1, 2, 1, 1, 68)] = "octet", "80 40"
    # One bridge row represents both member ports.
    for jack in (49, 50):
        del rows[BRIDGE + (jack + 80,)]
    rows[BRIDGE + (133,)] = "integer", 66
    rows[PVID + (133,)] = "gauge", 20
    for column, members in [(4, {53}), (5, {53})]:
        rows[BASE + (17, 7, 1, 4, 2, 1, column, 0, 20)] = "octet", bitmap(members)
    # Separate one-gigabit uplinks can advertise LACP capabilities, have
    # a selected ID, or share a placeholder. None proves a working pair.
    for group in range(70, 76):
        port(group, group, f"3/{group - 65}", None, 161)
    for group, jacks in [(70, [1]), (71, [9, 12]), (72, [13, 14]),
                         (73, [16, 17]), (74, [22, 23]), (75, [26, 27])]:
        for jack in jacks:
            rows[BASE + (31, 1, 2, 1, 3, group, jack)] = "integer", 1
    rows[IFX + (18, 1)] = "string", "Downstream switch"
    for jack in (2, 4):
        rows[fastpath + (7, jack)] = "integer", 1  # 7 is another physical jack
    rows[(1, 2, 840, 10006, 300, 43, 1, 1, 1, 1, 5, 71)] = "integer", 2
    rows[LAG + (24, 13)] = "integer", 2
    for jack in (1, 16, 17, 22, 23, 26, 27):
        rows[LAG + (21, jack)] = "octet", "bc"
        rows[LAG + (23, jack)] = "octet", "3c"
        rows[LAG + (5, jack)] = "integer", 42
        rows[LAG + (9, jack)] = "octet", "02 10 20 30 40 " + ("22" if jack == 17 else "11")
        rows[LAG + (11, jack)] = "integer", 20 if jack == 27 else 10
    rows[LAG + (21, 18)] = "octet", "a2"
    for jack in (21, 24):
        rows[LAG + (12, jack)] = "integer", 69
keys = sorted(rows)

while True:
    request = sys.stdin.readline().strip()
    if not request:
        break
    if request == "PING":
        print("PONG", flush=True)
        continue
    if request not in {"get", "getnext"}:
        break
    oid = tuple(map(int, sys.stdin.readline().strip().strip(".").split(".")))
    if request == "getnext":
        i = bisect.bisect_right(keys, oid)
        oid = keys[i] if i < len(keys) else ()
    if oid not in rows:
        print("NONE", flush=True)
        continue
    datatype, value = rows[oid]
    print("." + ".".join(map(str, oid)), datatype,
          value() if callable(value) else value, sep="\n", flush=True)
