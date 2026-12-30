"""The free version, end to end, the way a person gets it.

`collide install` in a throwaway home, then three agent sessions in two
git repos played through the exact hook commands it wrote into
~/.claude/settings.json (by bash; Git Bash on Windows), against the local
server it started. Checks that agents in one repo hear each other's renames
(a delta and a lint finding), that a message naming one's code arrives
once at that agent, that the other repo hears nothing, that the machine
hooks stand down in a repo still on the retired per-repo setup and take
over once `collide migrate` retires it, that Corkboard reads the dashboard's
API off the local server with the machine's key (and its message reaches an
agent), and that status and the daily summary report the savings.

usage: python scripts/free_smoke.py <cork binary>   (cargo build --release in free/)
"""
import json, os, shutil, subprocess, sys, tempfile, time
from pathlib import Path

COLLIDE = str(Path(sys.argv[1]).resolve())


def bash() -> str:
    """Git Bash on Windows (never WSL's), bash elsewhere: what Claude Code runs hooks with."""
    if os.name == "nt":
        for candidate in (r"C:\Program Files\Git\bin\bash.exe", r"C:\Program Files\Git\usr\bin\bash.exe"):
            if os.path.exists(candidate):
                return candidate
    return shutil.which("bash") or "bash"

home = Path(tempfile.mkdtemp(prefix="free-home-"))
env = {**os.environ, "HOME": str(home), "COLLIDE_HOME": str(home), "COLLIDE_NATIVE_INSTALL": "0", "COLLIDE_CLAUDE_CLI": "0"}
for k in ("COLLIDE_SERVER_URL", "COLLIDE_TOKEN", "COLLIDE_REPO_ID", "CLAUDE_PROJECT_DIR"):
    env.pop(k, None)

def sh(cmd, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, env=env, **kw)

# Codex and Cursor are on this machine too: install covers them as well
(home / ".codex").mkdir(parents=True, exist_ok=True)
(home / ".cursor").mkdir(parents=True, exist_ok=True)
out = sh([COLLIDE, "install"])
print(out.stdout.strip()); assert out.returncode == 0, out.stderr
settings = json.loads((home / ".claude" / "settings.json").read_text())["hooks"]
# where the install put the program: ~/.cork/bin/cork on a new machine
PROG = home / ".cork" / "bin" / ("cork.exe" if os.name == "nt" else "cork")
assert PROG.exists(), f"install left no program at {PROG}"

def repo(name, origin, files):
    d = home / "code" / name
    d.mkdir(parents=True)
    sh(["git", "init", "-q", str(d)])
    sh(["git", "-C", str(d), "remote", "add", "origin", origin])
    for rel, body in files.items():
        (d / rel).parent.mkdir(parents=True, exist_ok=True)
        (d / rel).write_text(body)
    g = ["git", "-C", str(d), "-c", "user.email=me@example.com", "-c", "user.name=me"]
    sh(g + ["add", "-A"]); sh(g + ["commit", "-qm", "init"])
    return d

api = repo("api", "git@github.com:acme/api.git", {
    "billing.py": "def total(orders):\n    \"\"\"Sum of paid orders, in cents.\"\"\"\n    return sum(o.cents for o in orders)\n",
    "checkout.py": "from billing import total\n\ndef charge(cart):\n    return total(cart.orders)\n"})
web = repo("web", "https://github.com/acme/web.git", {"app.py": "def render():\n    return 'hi'\n"})

TRANSCRIPTS = {}
def transcript(session):
    if session not in TRANSCRIPTS:
        path = home / f"{session}.jsonl"
        line = {"type": "assistant", "uuid": f"u-{session}", "message": {"model": "claude-opus-5", "id": f"m-{session}",
                "usage": {"input_tokens": 1200, "output_tokens": 300, "cache_read_input_tokens": 60000, "cache_creation_input_tokens": 2000}}}
        path.write_text(json.dumps(line) + "\n")
        TRANSCRIPTS[session] = str(path)
    return TRANSCRIPTS[session]

def fire(event, root, session, tool="", **payload):
    body = {"session_id": session, "cwd": str(root), "hook_event_name": event, "transcript_path": transcript(session), **payload}
    outs = []
    for entry in settings[event]:
        m = entry.get("matcher")
        if m and tool and tool not in m.split("|"):
            continue
        for h in entry["hooks"]:
            r = subprocess.run([bash(), "-c", h["command"]], input=json.dumps(body), capture_output=True, text=True,
                               env={**env, "CLAUDE_PROJECT_DIR": str(root)}, cwd=root, timeout=60)
            outs.append((r.returncode, r.stdout.strip(), r.stderr.strip()))
    return outs

