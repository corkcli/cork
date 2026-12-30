"""Rooms end to end with the real `cork` program: a host and a member, each
its own throwaway home and local server, on this machine's loopback (no
firewall prompt). usage: room_e2e.py <path to cork>"""
import json, os, re, shutil, subprocess, sys, tempfile, time, urllib.error, urllib.parse, urllib.request

CORK = os.path.abspath(sys.argv[1])
root = tempfile.mkdtemp(prefix="cork-room-e2e-")
ok = True


RELAY = {}


def env_for(home):
    return {**os.environ, **RELAY, "HOME": home, "COLLIDE_HOME": home, "CORK_HOME": home, "COLLIDE_NATIVE_INSTALL": "0",
            "COLLIDE_CLAUDE_CLI": "0", "CORK_CLAUDE_CLI": "0", "CORK_ROOM_BIND": "127.0.0.1", "NO_COLOR": "1",
            "GIT_CONFIG_GLOBAL": os.path.join(home, ".gitconfig")}


def cork(home, *args, cwd=None, stdin=None):
    r = subprocess.run([CORK, *args], capture_output=True, text=True, env=env_for(home), cwd=cwd, input=stdin, timeout=60)
    return r.returncode, (r.stdout + r.stderr).strip()


def check(what, cond, detail=""):
    global ok
    print(("PASS  " if cond else "FAIL  ") + what + ("" if cond else f"\n      {detail}"))
    ok = ok and bool(cond)


homes = {}
for who, email in (("relay", "relay@cork.test"), ("host", "kevin@office.test"), ("member", "joe@office.test"), ("remote", "ana@away.test")):
    home = os.path.join(root, who)
    os.makedirs(home)
    subprocess.run(["git", "config", "--file", os.path.join(home, ".gitconfig"), "user.email", email], check=True)
    subprocess.run(["git", "config", "--file", os.path.join(home, ".gitconfig"), "user.name", who.title()], check=True)
    code, out = cork(home, "install")
    check(f"{who}: cork install", code == 0, out)
    homes[who] = home
H, M, R = homes["host"], homes["member"], homes["remote"]


def local_server(home):
    local = os.path.join(home, ".cork", "local")
    return open(os.path.join(local, "port")).read().strip(), open(os.path.join(local, "token")).read().strip()


