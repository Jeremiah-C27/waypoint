"""Read and operate WiFiman's Teleport picker through the local AT-SPI bus."""
import json
import os
import sys
import time

try:
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi as A
except (ImportError, ValueError):
    print('{"error":"accessibility"}')
    sys.exit(0)


class Problem(Exception):
    pass


def children(node):
    count = node.get_child_count()
    if count > 4097:
        raise Problem("controls")
    for i in range(count):
        child = node.get_child_at_index(i)
        if child and child.get_role() != A.Role.PASSWORD_TEXT:
            yield child


def tree(node, depth=12):
    if depth:
        for child in children(node):
            yield child
            yield from tree(child, depth - 1)


def one(items, error="controls"):
    values = list(items)
    if len(values) != 1:
        raise Problem(error)
    return values[0]


def text(node):
    if node.get_role() == A.Role.PASSWORD_TEXT:
        return ""
    if node.get_text_iface():
        return (A.Text.get_text(node, 0, -1) or "").strip("\ufffc \n")
    return node.get_name() or ""


def showing(node):
    return node.get_state_set().contains(A.StateType.SHOWING)


def invoke(node):
    if not node.get_action_iface() or node.get_n_actions() != 1 or not node.do_action(0):
        raise Problem("controls")


def desktop(req):
    matches = []
    for app in children(A.get_desktop(0)):
        if app.get_name() not in ("wifiman-desktop", "wi-fiman-desktop"):
            continue
        pid = app.get_process_id()
        exe = os.path.realpath("/proc/%d/exe" % pid)
        if os.path.basename(exe) not in ("wifiman-desktop", "wi-fiman-desktop"):
            continue
        if not req["path"].endswith(".desktop") and exe != os.path.realpath(req["path"]):
            continue
        with open("/proc/%d/stat" % pid, encoding="utf-8") as stat:
            stamp = stat.read().rsplit(")", 1)[1].split()[19]
        for frame in children(app):
            if frame.get_role() == A.Role.FRAME and frame.get_name() == "WiFiman Desktop":
                matches.append((frame, "%s-%s" % (pid, stamp)))
    frame, instance = one(matches, "closed")
    document = one(n for n in tree(frame) if n.get_role() == A.Role.DOCUMENT_WEB
                   and n.get_name() == "WiFiman Desktop" and showing(n))
    return document, instance


def controls(document, previous):
    nodes = list(tree(document))
    actions = [n for n in nodes if n.get_role() == A.Role.PUSH_BUTTON
               and n.get_name() in ("Connect", "Disconnect") and showing(n)]
    labels = [text(n) for n in nodes if n.get_role() in (A.Role.STATIC, A.Role.SECTION,
              A.Role.HEADING, A.Role.LABEL, A.Role.PARAGRAPH) and n.get_child_count() == 0 and showing(n)]
    if not actions:
        if not any(label.startswith(("Connecting", "Disconnecting")) for label in labels):
            raise Problem("setup")
        return "changing", None, None, None, None
    button = one(actions)
    state = "changing"
    if button.get_state_set().contains(A.StateType.ENABLED):
        if button.get_name() == "Connect" and "Connected" not in labels and not any(
                label.startswith(("Connecting", "Disconnecting")) for label in labels):
            state = "disconnected"
        elif button.get_name() == "Disconnect" and labels.count("Connected") == 1:
            state = "connected"
    selectors = []
    for box in nodes:
        if box.get_role() != A.Role.LIST_BOX or not showing(box):
            continue
        parts = list(tree(box, 2))
        inputs = [n for n in parts if n.get_role() in (A.Role.ENTRY, A.Role.TEXT)
                  and n.get_attributes().get("tag") == "input"]
        if len(inputs) == 1:
            idx = parts.index(inputs[0])
            after = [n for n in parts[idx + 1:] if n.get_role() == A.Role.PUSH_BUTTON
                     and n.get_name() != "Add New"]
            selectors.append((box, inputs[0], after[0] if len(after) == 1 else None))
    if selectors:
        selector, entry, arrow = one(selectors)
        current = A.Text.get_text(entry, 0, -1) or None
        return state, current, selector, arrow, button
    known = (previous or {}).get("sites") or []
    names = [s for s in labels if s in known and s != "Connected"]
    return state, names[0] if len(names) == 1 else None, None, None, button


