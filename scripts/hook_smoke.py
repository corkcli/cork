"""Cross-platform smoke test for the native hook, run the way Claude Code runs it.

A throwaway git repo is wired to a stub Collide server on localhost, the
built hook binary goes where the machine install puts it
(~/.collide/bin/collide[.exe]) with the machine set to the stub as its team
server, and one agent session is played through the EXACT hook commands the
machine install writes into ~/.claude/settings.json (shell snippets, run by
bash as Claude Code runs them; Git Bash on Windows):

    SessionStart -> UserPromptSubmit -> PreToolUse(Edit) -> PostToolUse(Write)
    -> PostToolUse(Bash: the tests) -> Stop -> SessionEnd

Each hook must exit as Claude Code expects (0; the gate may block with 2 but
must not here), and the stub must see the calls that prove it did its job:
the index at session start, the briefing, the gate, the report of the edit,
the test verdict, the session end. Prints one line per step and exits
non-zero on any failure.

usage: python scripts/hook_smoke.py <path to the built cork-hook binary>
"""
from __future__ import annotations

import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def machine_command(sub: str) -> str:
    """A hook command exactly as machine.rs::machine_command writes it into
    ~/.claude/settings.json."""
    run = 'exec env COLLIDE_MACHINE=1 "$b" gate' if sub == "gate" else 'env COLLIDE_MACHINE=1 "$b" report || true'
    return f'b="$HOME/.collide/bin/collide"; [ -x "$b" ] || b="$b.exe"; [ -x "$b" ] || exit 0; {run}; exit 0 # collide-machine'


# machine.rs::CLAUDE_EVENTS: (event, matcher, subcommand)
CLAUDE_EVENTS = [
    ("SessionStart", None, "report"),
    ("UserPromptSubmit", None, "report"),
    ("PreToolUse", "Edit|Write|MultiEdit|Bash|Read", "gate"),
    ("PostToolUse", "Edit|Write|MultiEdit|NotebookEdit|Read|Grep|Glob|Bash", "report"),
    ("PostToolUseFailure", "Edit|Write|MultiEdit|NotebookEdit|Read|Grep|Glob|Bash", "report"),
    ("PostToolBatch", None, "report"),
    ("Stop", None, "report"),
    ("SessionEnd", None, "report"),
]

SEEN: list[tuple[str, dict]] = []


class Stub(BaseHTTPRequestHandler):
    def _answer(self, body: dict) -> None:
        raw = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get("content-length") or 0)
        try:
            body = json.loads(self.rfile.read(length) or b"{}")
        except Exception:
            body = {}
        path = self.path.split("?")[0]
        SEEN.append((path, body))
        if path == "/brief":
            self._answer({"ok": True, "text": "Collide briefing (smoke): app.py::total", "paths": ["app.py"]})
        elif path == "/gate":
            self._answer({"allow": True})
        else:
            self._answer({"ok": True})

    def do_GET(self) -> None:  # noqa: N802
        SEEN.append((self.path.split("?")[0], {}))
        self._answer({"ok": True})

    def log_message(self, *args) -> None:  # quiet
        pass


def bash() -> str:
    """The shell Claude Code runs hook commands with: Git Bash on Windows
    (never WSL's bash.exe in System32), bash elsewhere."""
    if os.name == "nt":
        for candidate in (r"C:\Program Files\Git\bin\bash.exe", r"C:\Program Files\Git\usr\bin\bash.exe"):
            if os.path.exists(candidate):
                return candidate
    found = shutil.which("bash")
    if not found:
        sys.exit("no bash found")
    return found