def ctx(outs):
    texts = []
    for code, out, err in outs:
        assert code in (0, 2), (code, out, err)
        for line in out.splitlines():
            try:
                texts.append(json.loads(line).get("hookSpecificOutput", {}).get("additionalContext", ""))
            except Exception:
                texts.append(line)
    return "\n".join(t for t in texts if t)

t0 = time.time()
a = ctx(fire("SessionStart", api, "agent-A", source="startup"))
print(f"\n[A session start {time.time()-t0:.1f}s]\n", a[:400])
b = ctx(fire("SessionStart", api, "agent-B", source="startup"))
w = ctx(fire("SessionStart", web, "agent-W", source="startup"))

# B is already at work: its first call starts its cursor
ctx(fire("PostToolUse", api, "agent-B", tool="Read", tool_name="Read",
         tool_input={"file_path": str(api / "checkout.py")}, tool_response={}))
# A reads billing.py (the Edit tool requires it), then renames total -> grand_total
ctx(fire("PostToolUse", api, "agent-A", tool="Read", tool_name="Read",
         tool_input={"file_path": str(api / "billing.py")}, tool_response={}))
# A renames total -> grand_total (same body) and reports the write
(api / "billing.py").write_text("def grand_total(orders):\n    \"\"\"Sum of paid orders, in cents.\"\"\"\n    return sum(o.cents for o in orders)\n")
print("\n[A write]", ctx(fire("PostToolUse", api, "agent-A", tool="Write", tool_name="Write",
                                 tool_input={"file_path": str(api / "billing.py")}, tool_response={}))[:300])
# B reads billing.py: the delta about A's rename
br = ctx(fire("PostToolUse", api, "agent-B", tool="Read", tool_name="Read",
              tool_input={"file_path": str(api / "billing.py")}, tool_response={}))
print("\n[B read, after A's rename]\n", br[:700])
# B asks about checkout
bp = ctx(fire("UserPromptSubmit", api, "agent-B", prompt="make charge in checkout.py apply a discount"))
print("\n[B prompt briefing]\n", bp[:900])
# B writes checkout.py still calling total: the rename is flagged for it
(api / "checkout.py").write_text("from billing import total\n\ndef charge(cart, discount=0):\n    return total(cart.orders) - discount\n")
bw = ctx(fire("PostToolUse", api, "agent-B", tool="Write", tool_name="Write",
              tool_input={"file_path": str(api / "checkout.py")}, tool_response={}))
print("\n[B write, still using total]\n", bw[:900])
assert "grand_total" in (br + bp + bw), "B must hear about A's rename"
# B tells the others something, through the gate's rewrite, as an agent would;
# a message that names code goes to the agents on it (hooks v75), so it
# names billing.py, which A wrote
cmd = f"{PROG.as_posix()} message 'heads up: I am adding a discount to charge, on top of billing.py'"
pre = fire("PreToolUse", api, "agent-B", tool="Bash", tool_name="Bash", tool_input={"command": cmd})
rewritten = json.loads(pre[0][1])["hookSpecificOutput"]["updatedInput"]["command"]
print("\n[B message command, rewritten]", rewritten[:90])
sent = subprocess.run([bash(), "-c", rewritten], capture_output=True, text=True, env=env, cwd=api)
print("[B message]", sent.stdout.strip(), sent.stderr.strip())
# A hears it on its next read
ar = ctx(fire("PostToolUse", api, "agent-A", tool="Read", tool_name="Read",
              tool_input={"file_path": str(api / "checkout.py")}, tool_response={}))
print("\n[A read, after B's message]\n", ar[:700])
assert "discount" in ar, "A must receive B's message"
again = ctx(fire("PostToolUse", api, "agent-A", tool="Read", tool_name="Read",
                 tool_input={"file_path": str(api / "checkout.py")}, tool_response={}))
assert "discount" not in again, "a message is told once"
# a message taken back before anyone reads it never arrives
def b_runs(command):
    pre = fire("PreToolUse", api, "agent-B", tool="Bash", tool_name="Bash", tool_input={"command": command})
    rewritten = json.loads(pre[0][1])["hookSpecificOutput"]["updatedInput"]["command"]
    return subprocess.run([bash(), "-c", rewritten], capture_output=True, text=True, env=env, cwd=api)