def options(selector):
    if selector:
        boxes = [n for n in tree(selector, 2) if n.get_role() == A.Role.LIST_BOX and showing(n)]
        if boxes:
            return one(boxes)
    return None


def site_rows(box):
    for row in children(box):
        if row.get_role() == A.Role.PUSH_BUTTON and row.get_name() == "Add New":
            continue
        members = list(tree(row, 3))
        if any(n.get_role() == A.Role.PUSH_BUTTON and n.get_name() == "Add New" for n in members):
            continue
        name = text(row)
        if not name:
            name = one(t for t in (text(n) for n in members if n.get_role() not in
                                   (A.Role.IMAGE, A.Role.ICON)) if t)
        if row.get_role() not in (A.Role.SECTION, A.Role.LIST_ITEM, A.Role.PANEL) or not name:
            raise Problem("controls")
        yield name, row


def picker(view, req):
    _, selected, selector, arrow, _ = view
    if not selector or not arrow:
        raise Problem("setup")
    if options(selector):
        raise Problem("busy")
    selecting = False
    try:
        invoke(arrow)
        for _ in range(20):
            time.sleep(.1)
            box = options(selector)
            if box:
                break
        if not box:
            raise Problem("controls")
        time.sleep(.15)
        rows = list(site_rows(box))
        names = [name for name, _ in rows]
        if req["action"] == "connect":
            if names != req["previous"]["sites"]:
                raise Problem("changed")
            target = one((n for name, n in rows if name == req["target"]), "ambiguous")
            if selected != req["target"]:
                invoke(target)
                selecting = True
        return names
    finally:
        if not selecting and options(selector):
            invoke(arrow)
            time.sleep(.25)


def wait_selection(document, previous, target):
    # A row may update the input asynchronously or replace the selector.
    # Re-read it without ever issuing a second selection or VPN action.
    until = time.monotonic() + 3
    dismissed = False
    while time.monotonic() < until:
        time.sleep(.1)
        try:
            state, selected, selector, arrow, _ = controls(document, previous)
            expanded = options(selector)
        except Problem as exc:
            if str(exc) == "setup":
                continue
            raise
        if state == "connected" or selected not in (None, previous.get("selected"), target):
            raise Problem("changed")
        if expanded and arrow and not dismissed:
            invoke(arrow)
            dismissed = True
        elif not expanded and state == "disconnected" and selected == target:
            return
    raise Problem("selection")


def run(req):
    document, instance = desktop(req)
    action = req["action"]
    previous = req.get("previous") or {}
    if previous.get("instance") != instance:
        previous = {}
    try:
        view = controls(document, previous)
    except Problem as e:
        if action != "list" or str(e) != "setup":
            raise
        tab = one((n for n in tree(document) if n.get_role() in (A.Role.PAGE_TAB, A.Role.SECTION,
                  A.Role.PUSH_BUTTON) and showing(n) and text(n) == "Teleport"), "setup")
        invoke(tab)
        time.sleep(.5)
        view = controls(document, previous)
    state, selected = view[:2]
    sites = None
    if action == "list" and state == "disconnected":
        sites = picker(view, req)
        now = controls(document, previous)
        if now[:2] != view[:2] or options(now[2]):
            raise Problem("changed")
    elif action in ("connect", "disconnect"):
        target = req.get("target")
        if not target or state != previous.get("state") or selected != previous.get("selected"):
            raise Problem("changed")
        if action == "connect" and state == "disconnected":
            sites = picker(view, req)
            wait_selection(document, previous, target)
            wanted = "connected"
        elif action == "disconnect" and state == "connected":
            wanted = "disconnected"
        else:
            raise Problem("changed")
        now = controls(document, previous)
        if now[:2] != (state, target) or options(now[2]):
            raise Problem("changed")
        try:
            invoke(now[4])
            until = time.monotonic() + 17
            while time.monotonic() < until:
                time.sleep(.35)
                try:
                    state, selected = controls(document, previous)[:2]
                except Problem:
                    continue
                if state == wanted and (wanted == "disconnected" or selected == target):
                    break
            else:
                raise Problem("unconfirmed")
        except Exception:
            raise Problem("unconfirmed") from None
    return dict(instance=instance, state=state, selected=selected, sites=sites)


try:
    A.init()
    reply = run(json.loads(sys.stdin.buffer.read()))
except Problem as exc:
    reply = {"error": str(exc)}
except Exception:
    reply = {"error": "controls"}
print(json.dumps(reply))