def main() -> int:
    binary = Path(sys.argv[1]).resolve()
    if not binary.exists():
        sys.exit(f"no binary at {binary}")
    server = ThreadingHTTPServer(("127.0.0.1", 0), Stub)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_address[1]}"

    work = Path(tempfile.mkdtemp(prefix="hook-smoke-"))
    repo, home = work / "repo", work / "home"
    (home / ".collide" / "bin").mkdir(parents=True)
    repo.mkdir(parents=True)
    subprocess.run(["git", "init", "-q", str(repo)], check=True)
    (repo / "app.py").write_text("def total(orders):\n    return sum(o.cents for o in orders)\n")
    # a real repo has history: the indexer reads what git tracks; its origin
    # names it, as the machine install names every repo
    git = ["git", "-C", str(repo), "-c", "user.email=smoke@example.com", "-c", "user.name=smoke"]
    subprocess.run([*git, "add", "app.py"], check=True)
    subprocess.run([*git, "commit", "-q", "-m", "app"], check=True)
    subprocess.run([*git, "remote", "add", "origin", "https://github.com/smoke/app.git"], check=True)
    target = home / ".collide" / "bin" / ("collide.exe" if os.name == "nt" else "collide")
    shutil.copy2(binary, target)
    # a machine on its team's servers (the stub), signed in
    (home / ".collide" / "machine.json").write_text(json.dumps({"mode": "cloud", "server_url": url, "workspace": "ws1"}))
    (home / ".collide" / "credentials.json").write_text(json.dumps({"token": "t", url: "t", f"{url}#ws1": "t"}))

    settings: dict[str, list] = {}
    for event, matcher, sub in CLAUDE_EVENTS:
        entry = {"hooks": [{"type": "command", "command": machine_command(sub)}]}
        if matcher:
            entry["matcher"] = matcher
        settings.setdefault(event, []).append(entry)

    def commands_for(event: str, tool: str = "") -> list[str]:
        """Every command Claude Code would run for this event and tool, in order."""
        out = []
        for entry in settings[event]:
            matcher = entry.get("matcher")
            if matcher is None or not tool or tool in matcher.split("|"):
                out += [hook["command"] for hook in entry["hooks"]]
        if not out:
            raise KeyError(f"no {event} hook for {tool}")
        return out

    # run from inside an agent session, its messaging socket would start a
    # listener against the stub: not what this smoke plays
    env = {k: v for k, v in os.environ.items() if k != "CLAUDE_CODE_MESSAGING_SOCKET"}
    env = {**env, "CLAUDE_PROJECT_DIR": str(repo), "COLLIDE_HOME": str(home),
           "COLLIDE_NATIVE_INSTALL": "0", "HOME": str(home), "USERPROFILE": str(home)}
    session = "smoke-session-1"
    base = {"session_id": session, "cwd": str(repo), "transcript_path": ""}
    app = str(repo / "app.py")
    failures: list[str] = []

    def step(name: str, event: str, payload: dict, tool: str = "", want_routes: tuple[str, ...] = (), ok_codes=(0,)):
        before = len(SEEN)
        codes, errors = [], []
        for command in commands_for(event, tool):
            run = subprocess.run([bash(), "-c", command], input=json.dumps({**base, "hook_event_name": event, **payload}),
                                 capture_output=True, text=True, cwd=repo, env=env, timeout=120)
            codes.append(run.returncode)
            if run.stderr.strip():
                errors.append(run.stderr.strip()[:300])
        routes = [path for path, _ in SEEN[before:]]
        missing = [r for r in want_routes if r not in routes]
        ok = all(code in ok_codes for code in codes) and not missing
        print(f"{'PASS' if ok else 'FAIL'}  {name:<34} exit {codes}  calls {routes}"
              + (f"  missing {missing}" if missing else "") + (f"\n      stderr: {' | '.join(errors)}" if not ok and errors else ""))
        if not ok:
            failures.append(name)
        return SEEN[before:]

    print(f"platform {platform.system()} {platform.machine()} · bash {bash()} · binary {target.name}")
    step("session start (index the repo)", "SessionStart", {"source": "startup"}, want_routes=("/observe",))
    step("prompt (briefing)", "UserPromptSubmit", {"prompt": "the total in app.py counts refunds, fix it"}, want_routes=("/brief",))
    step("before the edit (gate)", "PreToolUse", {"tool_name": "Edit", "tool_input": {"file_path": app, "old_string": "sum", "new_string": "sum"}}, tool="Edit")
    (repo / "app.py").write_text("def total(orders):\n    return sum(o.cents for o in orders if o.status == 'paid')\n")
    step("after the edit (report)", "PostToolUse", {"tool_name": "Write", "tool_input": {"file_path": app}, "tool_response": {}}, tool="Write",
         want_routes=("/report",))
    calls = step("test run (verdict)", "PostToolUse", {"tool_name": "Bash", "tool_input": {"command": "python -m pytest -q"},
                 "tool_response": {"stdout": "3 passed in 0.01s", "stderr": ""}}, tool="Bash", want_routes=("/presence",))
    if not any(path == "/presence" and body.get("tests_ok") is True for path, body in calls):
        print("FAIL  test verdict carried (tests_ok)")
        failures.append("tests_ok")
    else:
        print("PASS  test verdict carried (tests_ok)")
    step("turn end", "Stop", {"stop_hook_active": False})
    ended = step("session end", "SessionEnd", {"reason": "exit"}, want_routes=("/presence",))
    if not any(body.get("action") == "ended" for _, body in ended):
        print("FAIL  session end announced (action=ended)")
        failures.append("ended")
    else:
        print("PASS  session end announced (action=ended)")
    server.shutdown()
    print(f"\n{'ALL PASS' if not failures else 'FAILED: ' + ', '.join(failures)}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