sent = b_runs(f"{PROG.as_posix()} message 'scrap that: billing.py stays as it is'")
assert "--retract" in sent.stdout, sent.stdout
back = b_runs(f"{PROG.as_posix()} message --retract last")
print("[B takes it back]", back.stdout.strip(), back.stderr.strip()[-200:])
assert "taken back before anyone read it" in back.stdout, back.stdout
later = ctx(fire("PostToolUse", api, "agent-A", tool="Read", tool_name="Read",
                 tool_input={"file_path": str(api / "billing.py")}, tool_response={}))
assert "scrap that" not in later, "a message taken back unread never arrives"
# an agent's own harness process: a command the gate could not stamp
# (here a `cd` first) is still signed by the agent that ran it
if os.name != "nt":
    child = (
        "import json, subprocess, sys\n"
        "hook, body, cmd, cwd = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]\n"
        "subprocess.run([sys.argv[5], '-c', hook], input=body, capture_output=True, text=True, cwd=cwd)\n"
        "r = subprocess.run([sys.argv[5], '-c', cmd], capture_output=True, text=True, cwd=cwd)\n"
        "print(r.stdout.strip(), r.stderr.strip())\n"
    )
    hook = next(h["command"] for e in settings["PreToolUse"] for h in e["hooks"])
    body = json.dumps({"session_id": "agent-B", "cwd": str(api), "hook_event_name": "PreToolUse", "tool_name": "Read",
                       "tool_input": {"file_path": str(api / "billing.py")}, "transcript_path": transcript("agent-B")})
    unstamped = f"cd {api.as_posix()}\n{PROG.as_posix()} message 'refund tile -> reuse billing.total'"
    out = subprocess.run([sys.executable, "-c", child, hook, body, unstamped, str(api), bash()], capture_output=True, text=True,
                         env={**env, "CLAUDE_PROJECT_DIR": str(api)}, cwd=api)
    print("\n[B unstamped message]", out.stdout.strip(), out.stderr.strip()[-300:])
    heard = ctx(fire("PostToolUse", api, "agent-A", tool="Read", tool_name="Read",
                     tool_input={"file_path": str(api / "billing.py")}, tool_response={}))
    print("[A hears]", heard[:400])
    assert "refund tile" in heard and "from local" not in heard, "an unstamped message is signed by its agent"

# the MCP tools: each tool's config starts `cork mcp`, which serves the
# local server's tools over stdio
cursor_mcp = json.loads((home / ".cursor" / "mcp.json").read_text())["mcpServers"]["cork"]
assert cursor_mcp["args"] == ["mcp"], cursor_mcp
assert "[mcp_servers.cork]" in (home / ".codex" / "config.toml").read_text()
assert json.loads((home / ".claude.json").read_text())["mcpServers"]["cork"]["command"] == cursor_mcp["command"]
rpc = [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {},
                                                                   "clientInfo": {"name": "smoke", "version": "1"}}},
    {"jsonrpc": "2.0", "method": "notifications/initialized"},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
    {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "get_symbol",
                                                                  "arguments": {"repo_id": "github.com/acme/api", "path": "billing.py"}}},
]
served = subprocess.run([cursor_mcp["command"], *cursor_mcp["args"]], input="\n".join(json.dumps(m) for m in rpc) + "\n",
                        capture_output=True, text=True, env={**env, **cursor_mcp.get("env", {})}, cwd=api, timeout=60)
replies = {m.get("id"): m for m in (json.loads(l) for l in served.stdout.splitlines() if l.strip())}
names = [t["name"] for t in replies.get(2, {}).get("result", {}).get("tools", [])]
print("\n[MCP tools]", len(names), names[:8], served.stderr.strip()[-300:])
assert "get_symbol" in names, served.stdout[-800:]
symbol = json.dumps(replies.get(3, {}).get("result", {}))
print("[MCP get_symbol billing.py]", symbol[:300])
assert "grand_total" in symbol, "the MCP tools read the same map the hooks built"

# a session's first prompt hears where its repo stands, in one line (other
# agents here now, the day's edits, collisions, messages), once; never that
# Cork is installed or on
first = ctx(fire("UserPromptSubmit", api, "agent-OPEN", prompt="carry on with the checkout work"))
assert "Cork in api:" in first and "installed" not in first, first[:400]
again = ctx(fire("UserPromptSubmit", api, "agent-OPEN", prompt="and the tests"))
assert "Cork in api:" not in again, "told once"
started = ctx(fire("UserPromptSubmit", api, "agent-A", prompt="next step"))
assert "Cork in api:" in started and "installed" not in started, started[:400]
print("\n[status line] once per session, at its first prompt:", first[first.index("Cork in api:"):][:200])