def rows_on_host():
    port, token = local_server(H)
    req = urllib.request.Request(f"http://127.0.0.1:{port}/local/export", data=json.dumps({"cursor": {}}).encode(),
                                 headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
    answer = json.load(urllib.request.urlopen(req, timeout=5))
    return [(r["kind"], r["payload"].get("user"), r["payload"].get("path")) for repo in answer.get("repos", [])
            if "office-demo" in repo.get("repo_id", "") for r in repo.get("rows", [])]


def report_write(home, session, name, body):
    path = os.path.join(repo, name)
    open(path, "w").write(body)
    event = {"hook_event_name": "PostToolUse", "tool_name": "Write", "session_id": session, "cwd": repo,
             "tool_input": {"file_path": path, "content": body}, "tool_response": {"success": True}}
    return cork(home, "report", cwd=repo, stdin=json.dumps(event))


def arrived(user, name):
    for _ in range(20):
        try:
            if any(u == user and p == name for _, u, p in rows_on_host()):
                return True
        except Exception:
            pass
        time.sleep(0.5)
    return False


try:
    # the relay: a third machine's server stands in for Cork's
    cork(homes["relay"], "status")
    rport, rtoken = local_server(homes["relay"])
    RELAY.update({"CORK_RELAY_URL": f"http://127.0.0.1:{rport}", "CORK_RELAY_TOKEN": rtoken})

    code, out = cork(H, "room", "host", "office")
    check("host: cork room host (held on the relay too)", code == 0 and "code:" in out and "--via relay" in out, out)
    room_code = re.search(r"code:\s+(\S+)", out).group(1)
    addr = re.search(r"--host (\S+)", out)
    print("      code", room_code, "address", addr.group(1) if addr else "(none printed)")

    # a wrong code first: refused, and it costs one try
    wrong = room_code.split("-")[0] + "-acid-acid-acid"
    code, out = cork(M, "room", "join", wrong)
    check("member: a wrong code is refused", code != 0 and ("wrong code" in out or "no room" in out), out)

    # the right one, found by the search (the host answers on the loopback)
    code, out = cork(M, "room", "join", room_code)
    if code != 0 and "no room" in out:
        port = json.load(open(os.path.join(H, ".cork", "local", "room.json"))).get("nameplate")
        status = cork(H, "room", "status")[1]
        hostport = re.search(r"at \S*?:(\d+)", status).group(1)
        code, out = cork(M, "room", "join", room_code, "--host", f"127.0.0.1:{hostport}")
        print("      (the search found nothing; joined by address)")
    check("member: cork room join", code == 0 and "Joined room \"office\"" in out, out)
    code, out = cork(M, "room", "status")
    check("member: cork room status says the room", code == 0 and "In room \"office\"" in out and "report to the room" in out, out)

    # the member's agent writes a file in a repo: the hook reports it into the room
    repo = os.path.join(root, "repo")
    os.makedirs(repo)
    subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
    subprocess.run(["git", "remote", "add", "origin", "https://github.com/acme/office-demo.git"], cwd=repo, check=True)
    path = os.path.join(repo, "billing.py")
    body = "def charge(cents):\n    return cents * 2\n"
    open(path, "w").write(body)
    event = {"hook_event_name": "PostToolUse", "tool_name": "Write", "session_id": "member-s1", "cwd": repo,
             "tool_input": {"file_path": path, "content": body}, "tool_response": {"success": True}}
    code, out = cork(M, "report", cwd=repo, stdin=json.dumps(event))
    check("member: the hook's report ran", code == 0, out)

    # the host's server has it, under the member's name
    local = os.path.join(H, ".cork", "local")
    port = open(os.path.join(local, "port")).read().strip()
    token = open(os.path.join(local, "token")).read().strip()
    seen = []
    for _ in range(20):
        req = urllib.request.Request(f"http://127.0.0.1:{port}/local/export", data=json.dumps({"cursor": {}}).encode(),
                                     headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
        try:
            answer = json.load(urllib.request.urlopen(req, timeout=5))
            seen = [(r["kind"], r["payload"].get("user"), r["payload"].get("path")) for repo in answer.get("repos", [])
                    if "office-demo" in repo.get("repo_id", "") for r in repo.get("rows", [])]
        except Exception as e:
            seen = [("error", str(e), "")]
        if any(user == "joe@office.test" and path == "billing.py" for _, user, path in seen):
            break
        time.sleep(0.5)
    seen_ok = any(user == "joe@office.test" and path == "billing.py" for _, user, path in seen)
    check("host: the member's write is on the host's server, as the member", seen_ok, json.dumps(seen)[:400])

    # the member's Corkboard: the host's dashboard API through the member's
    # tunnel, with the key the host gave it (the room file keeps both)
    member_room = json.load(open(os.path.join(M, ".cork", "local", "room.json")))
    def board_api(method, path, body=None):
        req = urllib.request.Request(f"http://127.0.0.1:{member_room['port']}{path}", method=method,
                                     data=None if body is None else json.dumps(body).encode(),
                                     headers={"Authorization": f"Bearer {member_room['token']}", "Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=10) as r:
                return r.status, json.loads(r.read() or b"null")
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b"null")
    status, me = board_api("GET", "/api/me")
    check("member: Corkboard signs in to the host's server as the member", status == 200 and me.get("email") == "joe@office.test", me)
    ws = me.get("workspace", "")
    status, members = board_api("GET", f"/api/workspaces/{ws}/members")
    people = sorted((m.get("email"), m.get("role")) for m in members.get("members", []))
    check("member: the room's people are the workspace's members", ("joe@office.test", "member") in people and ("kevin@office.test", "owner") in people, members)
    status, activity = board_api("GET", f"/api/activity/{urllib.parse.quote('github.com/acme/office-demo', safe='')}?workspace={ws}")
    check("member: the repo's live view reads through the tunnel", status == 200 and activity.get("repo_id") == "github.com/acme/office-demo", activity)
    status, put = board_api("PUT", f"/api/workspaces/{ws}/board/joe-note",
                            {"kind": "note", "x": 10, "y": 20, "text": "on billing", "origin": {"repo": "github.com/acme/office-demo", "branch": "main"}})
    host_port, host_token = local_server(H)
    req = urllib.request.Request(f"http://127.0.0.1:{host_port}/api/workspaces/{ws}/board", headers={"Authorization": f"Bearer {host_token}"})
    on_host = [i.get("id") for i in json.load(urllib.request.urlopen(req, timeout=5)).get("items", [])]
    check("member: a note put on the Board is on the host's Board", status == 200 and "joe-note" in on_host, (put, on_host))

    # a member away from the network: through the relay, never the LAN
    code, out = cork(R, "room", "join", room_code, "--via", "relay")
    check("remote: cork room join --via relay", code == 0 and "through Cork's relay" in out, out)
    code, out = report_write(R, "remote-s1", "away.py", "def away():\n    return 1\n")
    check("remote: its write reaches the host through the relay, as itself", code == 0 and arrived("ana@away.test", "away.py"), rows_on_host())

    # the LAN member leaves the office: same room, now through the relay
    code, out = cork(M, "comms", "relay")
    check("member: cork comms relay", code == 0 and "through Cork's relay" in out, out)
    code, out = cork(M, "room", "status")
    check("member: status says the relay", "through Cork's relay" in out, out)
    code, out = report_write(M, "member-s1", "later.py", "def later():\n    return 2\n")
    check("member: its next write arrives through the relay", code == 0 and arrived("joe@office.test", "later.py"), rows_on_host())
    code, out = cork(M, "comms", "auto")
    check("member: cork comms auto", code == 0, out)

    code, out = cork(M, "comms", "cloud")
    check("member: cork comms cloud needs a sign-in first", code != 0 and "signed in" in out, out)
    code, out = cork(M, "comms")
    check("member: cork comms says the room", "report to the room" in out, out)

    cork(R, "room", "leave")
    code, out = cork(M, "room", "leave")
    check("member: cork room leave", code == 0 and "Left room" in out, out)
    code, out = cork(H, "room", "close")
    check("host: cork room close", code == 0 and "Closed room" in out, out)
finally:
    for home in homes.values():
        subprocess.run(["pkill", "-f", f"{home}/.cork/bin/cork local"])
    shutil.rmtree(root, ignore_errors=True)

print("ALL PASS" if ok else "FAILED")
sys.exit(0 if ok else 1)