# a chained command is left alone
chained = fire("PreToolUse", api, "agent-B", tool="Bash", tool_name="Bash",
               tool_input={"command": cmd + " && rm -rf /tmp/nothing"})
assert all("updatedInput" not in out for _, out, _ in chained), "a chained command is never rewritten"

# W in the other repo hears nothing of api
wp = ctx(fire("UserPromptSubmit", web, "agent-W", prompt="change render in app.py"))
print("\n[W prompt briefing]\n", wp[:500])
assert "grand_total" not in wp and "billing" not in wp, "the web repo must not hear about api"

# a repo still on the retired per-repo setup (its own hooks, wired from its
# settings, runnable, configured): the machine hooks stand down, or every
# event would be handled twice
own = repo("own", "git@github.com:acme/own.git", {
    "x.py": "def x():\n    return 1\n",
    ".claude/settings.json": '{"hooks": {"Stop": [{"hooks": [{"command": ".collide/bin/collide-hook report"}]}]}}\n',
    ".collide/report_hook.py": "# the retired per-repo reporter\n",
    ".collide/config.json": '{"server_url": "https://mcp.corkcli.com", "repo_id": "github.com/acme/own", "verify": "true"}\n'})
o = fire("SessionStart", own, "agent-O", source="startup")
print("\n[own repo]", o)
assert all(out == "" for _, out, _ in o), "machine hooks must stay silent in a repo that runs its own"
# `collide migrate` retires that setup and stages the change; the repo's own
# choices (verify) stay, and the machine's hooks take over
mig = sh([str(PROG), "migrate"], cwd=own)
print("[collide migrate]", mig.stdout.strip())
assert mig.returncode == 0 and "removed this repo's old per-repo setup" in mig.stdout, mig.stdout
assert not (own / ".collide" / "report_hook.py").exists() and not (own / ".claude" / "settings.json").exists()
assert json.loads((own / ".collide" / "config.json").read_text()) == {"verify": "true"}
staged = sh(["git", "-C", str(own), "diff", "--cached", "--name-only"]).stdout.split()
assert {".collide/report_hook.py", ".claude/settings.json", ".collide/config.json"} <= set(staged), staged
o = ctx(fire("SessionStart", own, "agent-O2", source="startup"))
assert "Cork briefing" in o, o

# a Codex agent in the same repo, through ~/.codex/hooks.json
codex = json.loads((home / ".codex" / "hooks.json").read_text())["hooks"]
def fire_codex(event, session, **payload):
    body = {"session_id": session, "cwd": str(api), "hook_event_name": event, "transcript_path": None, **payload}
    outs = []
    for entry in codex[event]:
        for h in entry["hooks"]:
            r = subprocess.run([bash(), "-c", h["command"]], input=json.dumps(body), capture_output=True, text=True,
                               env=env, cwd=api, timeout=60)
            outs.append(r.stdout.strip())
    return "\n".join(o for o in outs if o)
cx = fire_codex("UserPromptSubmit", "codex-1", prompt="change charge in checkout.py")
print("\n[Codex prompt]\n", cx[:300])
assert "Cork briefing" in cx and "checkout.py" in cx, cx

# a Cursor agent: its user-level hooks run from inside ~/.cursor, and it
# names the project in workspace_roots
cursor = json.loads((home / ".cursor" / "hooks.json").read_text())["hooks"]
body = {"conversation_id": "cursor-1", "workspace_roots": [str(api)], "hook_event_name": "beforeSubmitPrompt",
        "prompt": "change charge in checkout.py"}
r = subprocess.run([bash(), "-c", cursor["beforeSubmitPrompt"][0]["command"]], input=json.dumps(body),
                   capture_output=True, text=True, env=env, cwd=home / ".cursor", timeout=60)
print("\n[Cursor prompt]\n", r.stdout.strip()[:300])
assert "Cork briefing" in json.loads(r.stdout.strip().splitlines()[-1]).get("additional_context", ""), r.stdout

# a session that was already open when Collide was installed: no session
# start, so its first prompt maps the repo, in the background
late = repo("late", "git@github.com:acme/late.git", {"late.py": "def later():\n    return 2\n"})
fire("UserPromptSubmit", late, "agent-L", prompt="what does later in late.py do")
for _ in range(50):
    lp = ctx(fire("UserPromptSubmit", late, "agent-L2", prompt="what does later in late.py do"))
    if "def later" in lp:
        break
    time.sleep(0.2)
print("\n[already-open session, its next prompt]\n", lp[:200])
assert "def later" in lp, "the first prompt maps a repo the session start never did"

# Corkboard on this machine: the dashboard's API on the local server, in the
# cloud's paths and shapes, signed in with the machine's key
import urllib.error, urllib.parse, urllib.request
LOCAL = home / ".cork" / "local"
def board_api(method, path, body=None, key=None):
    key = (LOCAL / "token").read_text().strip() if key is None else key
    req = urllib.request.Request(f"http://127.0.0.1:{(LOCAL / 'port').read_text().strip()}{path}", method=method,
                                 data=None if body is None else json.dumps(body).encode(),
                                 headers={"Authorization": f"Bearer {key}", "Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")
status, me = board_api("GET", "/api/me")
print("\n[Corkboard /api/me]", status, me)
assert status == 200 and me["uid"] == "local", me
ws = me["workspace"]
status, listed = board_api("GET", "/api/workspaces")
assert status == 200 and [w["id"] for w in listed["workspaces"]] == [ws], listed
assert board_api("GET", "/api/me", key="")[0] == 401 and board_api("GET", "/api/me", key="f" * 64)[0] == 401
API = urllib.parse.quote("github.com/acme/api", safe="")
status, act = board_api("GET", f"/api/activity/{API}?workspace={ws}")
agents = {r["session"]: r["user"] for r in act.get("workspaces", [])}
print("[Corkboard activity]", status, agents)
assert status == 200 and "agent-A" in agents and "agent-B" in agents, act
for view in ("compliance", "costs", "graph-grid", "today", "ledger", "journal"):
    status, body = board_api("GET", f"/api/{view}/{API}?workspace={ws}")
    assert status == 200 and isinstance(body, dict), (view, status, str(body)[:300])
status, grid = board_api("GET", f"/api/graph-grid/{API}?workspace={ws}")
assert grid["files"] >= 2, grid.get("files")
for path in (f"/api/workspaces/{ws}/members?repo={API}", f"/api/unread?workspace={ws}", "/api/notifications"):
    status, body = board_api("GET", path)
    assert status == 200, (path, status, body)
status, put = board_api("PUT", f"/api/workspaces/{ws}/board/n1",
                        {"kind": "note", "x": 10, "y": 20, "text": "Billing stays in cents.", "origin": {"repo": "github.com/acme/api", "branch": "main"}})
status, board = board_api("GET", f"/api/workspaces/{ws}/board")
assert [i["id"] for i in board["items"]] == ["n1"], board
# a message from Corkboard to agent B reaches B on its next call
status, sent = board_api("POST", f"/api/workspaces/{ws}/messages",
                         {"repo": "github.com/acme/api", "text": "Corkboard here: keep charge pure", "to": agents["agent-B"], "session": "agent-B"})
assert status == 200 and sent["ok"], sent
heard = ctx(fire("PostToolUse", api, "agent-B", tool="Read", tool_name="Read",
                 tool_input={"file_path": str(api / "checkout.py")}, tool_response={}))
print("[B hears Corkboard]", heard[:300])
assert "keep charge pure" in heard, heard[:800]

# the sessions end: savings settle
for agent in ("agent-A", "agent-B"):
    fire("Stop", api, agent, stop_hook_active=False)
    fire("SessionEnd", api, agent, reason="exit")
st = sh([str(PROG), "status"], cwd=api)
print("\n[status]\n" + st.stdout)
# the next day's first session: the summary, shown to the person
summary_file = home / ".cork" / "local" / "summary.json"
summary_file.write_text(json.dumps({"ts": time.time() - 25 * 3600}))
nxt = fire("SessionStart", api, "agent-C", source="startup")
shown = json.loads(nxt[0][1]).get("systemMessage", "")
print("[next day, session start] systemMessage:", shown)
assert shown.startswith("Cork since yesterday"), nxt
again = fire("SessionStart", api, "agent-D", source="startup")
assert "systemMessage" not in again[0][1], "once a day"

port = (home / ".cork" / "local" / "port").read_text().strip()
tok = (home / ".cork" / "local" / "token").read_text().strip()
print("\nlocal server port", port, "data", sorted(p.name for p in (home / ".cork" / "local").iterdir()))
if os.name != "nt":
    subprocess.run(["pkill", "-f", f"{PROG} local"])
print("HOME", home)
print("ALL PASS")
