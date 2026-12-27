"""The native hook, driven end to end: `collide-hook` against a fake server.

collide-hook is the one program behind every Collide hook: Collide installs
it once per machine (~/.collide/bin/collide) and every agent tool's hooks run
it. Its Python twins (report_hook.py, gate_hook.py, pre_commit.py) are
retired with the per-repo setup that committed them, so these tests drive the
binary alone and assert the exit code, the output and the exact requests it
sends.
"""

from __future__ import annotations

import json
import time
import re
import os
import shutil
import subprocess
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[3]
# the version the server expects, from the server's own source (envelope.rs)
HOOK_ARTIFACT_VERSION = int(re.search(r"pub const HOOK_ARTIFACT_VERSION: i64 = (\d+);",
                                      (REPO / "free" / "src" / "envelope.rs").read_text()).group(1))
# Windows builds carry the .exe suffix; every other platform has none.
# CORK_TEST_HOOK_BIN names a build elsewhere (a shared CARGO_TARGET_DIR).
_EXE = ".exe" if os.name == "nt" else ""
BINARY = Path(os.environ.get("CORK_TEST_HOOK_BIN") or REPO / "hooks" / "target" / "release" / f"cork-hook{_EXE}")

if not BINARY.exists():
    # on CI the build is the step before: a missing binary there is a broken
    # path, not a reason to pass with nothing run (it did, after the rename)
    if os.environ.get("CI"):
        raise RuntimeError(f"the hook is not built at {BINARY}")
    pytest.skip(
        "cork-hook is not built (cargo build --release in hooks/)",
        allow_module_level=True,
    )

WORKSPACE = "ws123"
REPO_ID = "github.com/acme/api"


class _Recorder(BaseHTTPRequestHandler):
    """Records every hook request and answers with the canned response."""

    def do_POST(self):  # noqa: N802 - BaseHTTPRequestHandler's interface
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length).decode("utf-8") if length else "{}"
        try:
            payload = json.loads(body)
        except ValueError:
            payload = {"__unparsed__": body}
        self.server.requests.append({
            "path": self.path,
            "payload": payload,
            "auth": self.headers.get("Authorization", ""),
            "user_agent": self.headers.get("User-Agent", ""),
        })
        # /presence answers as the server does: a bill counts as landed only
        # on `ok: true` (hooks v81)
        default = {"ok": True} if self.path == "/presence" else {}
        canned = json.dumps(self.server.canned.get(self.path, default)).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(canned)))
        self.end_headers()
        self.wfile.write(canned)

    def log_message(self, *_args):
        pass


class FakeServer:
    def __init__(self, canned: dict | None = None):
        self.http = HTTPServer(("127.0.0.1", 0), _Recorder)
        self.http.requests = []
        self.http.canned = canned or {}
        self.thread = threading.Thread(target=self.http.serve_forever, daemon=True)
        self.thread.start()

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.http.server_address[1]}"

    @property
    def requests(self) -> list[dict]:
        return self.http.requests

    def reset(self):
        self.http.requests.clear()

    def close(self):
        self.http.shutdown()
        self.http.server_close()


@pytest.fixture
def fake_server():
    server = FakeServer()
    yield server
    server.close()


def make_repo(tmp_path: Path, server_url: str, *, token_key: str | None = None) -> tuple[Path, Path]:
    """A checkout with a committed Collide config and a machine credential."""
    root = tmp_path / "repo"
    (root / ".collide").mkdir(parents=True)
    (root / ".collide" / "config.json").write_text(json.dumps({
        "server_url": server_url, "repo_id": REPO_ID, "workspace": WORKSPACE,
    }))
    home = tmp_path / "home"
    (home / ".collide").mkdir(parents=True)
    key = token_key if token_key is not None else f"{server_url}#{WORKSPACE}"
    (home / ".collide" / "credentials.json").write_text(json.dumps({key: "cat_secret"}))
    return root, home


def env_for(home: Path, tmp_path: Path, extra: dict | None = None) -> dict:
    """A hermetic environment: the hook must never read the developer's own
    HOME, and the two implementations must not share a throttle stamp."""
    scratch = tmp_path / "tmp"
    scratch.mkdir(exist_ok=True)
    # what a Windows process needs to exist at all (SYSTEMROOT: without it
    # Winsock cannot start, and every request fails silently), pointed at
    # the scratch dirs where it names a place
    windows = {
        key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT", "SYSTEMDRIVE", "PROGRAMFILES")
        if key in os.environ
    } if os.name == "nt" else {}
    if windows:
        windows.update({"USERPROFILE": str(home), "APPDATA": str(home), "LOCALAPPDATA": str(home),
                        "TEMP": str(scratch), "TMP": str(scratch)})
    return {
        **windows,
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(home),
        "COLLIDE_HOME": str(home),
        "TMPDIR": str(scratch),
        # no self-update starts from a test run: it would race the
        # request capture
        "COLLIDE_NATIVE_INSTALL": "0",
        # the real-time protocol daemon is measured by the Rust side's own
        # tests (tests/protocol.rs), not here
        "COLLIDE_PROTOCOL": "0",
        **(extra or {}),
    }


def run_rust(subcommand: str, stdin: str, cwd: Path, env: dict, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run([str(BINARY), subcommand, *args], input=stdin, cwd=cwd, env=env,
                          capture_output=True, text=True, encoding="utf-8", timeout=30)


def report_rust(stdin: str, cwd: Path, env: dict, server: FakeServer):
    """One reporter event through the binary: (result, the requests it sent)."""
    server.reset()
    result = run_rust("report", stdin, cwd, env)
    return result, list(server.requests)


def gate_rust(stdin: str, cwd: Path, env: dict, server: FakeServer):
    """One gate event through the binary: (result, the requests it sent)."""
    server.reset()
    result = run_rust("gate", stdin, cwd, env)
    return result, list(server.requests)


def json_or_text(text: str):
    text = text.strip()
    if not text:
        return ""
    try:
        return json.loads(text)
    except ValueError:
        return text


# ------------------------------------------------------------------- the gate

def test_gate_allows_when_the_server_says_so(tmp_path, fake_server):
    fake_server.http.canned["/gate"] = {"allow": True}
    root, home = make_repo(tmp_path, fake_server.url)
    target = root / "src" / "app.py"
    target.parent.mkdir(parents=True)
    target.write_text("def f():\n    return 1\n")
    stdin = json.dumps({
        "tool_name": "Edit", "tool_input": {"file_path": str(target)}, "cwd": str(root),
    })
    rs, rs_reqs = gate_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs.returncode == 0
    # a push here lands through Collide: the server words a teammate's push as
    # "landing will rebase", never "pull now"
    assert rs_reqs[0]["payload"] == {"repo_id": REPO_ID, "path": "src/app.py", "session": "", "lands": True}


def test_gate_blocks_with_the_same_message(tmp_path, fake_server):
    fake_server.http.canned["/gate"] = {
        "allow": False, "reason": "alice renamed compute_tax 30s ago",
    }
    root, home = make_repo(tmp_path, fake_server.url)
    target = root / "billing.py"
    target.write_text("x = 1\n")
    stdin = json.dumps({
        "tool_name": "Write", "tool_input": {"file_path": str(target)}, "cwd": str(root),
    })
    rs, rs_reqs = gate_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs.returncode == 2
    assert "Cork blocked this write (billing.py)" in rs.stderr
    assert "alice renamed compute_tax" in rs.stderr


def test_gate_ignores_tools_it_does_not_gate(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    stdin = json.dumps({"tool_name": "Read", "tool_input": {"file_path": "x.py"}, "cwd": str(root)})
    rs, rs_reqs = gate_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs_reqs == []


def test_gate_fails_open_when_the_server_is_unreachable(tmp_path):
    dead = "http://127.0.0.1:9"  # discard port: connection refused immediately
    root, home = make_repo(tmp_path, dead)
    target = root / "a.py"
    target.write_text("x = 1\n")
    stdin = json.dumps({
        "tool_name": "Edit", "tool_input": {"file_path": str(target)}, "cwd": str(root),
    })
    env = env_for(home, tmp_path)
    rs = run_rust("gate", stdin, root, env)
    assert rs.returncode == 0


def test_gate_finds_the_repo_root_from_a_subdirectory(tmp_path, fake_server):
    fake_server.http.canned["/gate"] = {"allow": True}
    root, home = make_repo(tmp_path, fake_server.url)
    nested = root / "server" / "src" / "pkg"
    nested.mkdir(parents=True)
    target = nested / "mod.py"
    target.write_text("x = 1\n")
    stdin = json.dumps({
        "tool_name": "Edit", "tool_input": {"file_path": str(target)}, "cwd": str(nested),
    })
    rs, rs_reqs = gate_rust(stdin, nested, env_for(home, tmp_path), fake_server)
    assert rs_reqs[0]["payload"]["path"] == "server/src/pkg/mod.py"


def test_gate_covers_shell_writes_to_existing_files(tmp_path, fake_server):
    fake_server.http.canned["/gate"] = {"allow": True}
    root, home = make_repo(tmp_path, fake_server.url)
    target = root / "notes.md"
    target.write_text("hello\n")
    stdin = json.dumps({
        "tool_name": "Bash",
        "tool_input": {"command": "sed -i '' 's/hello/bye/' notes.md"},
        "cwd": str(root),
    })
    rs, rs_reqs = gate_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert [r["payload"]["path"] for r in rs_reqs] == ["notes.md"]



def test_the_gate_leaves_a_file_a_command_only_reads(tmp_path, fake_server):
    """`cat app/util/fmt.py && python -m pytest` reads fmt.py. Found by Study 3:
    the pytest part made the whole command look like a write, and the gate
    blocked an agent from reading a file a teammate had just re-signatured."""
    fake_server.http.canned["/gate"] = {"allow": True}
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "fmt.py").write_text("def money(c): return c\n")
    (root / "notes.md").write_text("hello\n")
    stdin = json.dumps({
        "tool_name": "Bash",
        "tool_input": {"command": "cat fmt.py && echo '--- a; b ---' && python -m pytest -q; sed -i '' 's/a/b/' notes.md"},
        "cwd": str(root),
    })
    rs, rs_reqs = gate_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert [r["payload"]["path"] for r in rs_reqs] == ["notes.md"]


# --------------------------------------------------------------- the reporter

def test_report_posts_the_files_structure_never_its_text_on_an_edit(tmp_path, fake_server):
    """Hooks v75: a file's text never leaves the machine, whatever the repo's
    config says; its structure, line hashes and names go instead."""
    root, home = make_repo(tmp_path, fake_server.url)
    target = root / "src" / "app.py"
    target.parent.mkdir(parents=True)
    target.write_text("def f():\n    return 1\n")
    stdin = json.dumps({
        "tool_name": "Edit", "tool_input": {"file_path": str(target)}, "cwd": str(root),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs_reqs[0]["path"] == "/report"
    assert "content" not in rs_reqs[0]["payload"]
    assert [s["name"] for s in rs_reqs[0]["payload"]["structure"]["symbols"]] == ["f"]
    assert len(rs_reqs[0]["payload"]["line_hashes"]) == 3 and rs_reqs[0]["payload"]["names"]["f"] == [1]
    assert rs_reqs[0]["payload"]["path"] == "src/app.py"
    assert rs_reqs[0]["payload"]["hook_version"] == HOOK_ARTIFACT_VERSION


def test_report_sends_presence_for_a_read(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    target = root / "README.md"
    target.write_text("hi\n")
    stdin = json.dumps({
        "tool_name": "Read", "tool_input": {"file_path": str(target)}, "cwd": str(root),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs_reqs[0]["path"] == "/presence"
    assert rs_reqs[0]["payload"]["action"] == "reading"
    assert "content" not in rs_reqs[0]["payload"], "a read must never ship content"


def test_report_sends_the_command_as_presence(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    stdin = json.dumps({
        "tool_name": "Bash", "tool_input": {"command": "pytest -q"}, "cwd": str(root),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs_reqs[0]["payload"]["action"] == "running"
    assert rs_reqs[0]["payload"]["path"] == "pytest -q"


def test_a_failed_command_still_says_the_agent_is_running(tmp_path, fake_server):
    """Claude Code sends PostToolUseFailure, not PostToolUse, for a call that
    failed; a session whose first commands failed showed on the dashboard as
    no agent running. The failure reports presence and prints nothing."""
    root, home = make_repo(tmp_path, fake_server.url)
    stdin = json.dumps({
        "hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
        "tool_input": {"command": "make nothing"}, "error": "exit 1", "cwd": str(root), "session_id": "s-fail",
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    presence = [r for r in rs_reqs if r["path"] == "/presence"]
    assert presence and presence[0]["payload"]["action"] == "running", rs_reqs
    assert rs.stdout.strip() == ""
    # a failed Edit wrote nothing: no report of its content
    target = root / "app.py"
    target.write_text("x = 1\n")
    stdin = json.dumps({"hook_event_name": "PostToolUseFailure", "tool_name": "Edit",
                        "tool_input": {"file_path": str(target)}, "cwd": str(root), "session_id": "s-fail"})
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert not [r for r in rs_reqs if r["path"] == "/report"], rs_reqs


def test_report_skips_a_command_that_leaves_the_repo(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    other = tmp_path / "other-repo"
    other.mkdir()
    stdin = json.dumps({
        "tool_name": "Bash", "tool_input": {"command": f"cd {other} && pytest"}, "cwd": str(root),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs_reqs == [], "another repo's activity must not be reported here"


def test_report_promotes_a_shell_write_to_a_report(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    target = root / "notes.md"
    target.write_text("rewritten by sed\n")  # fresh mtime: this command's work
    stdin = json.dumps({
        "tool_name": "Bash",
        "tool_input": {"command": "echo hi > notes.md"},
        "cwd": str(root),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs_reqs[0]["path"] == "/report"
    assert rs_reqs[0]["payload"]["path"] == "notes.md"


def test_a_script_that_writes_a_file_it_never_names_is_still_reported(tmp_path, fake_server):
    """`python3 scripts/fix.py` names only the script; what it wrote appears
    nowhere on the command line. The window plus git's view of what changed
    finds it, in order, so a scripted edit no
    longer leaves the server's baseline for that file quietly stale (the
    "renamed → savings" false positive of 2026-09-23 was five days of it)."""
    import subprocess

    root, home = make_repo(tmp_path, fake_server.url)
    (root / "src").mkdir()
    (root / "src" / "a.py").write_text("x = 1\n")
    (root / "scripts").mkdir()
    (root / "scripts" / "fix.py").write_text("print('hi')\n")
    import os, time as _time
    stale = _time.time() - 600
    os.utime(root / "scripts" / "fix.py", (stale, stale))  # written long before this command
    git = ["git", "-c", "user.email=t@t", "-c", "user.name=t", "-C", str(root)]
    subprocess.run(git + ["init", "-q"], check=True)
    subprocess.run(git + ["add", "-A"], check=True)
    subprocess.run(git + ["commit", "-q", "-m", "fixture"], check=True)
    (root / "src" / "a.py").write_text("x = 2\n")  # what the script "wrote": fresh mtime, modified in git's eyes

    stdin = json.dumps({"tool_name": "Bash", "tool_input": {"command": "PYTHONPATH=src python3 scripts/fix.py"}, "cwd": str(root)})
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert [r["payload"]["path"] for r in rs_reqs if r["path"] == "/report"] == ["src/a.py"], rs_reqs
    # "a.py b.py" is not the `py` launcher running b.py: an interpreter counts
    # only at a command position
    (root / "src" / "b.py").write_text("y = 1\n")
    stdin = json.dumps({"tool_name": "Bash", "tool_input": {"command": "cat src/a.py src/b.py"}, "cwd": str(root)})
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert not [r for r in rs_reqs if r["path"] == "/report"], rs_reqs

    # a command that runs nothing and writes nothing attributes nothing, even
    # with that file still fresh
    stdin = json.dumps({"tool_name": "Bash", "tool_input": {"command": "ls -la src"}, "cwd": str(root)})
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert not [r for r in rs_reqs if r["path"] == "/report"], rs_reqs


def test_report_handles_an_apply_patch_touching_several_files(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    for name in ("one.py", "two.py"):
        (root / name).write_text(f"# {name}\n")
    command = (
        "*** Begin Patch\n"
        "*** Update File: one.py\n"
        "*** Update File: two.py\n"
        "*** End Patch\n"
    )
    stdin = json.dumps({
        "tool_name": "apply_patch", "tool_input": {"command": command}, "cwd": str(root),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert [r["payload"]["path"] for r in rs_reqs] == ["one.py", "two.py"]


def test_report_pushes_teammate_changes_into_the_session(tmp_path, fake_server):
    fake_server.http.canned["/report"] = {
        "since_your_last_call": [{
            "kind": "symbol", "confidence": "certain", "symbol": "compute_tax",
            "detail": {"new_name": "calculate_tax", "signature": "def calculate_tax(items, rate)"},
            "who": "alice", "path": "billing.py",
        }],
    }
    root, home = make_repo(tmp_path, fake_server.url)
    target = root / "app.py"
    target.write_text("x = 1\n")
    stdin = json.dumps({
        "tool_name": "Write", "tool_input": {"file_path": str(target)}, "cwd": str(root),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    context = json.loads(rs.stdout)["hookSpecificOutput"]["additionalContext"]
    assert "alice renamed compute_tax -> calculate_tax" in context


def test_report_tells_only_changes_that_can_break_a_caller(tmp_path, fake_server):
    """Study 5: agents were told of every teammate addition and body edit and
    answered each "unrelated, no action needed". A new signature still comes
    through; the rest is the delta channel's to tell, where it matters."""
    fake_server.http.canned["/report"] = {
        "since_your_last_call": [
            {"kind": "symbol", "confidence": "certain", "symbol": "dump", "change": "modified",
             "detail": "implementation changed, signature unchanged", "who": "dave", "path": "exports.py"},
            {"kind": "symbol", "confidence": "certain", "symbol": "refunds_by_day", "change": "added",
             "detail": "def refunds_by_day(orders)", "who": "bob", "path": "reports.py"},
            {"kind": "symbol", "confidence": "certain", "symbol": "audience", "change": "modified",
             "detail": "signature changed to: def audience(day)", "who": "carol", "path": "digest.py"},
        ],
    }
    root, home = make_repo(tmp_path, fake_server.url)
    target = root / "app.py"
    target.write_text("x = 1\n")
    stdin = json.dumps({"tool_name": "Write", "tool_input": {"file_path": str(target)}, "cwd": str(root)})
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    context = json.loads(rs.stdout)["hookSpecificOutput"]["additionalContext"]
    assert "carol modified audience (signature changed to: def audience(day))" in context
    assert "dump" not in context and "refunds_by_day" not in context


def test_a_rename_still_in_flight_is_not_adopted_early(tmp_path, fake_server):
    """Study 8: a rename that is only in the teammate's checkout is never a
    "pull": there is nothing on origin to pull. The hook says it is not
    pushed yet and what to write against (landing rebases onto it); once
    the new name is in the checkout, the mechanical fix as before."""
    fake_server.http.canned["/report"] = {"findings": [{
        "rule": "stale_name", "symbol": "amount_due", "renamed_to": "checkout_total", "by": "alice",
        "lines": [3], "fix": {"class": "mechanical", "kind": "rename", "from": "amount_due", "to": "checkout_total"},
    }]}
    root, home = make_repo(tmp_path, fake_server.url)
    subprocess.run(["git", "init", "-q"], cwd=root, check=True)
    target = root / "app.py"
    target.write_text("from total import amount_due\n\n\nx = amount_due(1)\n")
    subprocess.run(["git", "add", "."], cwd=root, check=True)
    stdin = json.dumps({"tool_name": "Write", "tool_input": {"file_path": str(target)}, "cwd": str(root)})
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    context = json.loads(rs.stdout)["hookSpecificOutput"]["additionalContext"]
    assert "not pushed yet" in context and "write against `checkout_total`; landing will rebase" in context, context
    assert "pull" not in context.lower(), context
    # the teammate's rename is in this checkout now: replace it
    (root / "total.py").write_text("def checkout_total(x):\n    return x\n")
    subprocess.run(["git", "add", "."], cwd=root, check=True)
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert "Mechanical fix: replace the identifier" in json.loads(rs.stdout)["hookSpecificOutput"]["additionalContext"]


def test_report_ignores_a_file_outside_the_repo(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    outside = tmp_path / "elsewhere.py"
    outside.write_text("x = 1\n")
    stdin = json.dumps({
        "tool_name": "Edit", "tool_input": {"file_path": str(outside)}, "cwd": str(root),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs_reqs == []


def test_stop_reports_a_usage_limit(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    transcript = tmp_path / "transcript.jsonl"
    transcript.write_text(json.dumps({
        "type": "assistant",
        "message": {"role": "assistant", "content": [
            {"type": "text", "text": "You've hit your session limit · resets 6:20am"},
        ]},
    }) + "\n")
    stdin = json.dumps({
        "hook_event_name": "Stop", "cwd": str(root), "transcript_path": str(transcript),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs_reqs[0]["payload"]["action"] == "limit"
    assert rs_reqs[0]["payload"]["path"] == "resets 6:20am"


def test_an_agent_writing_about_rate_limits_has_not_hit_one(tmp_path, fake_server):
    """An agent's own prose about limits — here a work summary describing a
    product's free-tier rate limiting, the text that put "hit its usage
    limit" on a real teammate's dashboard — is not the harness's limit
    notice. The hook reports no limit for it, and still reports the real
    notice when it follows."""
    root, home = make_repo(tmp_path, fake_server.url)
    transcript = tmp_path / "transcript.jsonl"
    prose = ("Done. The scan now respects rate-limiting for free accounts, and the usage limit "
             "we apply per plan is read from the table.\n- **`index_status`** splits `pages_excluded` "
             "into four exclusive sub-buckets (2026-09-06): pages blocked, pages redirected, "
             "pages canonicalised, pages noindexed — each counted once.")
    transcript.write_text(json.dumps({
        "type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": prose}]},
    }) + "\n" + json.dumps({"type": "user", "toolUseResult": {"stdout": "rate-limit reached in fixture"}}) + "\n")
    stdin = json.dumps({"hook_event_name": "Stop", "cwd": str(root), "transcript_path": str(transcript)})
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert not any(r["payload"].get("action") == "limit" for r in rs_reqs), rs_reqs


def test_a_turn_that_ends_on_the_session_limit_reports_it(tmp_path, fake_server):
    """Study 9: Claude Code (interactive and `claude -p`) sends StopFailure,
    not Stop, when a turn ends on an API error, so a session that hit its
    limit never told Collide. The limit arrives as StopFailure's
    `last_assistant_message`; it is reported with when it resets, and the
    error text is not taken for the agent's closing words."""
    root, home = make_repo(tmp_path, fake_server.url)
    transcript = tmp_path / "transcript.jsonl"
    notice = "You've hit your session limit · resets 4:20pm (America/Los_Angeles)"
    transcript.write_text(json.dumps({
        "type": "assistant", "error": "rate_limit", "isApiErrorMessage": True,
        "message": {"id": "x", "model": "<synthetic>", "role": "assistant", "content": [{"type": "text", "text": notice}]},
    }) + "\n")
    stdin = json.dumps({"hook_event_name": "StopFailure", "cwd": str(root), "transcript_path": str(transcript),
                        "session_id": "s-limit", "error": "rate_limit", "last_assistant_message": notice})
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs.returncode == 0 and rs.stdout == ""
    posts = [r["payload"] for r in rs_reqs if r["path"] == "/presence"]
    assert [(p["action"], p["path"], p["session"]) for p in posts] == [
        ("limit", "resets 4:20pm (America/Los_Angeles)", "s-limit")], rs_reqs
    # an API error that is not a limit reports no limit and no closing words
    stdin = json.dumps({"hook_event_name": "StopFailure", "cwd": str(root), "transcript_path": str(tmp_path / "none.jsonl"),
                        "session_id": "s-limit", "error": "server_error", "last_assistant_message": "API Error: 500"})
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert not any(r["payload"].get("action") in ("limit", "settled") for r in rs_reqs), rs_reqs


def test_a_codex_session_that_ends_on_its_usage_limit_stays_limited(tmp_path, fake_server):
    """Codex sends no Stop for a failed turn; its rollout records the limit
    on the turn's `task_complete`, and the session's end (`codex exec` exits
    right after) is where it is read: the session is shown limited, with
    when it resets, not ended."""
    root, home = make_repo(tmp_path, fake_server.url)
    rollout = tmp_path / "rollout.jsonl"
    rollout.write_text("\n".join(json.dumps(e) for e in [
        {"type": "turn_context", "payload": {"cwd": str(root), "model": "gpt-5.6-terra"}},
        {"type": "event_msg", "payload": {"type": "token_count", "info": None, "rate_limits": {"limit_id": "premium"}}},
        {"type": "event_msg", "payload": {"type": "task_complete", "turn_id": "t1", "last_agent_message": None, "error": {
            "message": "You’ve hit your usage limit. Upgrade to Plus to continue using Codex (https://chatgpt.com/explore/plus), "
                       "or try again at Nov 15th, 2026 3:09 PM.", "codex_error_info": "usage_limit_exceeded"}}},
    ]) + "\n")
    stdin = json.dumps({"hook_event_name": "SessionEnd", "cwd": str(root), "transcript_path": str(rollout),
                        "session_id": "s-codex", "reason": "other"})
    fake_server.reset()
    run_rust("report", stdin, root, env_for(home, tmp_path), "--harness", "codex")
    posts = [r["payload"] for r in fake_server.requests if r["path"] == "/presence"]
    assert [(p["action"], p.get("path")) for p in posts] == [("limit", "resets Nov 15th, 2026 3:09 PM")], posts


def test_a_bill_the_server_did_not_take_is_sent_again(tmp_path, fake_server):
    """Study 9: a bill answered `{"ok": false, "reason": "rate_limited"}` (a
    200) was taken for delivered and the session's usage was lost. It stays
    owed now, and the detached sender tries again until the server takes it."""
    root, home = make_repo(tmp_path, fake_server.url)
    transcript = tmp_path / "t.jsonl"
    transcript.write_text(json.dumps({"type": "assistant", "uuid": "u1", "message": {
        "id": "msg_burst_1", "role": "assistant", "model": "claude-sonnet-5", "content": [{"type": "text", "text": "Done."}],
        "usage": {"input_tokens": 3, "output_tokens": 100, "cache_read_input_tokens": 10_000, "cache_creation_input_tokens": 500}}}) + "\n")
    fake_server.http.canned["/presence"] = {"ok": False, "degraded": True, "reason": "rate_limited"}
    env = env_for(home, tmp_path, {"COLLIDE_BILL_SETTLE_MS": "0"})
    stdin = json.dumps({"hook_event_name": "Stop", "cwd": str(root), "transcript_path": str(transcript), "session_id": "s-burst"})
    rs, rs_reqs = report_rust(stdin, root, env, fake_server)
    assert any(r["payload"].get("usage") for r in rs_reqs), rs_reqs
    owing = list((home / ".collide" / "check" / "owed").glob("*.json"))
    assert len(owing) == 1, "remembered until the server takes it"
    # the server takes bills again: the detached sender's next try lands it
    fake_server.http.canned.pop("/presence")
    deadline = time.time() + 20
    while time.time() < deadline and owing[0].exists():
        time.sleep(0.2)
    assert not owing[0].exists(), fake_server.requests
    landed = [r["payload"] for r in fake_server.requests if r["payload"].get("usage")]
    assert landed[-1]["usage"][0]["cache_read_tokens"] == 10_000 and landed[-1]["session"] == "s-burst", landed


def test_a_command_is_its_sessions_repos_whatever_paths_it_names(tmp_path, fake_server):
    """Study 9: agents worked in their own clones, and their commands named
    paths inside another checkout (Collide's own landing command carries
    COLLIDE_HOME). Those commands were attributed to the other repo: the
    agents got its "first look" notices and its sessions their messages. A
    command belongs to the repo its session works in; a path outside it is
    neither repo's activity."""
    root, home = make_repo(tmp_path, fake_server.url)
    other = tmp_path / "other"
    (other / ".collide").mkdir(parents=True)
    (other / ".collide" / "config.json").write_text(json.dumps({
        "server_url": fake_server.url, "repo_id": "github.com/acme/other", "workspace": WORKSPACE}))
    (other / "home" / ".collide" / "bin").mkdir(parents=True)
    (other / "home" / ".collide" / "bin" / "collide").write_text("")
    (other / "notes.py").write_text("x = 1\n")
    env = env_for(home, tmp_path)
    for command in [f"COLLIDE_HOME='{other}/home' '{other}/home/.collide/bin/collide' land --session s1",
                    f"cat {other}/notes.py", f"ls {other}"]:
        stdin = json.dumps({"hook_event_name": "PostToolUse", "session_id": "s1", "cwd": str(root),
                            "tool_name": "Bash", "tool_input": {"command": command}, "tool_response": {"stdout": ""}})
        _, reqs = report_rust(stdin, root, env, fake_server)
        assert all(r["payload"].get("repo_id") != "github.com/acme/other" for r in reqs), (command, reqs)
    # and the gate never holds, nor reports into the other repo, a write it names there
    stdin = json.dumps({"hook_event_name": "PreToolUse", "session_id": "s1", "cwd": str(root), "tool_name": "Bash",
                        "tool_input": {"command": f"sed -i '' 's/1/2/' {other}/notes.py"}})
    gate, reqs = gate_rust(stdin, root, env, fake_server)
    assert gate.returncode == 0
    assert all(r["payload"].get("repo_id") != "github.com/acme/other" for r in reqs), reqs


def test_a_command_run_in_another_checkout_is_that_repos(tmp_path, fake_server):
    """A session started in one repo that worked in another checkout from
    there (`cd ~/code/cork-worktrees/x && cargo test`) had none of those
    commands on the other repo's feed: the hook rooted them at the session's
    repo, then dropped them as leaving it. A command that moves into another
    checkout (cd, pushd, git -C) is that repo's activity, and the gate holds a
    write it makes there as that repo's; a path it only names stays its
    session's (Study 9, above)."""
    root, home = make_repo(tmp_path, fake_server.url)
    other = tmp_path / "other"
    (other / ".collide").mkdir(parents=True)
    (other / ".collide" / "config.json").write_text(json.dumps({
        "server_url": fake_server.url, "repo_id": "github.com/acme/other", "workspace": WORKSPACE}))
    (other / "notes.py").write_text("x = 1\n")
    env = env_for(home, tmp_path)
    for command in [f"cd {other} && make check", f"git -C {other} status"]:
        stdin = json.dumps({"hook_event_name": "PostToolUse", "session_id": "s1", "cwd": str(root),
                            "tool_name": "Bash", "tool_input": {"command": command}, "tool_response": {"stdout": ""}})
        _, reqs = report_rust(stdin, root, env, fake_server)
        ran = [r["payload"] for r in reqs if r["path"] == "/presence" and r["payload"].get("action") == "running"]
        assert ran and all(p["repo_id"] == "github.com/acme/other" for p in ran), (command, reqs)
    stdin = json.dumps({"hook_event_name": "PreToolUse", "session_id": "s1", "cwd": str(root), "tool_name": "Bash",
                        "tool_input": {"command": f"cd {other} && sed -i '' 's/1/2/' notes.py"}})
    gate, reqs = gate_rust(stdin, root, env, fake_server)
    assert gate.returncode == 0
    gated = [r["payload"] for r in reqs if r["payload"].get("repo_id")]
    assert gated and all(p["repo_id"] == "github.com/acme/other" for p in gated), reqs


def test_session_end_retires_the_agent(tmp_path, fake_server):
    """SessionEnd is fire-and-forget: one /presence {action: "ended"} naming
    the session and no path, nothing on stdout.
    Whatever the turn cost was already paid at Stop, so no usage rides."""
    root, home = make_repo(tmp_path, fake_server.url)
    transcript = tmp_path / "t.jsonl"
    transcript.write_text(json.dumps({
        "type": "assistant", "uuid": "turn-end",
        "message": {"model": "claude-opus-5", "usage": {"input_tokens": 120, "output_tokens": 30}},
    }) + "\n")
    stdin = json.dumps({
        "hook_event_name": "SessionEnd", "reason": "prompt_input_exit", "session_id": "sess-9",
        "cwd": str(root), "transcript_path": str(transcript),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs.stdout == ""
    [request] = rs_reqs
    assert request["path"] == "/presence"
    payload = request["payload"]
    assert payload["action"] == "ended" and payload["session"] == "sess-9" and "path" not in payload, payload
    assert payload["model"] == "claude-opus-5"
    assert not any(key in payload for key in ("tokens", "input_tokens", "output_tokens")), payload


def test_an_edit_carries_its_context_and_the_stop_bills_every_message(tmp_path, fake_server):
    """An edit used to carry the usage of the message just before it, and a
    message that ended in a read, a command or plain text was never billed.
    Hooks v72: an edit carries only the context it was made in (what a
    saving is priced against) and the model; the Stop sums every assistant
    message since the last bill, each API message once however many lines
    it spans, per model, and posts it on /presence. A second Stop with
    nothing new posts no bill. Hooks v85: a write in a turn with no bill
    yet bills mid-turn, so the Stop bills only what came after it, and
    each message is still billed once across the two."""
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    transcript = tmp_path / "t.jsonl"
    rows = [
        {"type": "user", "message": {"role": "user", "content": "hi"}},
        {"type": "ai-title", "aiTitle": "Fix spend accounting", "sessionId": "sess-bill"},
        # a message that ended in a read: never followed by an edit
        {"type": "assistant", "uuid": "l1", "message": {"id": "msg-read", "model": "claude-opus-5-5", "usage": {
            "input_tokens": 10, "output_tokens": 20, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 50_000}}},
    ]
    # one API message, written as two lines
    for line in ("l2", "l3"):
        rows.append({"type": "assistant", "uuid": line, "message": {"id": "msg-edit", "model": "claude-opus-5-5", "usage": {
            "input_tokens": 120, "output_tokens": 30, "cache_creation_input_tokens": 5_000, "cache_read_input_tokens": 100_000}}})
    rows.append({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result"}]}})
    transcript.write_text("\n".join(json.dumps(row) for row in rows) + "\n")
    target = root / "a.py"
    target.write_text("x = 1\n")
    stdin = json.dumps({
        "hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_input": {"file_path": str(target)},
        "session_id": "sess-bill", "cwd": str(root), "transcript_path": str(transcript),
    })
    rs, rs_reqs = report_rust(stdin, root, env, fake_server)
    [payload] = [r["payload"] for r in rs_reqs if r["path"] == "/report"]
    assert payload["model"] == "claude-opus-5-5" and payload["title"] == "Fix spend accounting", payload
    assert payload["context"] == 120 + 5_000 + 100_000
    assert not any(key in payload for key in ("tokens", "input_tokens", "output_tokens", "cache_read_tokens",
                                                "cache_creation_tokens", "turn_id")), payload
    # the mid-turn bill: the read and the edit, the edit counted once
    [early] = [r["payload"] for r in rs_reqs if r["path"] == "/presence"]
    assert early["action"] == "usage", early
    small, edit = early["usage"]
    # the turn ends in plain text
    with transcript.open("a") as out:
        out.write(json.dumps({"type": "assistant", "uuid": "l4", "message": {"id": "msg-done", "model": "claude-opus-5-5",
            "content": [{"type": "text", "text": "Done."}], "usage": {
            "input_tokens": 5, "output_tokens": 40, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 105_000}}}) + "\n")
    stop = json.dumps({"hook_event_name": "Stop", "session_id": "sess-bill", "cwd": str(root), "transcript_path": str(transcript)})
    fake_server.reset()
    assert run_rust("report", stop, root, env).returncode == 0
    [settled] = [r["payload"] for r in fake_server.requests if r["path"] == "/presence"]
    assert settled["action"] == "settled" and settled["text"] == "Done." and settled["title"] == "Fix spend accounting", settled
    [done] = settled["usage"]
    # hooks v79: a message whose prompt passed 100K is a share of its own
    # (Haiku 5.5 prices such a prompt at 5x; the server decides)
    bills = (small, edit, done)
    assert "prompt_over" not in small and edit["prompt_over"] == done["prompt_over"] == 100_000, bills
    for bill in bills:
        assert bill["model"] == "claude-opus-5-5" and bill["turn_id"].startswith("bill:"), bill
    total = lambda f: sum(bill[f] for bill in bills)
    assert (total("input_tokens"), total("output_tokens"), total("cache_read_tokens"), total("cache_creation_tokens"),
            total("messages")) == (135, 90, 255_000, 5_000, 3), bills
    assert done["context"] == 5 + 105_000
    # nothing new since: the next Stop bills nothing
    fake_server.reset()
    assert run_rust("report", stop, root, env).returncode == 0
    assert all("usage" not in r["payload"] for r in fake_server.requests if r["path"] == "/presence")


def test_a_subagents_end_bills_its_own_transcript_under_the_session(tmp_path, fake_server):
    """A subagent's messages are in <session>/subagents/agent-<id>.jsonl,
    which no Stop reads. SubagentStop sums it and bills it under the parent
    session, naming the worker, its type and the name it was started with,
    and tells the server the worker is done. Its tool calls carry that name
    too, and leave the parent's carry alone."""
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    transcript = tmp_path / "sess.jsonl"
    transcript.write_text(json.dumps({"type": "assistant", "uuid": "p1", "message": {"id": "msg-parent", "model": "claude-opus-5-5",
        "usage": {"input_tokens": 1, "output_tokens": 1, "cache_read_input_tokens": 1000}}}) + "\n")
    subagents = tmp_path / "sess" / "subagents"
    subagents.mkdir(parents=True)
    (subagents / "agent-a7.jsonl").write_text(json.dumps({"type": "assistant", "isSidechain": True, "uuid": "s1", "message": {
        "id": "msg-sub", "model": "claude-haiku-4-5", "usage": {"input_tokens": 7, "output_tokens": 70, "cache_read_input_tokens": 700}}}) + "\n")
    (subagents / "agent-a7.meta.json").write_text(json.dumps({"agentType": "Explore", "description": "Audit savings"}))
    target = root / "a.py"
    target.write_text("x = 1\n")
    call = json.dumps({"hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_input": {"file_path": str(target)},
                       "session_id": "sess-sub", "agent_id": "a7", "agent_type": "Explore",
                       "cwd": str(root), "transcript_path": str(transcript)})
    _, reqs = report_rust(call, root, env, fake_server)
    [payload] = [r["payload"] for r in reqs if r["path"] == "/report"]
    assert (payload["worker"], payload["worker_type"], payload["worker_name"]) == ("a7", "Explore", "Audit savings"), payload
    stop = json.dumps({"hook_event_name": "SubagentStop", "session_id": "sess-sub", "agent_id": "a7", "agent_type": "Explore",
                       "cwd": str(root), "transcript_path": str(transcript)})
    fake_server.reset()
    assert run_rust("report", stop, root, env).returncode == 0
    [posted] = [r["payload"] for r in fake_server.requests if r["path"] == "/presence"]
    assert posted["action"] == "usage" and posted["session"] == "sess-sub" and posted["worker_ended"] is True, posted
    assert (posted["worker"], posted["worker_type"], posted["worker_name"]) == ("a7", "Explore", "Audit savings"), posted
    [bill] = posted["usage"]
    assert (bill["model"], bill["input_tokens"], bill["output_tokens"], bill["cache_read_tokens"]) == ("claude-haiku-4-5", 7, 70, 700), bill
    # billed once: the same subagent's end again posts no bill
    fake_server.reset()
    assert run_rust("report", stop, root, env).returncode == 0
    assert all("usage" not in r["payload"] for r in fake_server.requests if r["path"] == "/presence")


# --------------------------------------------------------- credential handling

@pytest.mark.parametrize("token_key", [
    f"http://PLACEHOLDER#{WORKSPACE}",   # exact server + workspace
    "http://PLACEHOLDER",                # bare server key
    "token",                             # legacy plain token
])
def test_the_credential_resolves_by_its_key(tmp_path, fake_server, token_key):
    key = token_key.replace("http://PLACEHOLDER", fake_server.url)
    root, home = make_repo(tmp_path, fake_server.url, token_key=key)
    target = root / "a.py"
    target.write_text("x = 1\n")
    stdin = json.dumps({
        "tool_name": "Edit", "tool_input": {"file_path": str(target)}, "cwd": str(root),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert rs_reqs[0]["auth"] == "Bearer cat_secret"


def test_a_workspace_token_under_a_sibling_hostname_still_resolves(tmp_path, fake_server):
    """The same server answers on api.* and mcp.*; a config that moved between
    them must not strand the token stored under the old key."""
    root, home = make_repo(tmp_path, "https://api.collidemcp.com",
                           token_key=f"https://mcp.collidemcp.com#{WORKSPACE}")
    # observed through check-credentials staying quiet (config.rs unit-tests the order)
    env = env_for(home, tmp_path)
    result = run_rust("check-credentials", "", root, env)
    assert result.returncode == 0 and result.stdout.strip() == ""


def test_add_credentials_merges_instead_of_overwriting(tmp_path):
    home = tmp_path / "home"
    (home / ".collide").mkdir(parents=True)
    creds = home / ".collide" / "credentials.json"
    creds.write_text(json.dumps({"https://one#ws1": "keep_me"}))
    fragment = tmp_path / "fragment.json"
    fragment.write_text(json.dumps({"https://two#ws2": "new_token"}))

    env = env_for(home, tmp_path)
    result = run_rust("add-credentials", "", tmp_path, env)
    assert result.returncode == 1, "an empty fragment on stdin must be refused"

    result = subprocess.run([str(BINARY), "add-credentials", str(fragment)],
                            cwd=tmp_path, env=env, capture_output=True, text=True, encoding="utf-8")
    assert result.returncode == 0
    merged = json.loads(creds.read_text())
    assert merged == {"https://one#ws1": "keep_me", "https://two#ws2": "new_token"}


def test_check_credentials_speaks_up_only_when_it_cannot_report(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    quiet = run_rust("check-credentials", "", root, env)
    assert quiet.stdout.strip() == "", "a usable credential must stay silent"

    (home / ".collide" / "credentials.json").write_text(json.dumps({"https://elsewhere": "x"}))
    loud = run_rust("check-credentials", "", root, env)
    assert "no usable hook credential" in loud.stdout
    assert loud.returncode == 0, "a session start must never be disturbed"


def test_the_binary_starts_fast(tmp_path, fake_server, capsys):
    """The whole point: these fire on every tool call, so process startup is
    the cost, not the logic."""
    import time

    root, home = make_repo(tmp_path, fake_server.url)
    stdin = json.dumps({"tool_name": "Read", "tool_input": {"file_path": "nope.py"}, "cwd": str(root)})
    env = env_for(home, tmp_path)

    def best(cmd, n=12):
        timing = []
        for _ in range(n):
            start = time.perf_counter()
            subprocess.run(cmd, input=stdin, cwd=root, env=env, capture_output=True, text=True, encoding="utf-8")
            timing.append(time.perf_counter() - start)
        return min(timing) * 1000

    rust = best([str(BINARY), "gate"])
    with capsys.disabled():
        print(f"\n  gate hook startup — {rust:.1f}ms")
    # a Python interpreter alone spent ~33ms booting, out of a 200ms gate budget
    assert rust < 100


# ----------------------------------------------------------- cork evaluate

def test_cork_evaluate_is_cork_eval(tmp_path):
    # the plugin's skills run `cork evaluate`: the Claude plugin directory
    # reads a command that starts `eval` as the shell's eval
    home = tmp_path / "home"
    home.mkdir()
    env = env_for(home, tmp_path)
    answers = {name: run_rust(name, "", tmp_path, env, "--show") for name in ("eval", "evaluate", "score")}
    assert "no eval yet" in answers["eval"].stdout, answers["eval"].stdout
    for name, answer in answers.items():
        assert (answer.returncode, answer.stdout) == (answers["eval"].returncode, answers["eval"].stdout), name


# ---------------------------------------------------- the pre-commit gate

def git_repo(root: Path) -> None:
    subprocess.run(["git", "init", "-q"], cwd=root, check=True)
    subprocess.run(["git", "config", "user.email", "t@example.com"], cwd=root, check=True)
    subprocess.run(["git", "config", "user.name", "T"], cwd=root, check=True)


def precommit_rust(root: Path, env: dict, server: FakeServer):
    server.reset()
    result = run_rust("pre-commit", "", root, env)
    return result, list(server.requests)


@pytest.mark.skipif(shutil.which("git") is None, reason="git is required")
def test_pre_commit_allows_a_clean_commit(tmp_path, fake_server):
    fake_server.http.canned["/gate"] = {"allow": True}
    root, home = make_repo(tmp_path, fake_server.url)
    git_repo(root)
    (root / "a.py").write_text("x = 1\n")
    subprocess.run(["git", "add", "a.py"], cwd=root, check=True)
    env = {**env_for(home, tmp_path), "PWD": str(root)}
    rs, rs_reqs = precommit_rust(root, env, fake_server)
    assert rs.returncode == 0
    assert [r["payload"]["path"] for r in rs_reqs] == ["a.py"]


@pytest.mark.skipif(shutil.which("git") is None, reason="git is required")
def test_pre_commit_blocks_and_names_every_colliding_file(tmp_path, fake_server):
    fake_server.http.canned["/gate"] = {"allow": False, "reason": "bob is renaming parse_row"}
    root, home = make_repo(tmp_path, fake_server.url)
    git_repo(root)
    for name in ("a.py", "b.ts"):
        (root / name).write_text("x = 1\n")
    subprocess.run(["git", "add", "a.py", "b.ts"], cwd=root, check=True)
    env = {**env_for(home, tmp_path), "PWD": str(root)}
    rs, rs_reqs = precommit_rust(root, env, fake_server)
    assert rs.returncode == 1
    assert "2 staged file(s) collide" in rs.stderr
    assert "a.py: bob is renaming parse_row" in rs.stderr
    assert "git commit --no-verify" in rs.stderr


@pytest.mark.skipif(shutil.which("git") is None, reason="git is required")
def test_pre_commit_fails_open_when_the_server_is_down(tmp_path):
    root, home = make_repo(tmp_path, "http://127.0.0.1:9")
    git_repo(root)
    (root / "a.py").write_text("x = 1\n")
    subprocess.run(["git", "add", "a.py"], cwd=root, check=True)
    env = {**env_for(home, tmp_path), "PWD": str(root)}
    assert run_rust("pre-commit", "", root, env).returncode == 0


# --------------------------------------------------------- the disk watcher

@pytest.mark.skipif(shutil.which("git") is None, reason="git is required")
def test_watch_reports_only_what_actually_changed(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    git_repo(root)
    (root / "a.py").write_text("x = 1\n")
    (root / "b.ts").write_text("export const y = 2\n")
    (root / "notes.txt").write_text("not a language we parse\n")
    env = env_for(home, tmp_path)
    state = tmp_path / "watch-state.json"

    fake_server.reset()
    first = run_rust_watch(root, state, env, fake_server)
    assert first.returncode == 0
    reported = sorted(r["payload"]["path"] for r in fake_server.requests)
    assert reported == ["a.py", "b.ts"], "only allowlisted languages are reported"
    assert fake_server.requests[0]["payload"]["agent"] == "collide-watch", (
        "the watch identity is what marks an edit disk-confirmed"
    )

    # nothing moved: a second pass must be silent
    fake_server.reset()
    assert run_rust_watch(root, state, env, fake_server).returncode == 0
    assert fake_server.requests == []

    # one file changes: exactly one report
    fake_server.reset()
    (root / "a.py").write_text("x = 2\n")
    assert run_rust_watch(root, state, env, fake_server).returncode == 0
    assert [r["payload"]["path"] for r in fake_server.requests] == ["a.py"]


def test_the_dependents_tests_run_detached_and_post_a_verdict(tmp_path, fake_server):
    """Behavioural breakage with zero model tokens: /report hands back a
    `verify` plan (the changed symbol's dependents and the test files that
    reach them), the hook runs those tests in a detached process and posts
    /verify with what passed and what failed. Nothing is printed to the
    agent, and the write path spawns the run on its own when the plan arrives."""
    import sys

    root, home = make_repo(tmp_path, fake_server.url)
    (root / "tests").mkdir()
    (root / "tests" / "test_ok.py").write_text("def test_ok():\n    assert 1 == 1\n")
    (root / "tests" / "test_bad.py").write_text("def test_bad():\n    assert 1 == 2\n")
    (root / "tests" / "spec.rb").write_text("# no runner is mapped for ruby\n")
    env = env_for(home, tmp_path, {"COLLIDE_PYTEST_PYTHON": sys.executable})
    plan = {"path": "pkg/core.py", "symbols": ["pkg/core.py::compute_tax"], "dependents": ["pkg/app.py"],
            "tests": ["tests/test_bad.py", "tests/test_ok.py", "tests/spec.rb"], "uncovered": [], "budget_s": 240.0}

    def posted():
        return [r["payload"] for r in fake_server.requests if r["path"] == "/verify"]

    fake_server.reset()
    rs = subprocess.run([str(BINARY), "verify-tests", str(root), "sess-v", json.dumps(plan)],
                        cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=120)
    assert rs.returncode == 0 and rs.stdout == "", (rs.stdout, rs.stderr)
    [body] = posted()
    assert body["passed"] == ["tests/test_ok.py"] and body["failed"] == ["tests/test_bad.py"], json.dumps(body)
    assert body["skipped"] == ["tests/spec.rb"], "a test file with no runner mapped is skipped, never guessed"
    assert body["symbols"] == plan["symbols"] and body["path"] == "pkg/core.py" and body["session"] == "sess-v"
    assert body["command"] == "pytest", body["command"]
    assert body["timed_out"] is False and body["elapsed_ms"] >= 0

    # the write path: a plan in the /report answer spawns the run without
    # anyone asking, and the agent's output carries nothing about it
    fake_server.http.canned["/report"] = {"ok": True, "parse": "clean", "verify": plan}
    (root / "pkg").mkdir(exist_ok=True)
    (root / "pkg" / "core.py").write_text("def compute_tax(items, rate=0.2):\n    return sum(items) * rate\n")
    stdin = json.dumps({"tool_name": "Edit", "tool_input": {"file_path": str(root / "pkg" / "core.py")},
                        "cwd": str(root), "session_id": "sess-w"})
    fake_server.reset()
    result = run_rust("report", stdin, root, env)
    assert result.returncode == 0, result.stderr
    assert "verify" not in result.stdout and "pytest" not in result.stdout, result.stdout
    deadline = time.time() + 30
    while time.time() < deadline and not posted():
        time.sleep(0.2)
    [body] = posted()
    assert body["session"] == "sess-w" and body["failed"] == ["tests/test_bad.py"], body
    fake_server.http.canned.pop("/report", None)


def test_the_check_runs_detached_and_classifies_the_run(tmp_path, fake_server):
    """After a batch of writes the repo's own check runs DETACHED and its
    verdict rides the next hook event — the agent never waits and never
    spends a message asking. What already failed before the session started
    is "not yours"; a fresh failure is newly failing, with the traceback's
    key lines and a pending note when it names a module not on disk yet; the
    identical failure twice is said once; a pass says so and stamps the
    writes verified."""
    import shutil

    root, home = make_repo(tmp_path, fake_server.url)
    cfg = json.loads((root / ".collide" / "config.json").read_text())
    cfg["verify"] = "sh check.sh"
    (root / ".collide" / "config.json").write_text(json.dumps(cfg))
    (root / "check.sh").write_text(
        "#!/bin/sh\n"
        "echo 'FAILED tests/spec.py::test_legacy - assert 1 == 2'\n"          # fails before and after: not yours
        "if [ -f auth/session.py ] && [ ! -f data/store.py ]; then\n"         # the first write breaks two tests
        "echo \"FAILED tests/spec.py::test_save - ModuleNotFoundError: No module named 'data.store'\"\n"
        "echo \"FAILED tests/spec.py::test_owner - AttributeError: 'Session' object has no attribute 'token'\"\n"
        "fi\n"
        "exit 1\n")
    (root / "auth").mkdir()
    env = env_for(home, tmp_path)
    session = "sessXYZ12345"
    fake_server.http.canned["/attribute"] = {"ok": True, "files": {
        "tests/spec.py": {"user": "t@example.com", "agent": "collide-report-hook", "age_s": 40.0, "mine": False, "same_user": True}}, "facts": {
        "Session": {"path": "auth/session.py", "signature": "class Session", "params": [], "doc": "Opaque bundle."}}}
    fake_server.http.canned["/verified"] = {"ok": True, "stamped": 1}

    def rs_check(run_id, paths):
        return subprocess.run([str(BINARY), "check", str(root), session, run_id, json.dumps(paths)],
                              cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)

    batch = json.dumps({"hook_event_name": "PostToolBatch", "session_id": session, "cwd": str(root),
                        "tool_calls": [{"tool_name": "Write", "tool_input": {"file_path": str(root / "auth" / "session.py")},
                                        "tool_response": {}}]})
    read = json.dumps({"hook_event_name": "PostToolUse", "session_id": session, "cwd": str(root), "tool_name": "Read",
                       "tool_input": {"file_path": str(root / "auth" / "session.py")}, "tool_response": {}})
    state_dir = home / ".collide" / "check"

    def context(result) -> str:
        return json.loads(result.stdout)["hookSpecificOutput"]["additionalContext"] if result.stdout.strip() else ""

    def scenario(run_baseline, run_check, run_hook):
        shutil.rmtree(state_dir, ignore_errors=True)
        shutil.rmtree(root / "data", ignore_errors=True)
        (root / "auth" / "session.py").unlink(missing_ok=True)
        fake_server.reset()
        assert run_baseline("baseline", []).returncode == 0            # SessionStart's detached baseline
        state = json.loads(next(state_dir.glob("*.json")).read_text())
        assert state["baseline"] == {"ok": False, "failing": ["tests/spec.py::test_legacy"]}
        (root / "auth" / "session.py").write_text("class Session:\n    pass\n")   # the agent's first write
        # the batch hook itself: spawns, waits at most the known duration, and here has nothing to deliver yet
        first = run_hook(batch)
        assert first.returncode == 0
        time.sleep(1.0)                                                  # let the detached run land
        run_id = json.loads(next(state_dir.glob("*.json")).read_text())["run_id"]
        # a fast check lands inside the batch event itself (the grace wait);
        # a slower one rides the next event — either way, no step spent
        verdict = context(first) or context(run_hook(read))
        again = run_check(run_id, ["auth/session.py"])                   # same failure, said once
        assert again.returncode == 0
        second = context(run_hook(read))
        (root / "data").mkdir(exist_ok=True); (root / "data" / "store.py").write_text("def save_doc():\n    pass\n")
        assert run_check(run_id, ["data/store.py"]).returncode == 0
        third = context(run_hook(read))
        posted = [(r["path"], r["payload"]) for r in fake_server.requests if r["path"] in ("/verified", "/attribute")]
        return verdict, second, third, posted

    verdict, second, third, posted = scenario(rs_check, rs_check, lambda s: run_rust("report", s, root, env))
    assert verdict.startswith("Cork check (`sh check.sh`, ") and ": FAILED" in verdict
    assert "newly failing (2): tests/spec.py::test_save, tests/spec.py::test_owner" in verdict
    assert "likely pending: module data.store is not on disk yet" in verdict
    assert "fact: class Session — Opaque bundle.   (auth/session.py)" in verdict
    assert "introduced by another session of yours writing tests/spec.py just now, not by you" in verdict, verdict
    assert "already failing before you started (not yours): tests/spec.py::test_legacy" in verdict
    assert "same failure as after your previous write" in second and "already failing" not in second
    assert third.startswith("Cork check (`sh check.sh`, ") and "FAILED" in third
    assert "now passing: tests/spec.py::test_save, tests/spec.py::test_owner" in third, third
    assert "already failing" not in third, "pre-existing failures are said once"
    paths = [p for p, _ in posted]
    assert paths.count("/verified") == 3 and "/attribute" in paths, paths
    verified = [pl for p, pl in posted if p == "/verified"]
    assert verified[0]["ok"] is False and verified[0]["paths"] == ["auth/session.py"] and verified[0]["command"] == "sh check.sh"
    assert [pl["symbols"] for p, pl in posted if p == "/attribute"][0] == ["Session"]


# Real prompts, and what each must and must not yield. Every case is drawn
# from a recorded session or from a class of false positive measured over 312
# of them: precision went 0.54 -> 0.65 by refusing to treat a capitalized
# English word as a name. The hook is driven over this table and must agree
# with it exactly.
IDENTIFIER_CASES = [
    # paths keep the leading dot the map stores them under
    ("look at .collide/report_hook.py and server/cork-hooks/src/prompt.rs",
     [".collide/report_hook.py", "server/cork-hooks/src/prompt.rs"]),
    # a marked non-name is not a name
    ("the `/hooks` dir and `claude/` folder and `changed` flag", []),
    # a screenshot proposes nothing: no PM, no AM, no png
    ("Screenshot 2026-09-17 at 12.42.34 PM.png shows the AM run", []),
    # repo-data extensions are real tracked files; package.json stays stoplisted
    ("read CLAUDE.md and Cargo.toml then package.json", ["CLAUDE.md", "Cargo.toml"]),
    # a qualified name is split, never sent whole, and no bare generic escapes
    ("`Store::get` and `brief::brief` and `JSON.parse` and `Utc::now`", []),
    ("jobs run with settings.REGION and region.startswith('eu') and $target.path", []),
    # THE hard constraint: Collide's own vocabulary is this repo's code
    ('blast_radius(repo_id="swarm-joint-v5", path=..., symbol=...) or get_symbol(...)',
     ["blast_radius", "repo_id", "get_symbol"]),
    # a pasted error blob still carries two real symbols
    ('{"error":"invalid_request","error_description":"unknown client_id or unregistered redirect_uri"}',
     ["invalid_request", "error_description", "client_id", "redirect_uri"]),
    # a leading underscore is newly reachable
    ("fix _prompt_identifiers in report_hook.py and prompt_identifiers in prompt.rs",
     ["report_hook.py", "prompt.rs", "_prompt_identifiers", "report_hook", "prompt_identifiers"]),
    # capitalized English is prose, whatever it exact-matches
    ("Collide's hooks are installed. European tenants. Use Bash and Edit. Background Session Firebase.", []),
    # a URL names no file in this repo
    ("see https://github.com/lithometric/collide/blob/main/server/app.py#L10 for the fix", []),
    # a slug, a sha and a shell verb
    ("the header `x-collide-via` and sha `c92f38b` and `grep` for it", []),
    # the deliberate non-regression: bare backticked feature names survive
    ("`doc`, `recap`, `remember` in the sidebar", ["doc", "recap", "remember"]),
    # an absolute path is taken whole; brief.rs matches it by suffix
    ("check /Users/alice/Documents/GitHub/collide/server/cork-rs/src/insights.rs",
     ["/Users/alice/Documents/GitHub/collide/server/cork-rs/src/insights.rs"]),
    # CamelCase survives; SCREAMING_SNAKE is newly reachable
    ("ToolSearch and GitHub and MAX_PROMPT_IDENTIFIERS=40", ["ToolSearch", "GitHub", "MAX_PROMPT_IDENTIFIERS"]),
    # slugs and path segments stay out
    ("swarm-joint-v5b and mod-13 are slugs", []),
    # a code fragment yields its one real name
    ("`return x * FACTOR_5 * (-1 if tenant.endswith(\'-eu\') else 1)`", ["FACTOR_5"]),
]


def test_a_foreign_harness_is_translated_at_both_edges(tmp_path, fake_server):
    """Cursor names its events in camelCase, calls the shell tool Shell, and
    reads a JSON decision on stdout rather than an exit code. One hook serves
    it: the payload is translated in, the answer is rendered out, and every
    branch in between speaks the one canonical vocabulary. Claude Code takes no
    flag at all, so every artifact already committed keeps working untouched."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "a.py").write_text("def a():\n    return 1\n")
    env = env_for(home, tmp_path)
    fake_server.http.canned["/brief"] = {"ok": True, "modules": 1, "total": 1, "paths": ["a.py"],
                                         "text": "Collide briefing — acme/repo: scoped"}
    fake_server.http.canned["/gate"] = {"allow": False, "reason": "another session renamed compute"}

    # Cursor's own spelling of a prompt submit, and of the shell tool
    cursor_prompt = json.dumps({"hook_event_name": "beforeSubmitPrompt", "sessionId": "curs01",
                                "workspace_root": str(root), "user_message": "fix `compute` in a.py"})
    cursor_write = json.dumps({"hook_event_name": "preToolUse", "sessionId": "curs01",
                               "workspace_root": str(root), "tool": "Write",
                               "tool_args": {"file_path": str(root / "a.py")}})

    # in: camelCase event, sessionId, workspace_root and user_message all land
    fake_server.reset()
    briefed = run_rust("report", cursor_prompt, root, env, "--harness", "cursor")
    posted = [r["payload"] for r in fake_server.requests if r["path"] == "/brief"]
    assert posted and posted[0]["identifiers"] == ["a.py", "compute"], posted
    # out: Cursor reads additional_context, not hookSpecificOutput
    assert json.loads(briefed.stdout) == {"additional_context": "Collide briefing — acme/repo: scoped"}, briefed.stdout

    for name, gate in (("rs", lambda stdin, *a: run_rust("gate", stdin, root, env, *a)),):
        # out: a block is a JSON decision on stdout with exit 0, never exit 2
        fake_server.reset()
        blocked = gate(cursor_write, "--harness", "cursor")
        decision = json.loads(blocked.stdout)
        assert blocked.returncode == 0, (name, blocked.returncode, blocked.stdout)
        assert decision["permission"] == "deny" and "renamed compute" in decision["agent_message"], (name, decision)

        # Claude Code is unchanged: stderr and exit 2, no flag, no stdout
        fake_server.reset()
        claude_write = json.dumps({"hook_event_name": "PreToolUse", "session_id": "cl01", "cwd": str(root),
                                   "tool_name": "Write", "tool_input": {"file_path": str(root / "a.py")}})
        native = gate(claude_write)
        assert native.returncode == 2 and native.stdout == "" and "renamed compute" in native.stderr, (name, native)


def test_configchange_reports_the_hooks_are_live(tmp_path, fake_server):
    """The agent writes Collide's hooks into settings.json and the harness
    reloads them mid-session; this hook firing is the proof they loaded. The
    hook posts it once per session, says nothing (the event discards context),
    and stays silent for a settings edit that has nothing to do with Collide."""
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    collide_settings = root / ".claude" / "settings.json"
    collide_settings.parent.mkdir(parents=True, exist_ok=True)
    collide_settings.write_text(json.dumps({"hooks": {"PostToolUse": [
        {"matcher": "Edit|Write", "hooks": [{"type": "command", "command": "python3 .collide/report_hook.py"}]}]}}))
    unrelated = root / "other.json"
    unrelated.write_text(json.dumps({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "echo hi"}]}]}}))
    state_dir = home / ".collide" / "check"

    def event(path, session):
        return json.dumps({"hook_event_name": "ConfigChange", "session_id": session, "cwd": str(root),
                           "source": "project_settings", "file_path": str(path)})

    for name, run_hook in (("rs", lambda stdin: run_rust("report", stdin, root, env)),):
        import shutil
        shutil.rmtree(state_dir, ignore_errors=True)
        session = f"sesCFG{name}"
        fake_server.reset()
        first = run_hook(event(collide_settings, session))
        assert first.returncode == 0 and first.stdout == "", (name, first.stdout)
        posted = [r for r in fake_server.requests if r["path"] == "/hook-alive"]
        assert len(posted) == 1, (name, fake_server.requests)
        assert posted[0]["payload"]["event"] == "ConfigChange" and posted[0]["payload"]["source"] == "project_settings"
        assert posted[0]["payload"]["repo_id"] == REPO_ID and posted[0]["payload"]["session"] == session
        # ConfigChange fires on every settings write; it is reported once
        fake_server.reset()
        assert run_hook(event(collide_settings, session)).returncode == 0
        assert not [r for r in fake_server.requests if r["path"] == "/hook-alive"], name
        # a settings file that never mentions Collide is not evidence about it
        shutil.rmtree(state_dir, ignore_errors=True)
        fake_server.reset()
        assert run_hook(event(unrelated, session)).returncode == 0
        assert not [r for r in fake_server.requests if r["path"] == "/hook-alive"], name


def test_the_hook_extracts_the_right_identifiers_from_a_prompt(tmp_path, fake_server):
    """The prompt-scoped briefing is only as good as what it decides is a name.
    A false positive costs a briefing slot, and a capitalized English word that
    exact-matches a symbol scores above the strong-match threshold unaided —
    which is how `Likely` once pulled in collisions.rs. Shape is the evidence:
    an underscore, real internal capitals, a path, or the author's backticks."""
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    fake_server.http.canned["/brief"] = {"ok": True, "modules": 0, "total": 0, "paths": [], "text": ""}

    def extracted(run_hook, prompt, session):
        fake_server.reset()
        run_hook(json.dumps({"hook_event_name": "UserPromptSubmit", "session_id": session,
                             "cwd": str(root), "prompt": prompt}))
        for request in fake_server.requests:
            if request["path"] == "/brief" and "identifiers" in request["payload"]:
                return request["payload"]["identifiers"]
        return []

    for index, (prompt, expected) in enumerate(IDENTIFIER_CASES):
        rs = extracted(lambda stdin: run_rust("report", stdin, root, env), prompt, f"sesRS{index:04d}")
        assert rs == expected, (prompt, rs, expected)


def test_prompt_briefing_and_grep_companion(tmp_path, fake_server):
    """At prompt submit the hook extracts identifiers from the prompt —
    paths, snake_case, CamelCase and what the author backticked, never the
    prose — sends them (and what the session-start briefing already showed)
    to /brief, and prints the answer as context. After a grep it sends the
    searched name to /attribute and appends the map's structured answer to
    the presence path's note, same step."""
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    # the code the map describes, in this checkout: a map answer is printed
    # as this copy has it, never about a symbol this copy does not have
    for rel, text in {"data/store.py": 'def save_doc(session, doc):\n    """Stores doc."""\n    return doc\n',
                      "ui/app.py": "from data.store import save_doc\n\ndef render_home(session):\n    return save_doc(session, None)\n",
                      "ui/actions.py": "from data.store import save_doc\n\ndef add_note(session, doc):\n    return save_doc(session, doc)\n"}.items():
        (root / rel).parent.mkdir(parents=True, exist_ok=True)
        (root / rel).write_text(text)
    session = "sessPROMPT01"
    fake_server.http.canned["/brief"] = {"ok": True, "modules": 1, "total": 1, "paths": ["data/store.py"],
                                         "text": "Collide briefing — acme, scoped to your prompt: 1 of 1 module(s) match save_doc.\ndata/store.py — matches save_doc; t, just now\n  def save_doc(session, doc)"}
    fake_server.http.canned["/attribute"] = {"ok": True, "files": {}, "facts": {
        "save_doc": {"path": "data/store.py", "signature": "def save_doc(session, doc)", "doc": "Stores doc.",
                     "callers": ["ui/app.py::render_home", "ui/actions.py::add_note"]}}}
    prompt = json.dumps({"hook_event_name": "UserPromptSubmit", "session_id": session, "cwd": str(root),
                         "prompt": "Implement data/store.py so `python3 -m tests.check` passes: use auth.session.current_user and "
                                   "the Session class, e.g. save_doc(session, doc). Do not touch ui/app.py."})
    grep = json.dumps({"hook_event_name": "PostToolUse", "session_id": session, "cwd": str(root), "tool_name": "Bash",
                       "tool_input": {"command": "grep -rn \"save_doc\" data/ ui/"}, "tool_response": "data/store.py:5:def save_doc"})
    state_dir = home / ".collide" / "check"

    def scenario(run_hook):
        import shutil
        shutil.rmtree(state_dir, ignore_errors=True)
        fake_server.reset()
        # the session-start briefing already showed auth/session.py: the prompt one must exclude it
        state_dir.mkdir(parents=True)
        (state_dir / f"{session[:8]}.json").write_text(json.dumps({"briefed_paths": ["auth/session.py"]}))
        briefed = run_hook(prompt)
        grepped = run_hook(grep)
        reqs = [(r["path"], r["payload"]) for r in fake_server.requests if r["path"] in ("/brief", "/attribute")]
        state = json.loads((state_dir / f"{session[:8]}.json").read_text())
        return briefed, grepped, reqs, state["briefed_paths"]

    briefed, grepped, reqs, briefed_paths = scenario(lambda s: run_rust("report", s, root, env))
    assert briefed_paths == ["auth/session.py", "data/store.py"]
    assert briefed.stdout.startswith("Collide briefing — acme, scoped to your prompt")
    brief_payload = dict(reqs[0][1])
    assert reqs[0][0] == "/brief" and brief_payload["exclude"] == ["auth/session.py"]
    # `Session` and the dotted `auth.session.current_user` are deliberately gone:
    # a capitalized word is prose whatever it exact-matches, and the briefing
    # can match no dotted form, so only its real tail `current_user` is sent.
    # ui/app.py too: the prompt puts it off limits ("Do not touch ui/app.py"),
    # and code a task must leave alone is not what it is about
    assert brief_payload["identifiers"] == ["data/store.py", "current_user",
                                            "save_doc"], brief_payload["identifiers"]
    # the map's answer is a read not sent: the session rides along so the server prices it against this session
    assert reqs[1][0] == "/attribute" and reqs[1][1]["symbols"] == ["save_doc"] and reqs[1][1]["session"] == session, reqs[1]
    note = json.loads(grepped.stdout)["hookSpecificOutput"]["additionalContext"]
    assert note == ("Cork map — `save_doc` (data/store.py:1-3): def save_doc(session, doc) — Stores doc. "
                    "· callers: ui/app.py::render_home, ui/actions.py::add_note"), note


def test_gate_hooks_send_their_session_and_reads_carry_a_recent_writer(tmp_path, fake_server):
    """Both gate hooks tell the server which session is writing, so another
    session of the same user counts as another agent. And when the map
    answers a Read with `recent_write` — another agent wrote this file moments
    ago — the report hook appends a note to the read."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "src").mkdir(exist_ok=True)
    (root / "src" / "app.py").write_text("def handle(payload):\n    return payload\n")
    env = env_for(home, tmp_path)
    write = json.dumps({"hook_event_name": "PreToolUse", "session_id": "sessGATE01", "cwd": str(root), "tool_name": "Edit",
                        "tool_input": {"file_path": str(root / "src" / "app.py"), "old_string": "a", "new_string": "b"}})
    fake_server.http.canned["/gate"] = {"allow": True, "path": "src/app.py"}
    fake_server.reset()
    run_rust("gate", write, root, env)
    rs_gate = [r["payload"] for r in fake_server.requests if r["path"] == "/gate"]
    # and what the write does to the file, by name (a rename here), never
    # text: the rename again under breaks, for the callers elsewhere it reaches
    assert rs_gate == [{"repo_id": REPO_ID, "path": "src/app.py", "session": "sessGATE01", "lands": True,
                        "write": {"adds": [], "changes": ["handle", "hbndle"],
                                  "breaks": [{"symbol": "handle", "kind": "renamed", "new_name": "hbndle"}]}}], rs_gate

    fake_server.http.canned["/observe"] = {"ok": True, "files": [{"path": "src/app.py", "parse": "clean", "map": "unchanged"}],
                                           "recent_write": {"user": "t@example.com", "agent": "collide-report-hook",
                                                            "age_s": 30.0, "mine": False, "same_user": True}}
    read = json.dumps({"hook_event_name": "PostToolUse", "session_id": "sessGATE01", "cwd": str(root), "tool_name": "Read",
                       "tool_input": {"file_path": str(root / "src" / "app.py")}, "tool_response": {}})
    rs = run_rust("report", read, root, env)
    note = json.loads(rs.stdout)["hookSpecificOutput"]["additionalContext"]
    # named as the reader knows them, never by the hook that reported the edit
    assert note == ("Cork: another session of yours wrote src/app.py just now; what you just read "
                    "includes their change. Build on it: keep their lines and make your own edit now, there is nothing to "
                    "wait for. Say so to the user if it changes what you do."), note


def test_deltas_ride_the_next_event(tmp_path, fake_server):
    """The hook asks /deltas on every tool event with the session's cursor,
    prepends the lines to the event's own note, and advances the cursor."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "src").mkdir(exist_ok=True)
    (root / "src" / "app.py").write_text("def handle(payload):\n    return payload\n")
    env = env_for(home, tmp_path)
    session = "sessDELTA01"
    fake_server.http.canned["/deltas"] = {"ok": True, "ts": 1700000000.5, "count": 1, "lines": [
        "Collide deltas since your last step — 1 change(s) by other agents in what you are working on:",
        "Δ data/store.py::save_doc signature → def save_doc(session, doc, region) — another session of yours, just now · you use it from src/app.py"]}
    fake_server.http.canned["/observe"] = {"ok": True, "files": [{"path": "src/app.py", "parse": "clean", "map": "unchanged"}]}
    read = json.dumps({"hook_event_name": "PostToolUse", "session_id": session, "cwd": str(root), "tool_name": "Read",
                       "tool_input": {"file_path": str(root / "src" / "app.py")}, "tool_response": {}})
    state_dir = home / ".collide" / "check"

    def scenario(run_hook):
        import shutil
        shutil.rmtree(state_dir, ignore_errors=True)
        fake_server.reset()
        result = run_hook(read)
        asked = [r["payload"] for r in fake_server.requests if r["path"] == "/deltas"]
        state = json.loads((state_dir / f"{session[:8]}.json").read_text())
        return result, asked, state.get("deltas_ts")

    result, asked, cursor = scenario(lambda s: run_rust("report", s, root, env))
    # v74: `told` lists the facts this session already heard, so none is said twice
    assert asked == [{"repo_id": REPO_ID, "session": session, "since_ts": 0.0, "budget": 1500, "told": [], "lands": True}], asked
    assert cursor == 1700000000.5
    note = json.loads(result.stdout)["hookSpecificOutput"]["additionalContext"]
    assert note.startswith("Collide deltas since your last step — 1 change(s)") and "Δ data/store.py::save_doc signature" in note, note


def test_apply_expands_a_recipe_template_and_saves_it(tmp_path, fake_server):
    """`apply --at core/mod5.py::compute --save-recipe NAME` with $target /
    $caller ops: the callers come from /callers, the batch is computed and
    written for THIS target, and after the check passes the template is
    posted to /recipe. `apply --recipe ID --at …` fetches the template and
    does the same with no ops on the command line."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "core").mkdir(); (root / "services").mkdir(); (root / "handlers").mkdir()
    (root / "core" / "mod5.py").write_text("FACTOR = 5\n\n\ndef compute(x):\n    return x * FACTOR\n")
    (root / "services" / "svc5.py").write_text("from core.mod5 import compute\n\n\ndef serve(x):\n    return compute(x)\n")
    (root / "handlers" / "h5.py").write_text("from services.svc5 import serve as serve_a\n\n\ndef handle(payload):\n    return serve_a(payload[\"x\"])\n")
    git = ["git", "-c", "user.email=t@example.com", "-c", "user.name=t"]
    subprocess.run(git + ["init", "-q"], cwd=root, check=True)
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    subprocess.run(git + ["commit", "-qm", "init"], cwd=root, check=True)
    env = env_for(home, tmp_path)
    template = ('[{"op":"add_param","path":"$target.path","symbol":"$target","name":"region","call_arg":"region"},'
                '{"op":"add_param","path":"$caller.path","symbol":"$caller","name":"region"},'
                '{"op":"pass_arg","path":"$caller.path","symbol":"$caller","arg":"payload[\\"region\\"]","in":["handlers/"]},'
                '{"op":"pass_arg","path":"$caller.path","symbol":"$caller","arg":"settings.REGION","in":["jobs/"],"optional":true}]')
    fake_server.http.canned["/callers"] = {"ok": True, "callers": [{"path": "services/svc5.py", "symbol": "serve"}]}
    fake_server.http.canned["/intent/declare"] = {"intent_id": "i-1"}
    fake_server.http.canned["/report"] = {"ok": True}
    fake_server.http.canned["/recipe"] = {"ok": True, "id": "R-abc123", "replay": "collide-hook apply --recipe R-abc123 --at <path>::compute"}
    fake_server.reset()
    out = subprocess.run([str(BINARY), "apply", "--at", "core/mod5.py::compute", "--save-recipe", "thread region into compute"],
                         input=template, cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)
    result = json.loads(out.stdout)
    assert result["ok"] is True and result["recipe_saved"] == "R-abc123", result
    assert "def compute(x, region):" in (root / "core" / "mod5.py").read_text()
    assert "def serve(x, region):" in (root / "services" / "svc5.py").read_text() and "compute(x, region)" in (root / "services" / "svc5.py").read_text()
    assert 'serve_a(payload["x"], payload["region"])' in (root / "handlers" / "h5.py").read_text()
    posted = {r["path"]: r["payload"] for r in fake_server.requests}
    assert posted["/callers"] == {"repo_id": REPO_ID, "path": "core/mod5.py", "symbol": "compute"}
    # saved as a recipe, every pass_arg is optional: a later target may lack that layer
    saved = [{**op, "optional": True} if op["op"] == "pass_arg" else op for op in json.loads(template)]
    assert posted["/recipe"]["target_symbol"] == "compute" and posted["/recipe"]["ops"] == saved and posted["/recipe"]["files"] == 3
    assert any("pass_arg skipped: no call of serve under jobs/ (optional)" in n for n in result["notes"]), result["notes"]
    assert posted["/recipe"]["applied_at"] == "core/mod5.py::compute"
    # replay on another target with no ops at all
    (root / "core" / "mod6.py").write_text("FACTOR = 6\n\n\ndef compute(x):\n    return x * FACTOR\n")
    (root / "services" / "svc6.py").write_text("from core.mod6 import compute\n\n\ndef serve(x):\n    return compute(x)\n")
    (root / "handlers" / "h6.py").write_text("from services.svc6 import serve\n\n\ndef handle(payload):\n    return serve(payload[\"x\"])\n")
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    fake_server.http.canned["/recipe/get"] = {"ok": True, "id": "R-abc123", "target_symbol": "compute", "ops": json.loads(template)}
    fake_server.http.canned["/callers"] = {"ok": True, "callers": [{"path": "services/svc6.py", "symbol": "serve"}]}
    fake_server.reset()
    out = subprocess.run([str(BINARY), "apply", "--recipe", "R-abc123", "--at", "core/mod6.py::compute"],
                         cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)
    result = json.loads(out.stdout)
    assert result["ok"] is True and result["recipe"] == "R-abc123", result
    assert "def compute(x, region):" in (root / "core" / "mod6.py").read_text()
    assert "def serve(x, region):" in (root / "services" / "svc6.py").read_text()
    assert 'serve(payload["x"], payload["region"])' in (root / "handlers" / "h6.py").read_text()
    assert [r["path"] for r in fake_server.requests][:2] == ["/recipe/get", "/callers"]


def run_rust_watch(root: Path, state: Path, env: dict, server: FakeServer):
    return subprocess.run(
        [str(BINARY), "watch", "--once", "--root", str(root), "--state-file", str(state)],
        cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60,
    )


def test_watch_refuses_to_start_without_configuration(tmp_path):
    empty = tmp_path / "bare"
    empty.mkdir()
    env = {"PATH": os.environ.get("PATH", ""), "HOME": str(tmp_path), "TMPDIR": str(tmp_path)}
    result = subprocess.run([str(BINARY), "watch", "--once", "--root", str(empty)],
                            cwd=empty, env=env, capture_output=True, text=True, encoding="utf-8", timeout=30)
    assert result.returncode == 2
    assert "--server" in result.stderr


def test_a_source_read_ships_its_structure_to_the_map(tmp_path, fake_server):
    """A read of a file the parser knows joins the map: the hook posts its
    structure to /observe (presence rides along server-side), and neither
    posts a bare presence ping for it any more. README.md above stays a
    path-only presence ping — the map has no use for prose."""
    root, home = make_repo(tmp_path, fake_server.url)
    target = root / "pkg.py"
    target.write_text("def f():\n    return 1\n")
    stdin = json.dumps({
        "tool_name": "Read", "tool_input": {"file_path": str(target)}, "cwd": str(root),
    })
    rs, rs_reqs = report_rust(stdin, root, env_for(home, tmp_path), fake_server)
    assert [r["path"] for r in rs_reqs] == ["/observe"]
    assert rs_reqs[0]["payload"]["path"] == "pkg.py"
    assert "content" not in rs_reqs[0]["payload"]
    assert [s["name"] for s in rs_reqs[0]["payload"]["structure"]["symbols"]] == ["f"]


def test_session_start_indexes_the_tracked_tree(tmp_path, fake_server):
    """At SessionStart the hook sends every tracked source file to /observe in
    one batch, fetches the briefing from /brief, and says one line. It keeps a
    per-checkout memory of what was sent, so the next start sends nothing."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "a.py").write_text("def a():\n    return 1\n")
    (root / "b.py").write_text("from a import a\n\n\ndef b():\n    return a()\n")
    (root / "notes.md").write_text("prose\n")
    git = ["git", "-c", "user.email=t@example.com", "-c", "user.name=t"]
    subprocess.run(git + ["init", "-q"], cwd=root, check=True)
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    subprocess.run(git + ["commit", "-qm", "init"], cwd=root, check=True)
    stdin = json.dumps({"hook_event_name": "SessionStart", "cwd": str(root)})
    env = env_for(home, tmp_path)

    rs, rs_reqs = report_rust(stdin, root, env, fake_server)
    # session start also spawns detached looks that race the briefing, so
    # they are set aside: the waste report's git-history scan (v74, a /land
    # "baseline" post) and the renames look (a /renames post). On the trunk
    # the renames look sends the source paths git tracks (`present`), so the
    # server's map lets go of files that were deleted (#93)
    def detached(r):
        return r["path"] == "/renames" or (r["path"] == "/land" and r["payload"].get("action") == "baseline")
    looks = [r for r in rs_reqs if r["path"] == "/renames"]
    rs_reqs = [r for r in rs_reqs if not detached(r)]
    assert [r["path"] for r in rs_reqs] == ["/observe", "/brief"], rs_reqs
    assert sorted(f["path"] for f in rs_reqs[0]["payload"]["files"]) == ["a.py", "b.py"]
    assert rs_reqs[1]["payload"]["budget"] == 6000
    assert "map indexed 2 source file(s)" in rs.stdout
    # the look, when it arrived in time: the tracked sources, paths only
    for look in looks:
        assert "moves" not in look["payload"], look
        assert look["payload"]["present"]["paths"] == ["a.py", "b.py"], look
    # its own memory in place: nothing to index, still briefed; the one line
    # left is how to hand work on (hooks v97), said at every start
    again, again_reqs = report_rust(stdin, root, env, fake_server)
    assert again.returncode == 0 and again.stdout.startswith("Cork is on here.") and again.stdout.count("\n") == 1, (again.stdout, again_reqs)
    assert [r["path"] for r in again_reqs if not detached(r)] == ["/brief"], "nothing to index, still briefed"
    # a briefing with text lands in the session verbatim
    fake_server.http.canned["/brief"] = {"ok": True, "modules": 1, "total": 1,
                                          "text": "Collide briefing — acme/repo: 1 of 1 module(s) changed recently.\na.py — t, just now\n  def a()"}
    briefed, _ = report_rust(stdin, root, env, fake_server)
    assert briefed.stdout.startswith("Collide briefing — acme/repo"), briefed.stdout
    # the briefing whole, then the handoff line (hooks v97)
    assert "  def a()\nCork is on here." in briefed.stdout, briefed.stdout


def test_session_start_after_a_compaction_resumes(tmp_path, fake_server):
    """A SessionStart whose source is a compaction (or a resume) means the
    agent's context is gone. The hook then says the last check verdict
    first, asks /brief for this session's working set, and forgets what it
    had briefed — the next prompt that names those paths briefs them again."""
    import shutil

    root, home = make_repo(tmp_path, fake_server.url)
    (root / "a.py").write_text("def a():\n    return 1\n")
    git = ["git", "-c", "user.email=t@example.com", "-c", "user.name=t"]
    subprocess.run(git + ["init", "-q"], cwd=root, check=True)
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    subprocess.run(git + ["commit", "-qm", "init"], cwd=root, check=True)
    env = env_for(home, tmp_path)
    state = home / ".collide" / "check" / "sess-com.json"
    before = {"briefed_paths": ["old.py", "seen.py"], "named_paths": ["n.py"], "read_paths": ["seen.py"],
              "last": {"ok": False, "failing": ["tests/test_x.py::test_y"], "sig": "x"}}
    canned = {"ok": True, "modules": 0, "total": 0, "resumed": 1, "shape": False, "paths": ["a.py"],
              "text": "Resuming your session — 1 module(s) in your working set, current facts first:\na.py — t, just now\n  def a()"}
    stdin = json.dumps({"hook_event_name": "SessionStart", "source": "compact", "session_id": "sess-compact", "cwd": str(root)})
    results = {}
    for name, run in (("rs", lambda: run_rust("report", stdin, root, env)),):
        state.parent.mkdir(parents=True, exist_ok=True)
        state.write_text(json.dumps(before))
        shutil.rmtree(home / ".collide" / "index", ignore_errors=True)
        fake_server.reset()
        fake_server.http.canned["/brief"] = canned
        result = run()
        assert result.returncode == 0, result.stderr
        briefs = [r for r in fake_server.requests if r["path"] == "/brief"]
        # `verifies`: the hook checks each symbol line against its copy before printing it (mapcheck.rs)
        assert len(briefs) == 1 and {k: v for k, v in briefs[0]["payload"].items() if k != "branches"} == {"repo_id": REPO_ID, "budget": 6000, "session": "sess-compact", "resume": True, "verifies": True}, briefs
        after = json.loads(state.read_text())
        # old.py was never touched and is forgotten; seen.py was read before the compaction and keeps its
        # place, so that read still settles later; a.py is remembered; the named tail is forgotten the same way
        assert after["briefed_paths"] == ["seen.py", "a.py"] and after["named_paths"] == [], (name, after)
        # what was carried before the compaction is gone from the context; what this start put into it
        # (the whole injection, not only the briefing: hooks v65) is what is carried now
        injected = (len(result.stdout.rstrip("\n").encode()) + 3) // 4
        assert after["brief_tokens"] == after["brief_injected"] == injected, (name, after, injected)
        results[name] = result.stdout
    resumed = ("Cork: map indexed 1 source file(s).\n"
               "Cork: resuming this session — last check FAILED: tests/test_x.py::test_y; fix or re-run it before new work.\n"
               + canned["text"] + "\n")
    # and last, how to hand work on (hooks v97)
    assert results["rs"].startswith(resumed) and results["rs"][len(resumed):].startswith("Cork is on here."), results["rs"]
    # an ordinary start says nothing about resuming and sends no session
    plain = json.dumps({"hook_event_name": "SessionStart", "source": "startup", "session_id": "sess-compact", "cwd": str(root)})
    state.write_text(json.dumps(before))
    fake_server.reset()
    fake_server.http.canned["/brief"] = {"ok": True, "text": "", "paths": [], "modules": 0, "total": 0}
    rs = run_rust("report", plain, root, env)
    # it does send the repo's branches and worktrees, for the dashboard's switchers
    sent = [r["payload"] for r in fake_server.requests if r["path"] == "/brief"]
    assert "resuming" not in rs.stdout and len(sent) == 1 and "session" not in sent[0] and "resume" not in sent[0], sent
    assert {k: sent[0][k] for k in ("repo_id", "budget")} == {"repo_id": REPO_ID, "budget": 6000}
    # branches only: worktrees are not tracked (a worktree is one person's folder)
    assert isinstance(sent[0]["branches"], list) and "worktrees" not in sent[0], sent
    assert json.loads(state.read_text())["briefed_paths"] == ["old.py", "seen.py"]


def test_collide_artifacts_are_never_indexed_or_reported(tmp_path, fake_server):
    """.collide/report_hook.py is committed to every repo setup touches. The
    hook never indexes it at SessionStart, reports a write to it, or observes
    a read of it: it is Collide's file, not the user's code."""
    import shutil

    root, home = make_repo(tmp_path, fake_server.url)
    (root / "a.py").write_text("def a():\n    return 1\n")
    (root / ".collide" / "report_hook.py").write_text("def _run_event(x):\n    return x\n")
    git = ["git", "-c", "user.email=t@example.com", "-c", "user.name=t"]
    subprocess.run(git + ["init", "-q"], cwd=root, check=True)
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    subprocess.run(git + ["commit", "-qm", "init"], cwd=root, check=True)
    env = env_for(home, tmp_path)
    start = json.dumps({"hook_event_name": "SessionStart", "cwd": str(root)})
    write = json.dumps({"hook_event_name": "PostToolUse", "session_id": "s", "cwd": str(root), "tool_name": "Write",
                        "tool_input": {"file_path": str(root / ".collide" / "report_hook.py")}, "tool_response": {}})
    read = json.dumps({"hook_event_name": "PostToolUse", "session_id": "s", "cwd": str(root), "tool_name": "Read",
                       "tool_input": {"file_path": str(root / ".collide" / "report_hook.py")}, "tool_response": {}})
    for name, run in (("rs", lambda stdin: run_rust("report", stdin, root, env)),):
        shutil.rmtree(home / ".collide" / "index", ignore_errors=True)
        fake_server.reset()
        assert run(start).returncode == 0
        observed = [r["payload"] for r in fake_server.requests if r["path"] == "/observe"]
        assert len(observed) == 1 and [f["path"] for f in observed[0]["files"]] == ["a.py"], (name, observed)
        fake_server.reset()
        assert run(write).returncode == 0 and run(read).returncode == 0
        assert not [r for r in fake_server.requests if r["path"] in ("/report", "/observe")], (name, fake_server.requests)


def test_a_passing_baseline_verifies_the_whole_tree(tmp_path, fake_server):
    """The SessionStart baseline runs the repo check before the first write.
    When it passes, the hook stamps every tracked source as verified by that
    command — so the first agent's briefing carries the mark, not only the
    fourth's. A failing baseline stamps nothing."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "a.py").write_text("def a():\n    return 1\n")
    (root / "b.py").write_text("def b():\n    return 2\n")
    (root / "notes.md").write_text("prose\n")
    cfg = json.loads((root / ".collide" / "config.json").read_text()); cfg["verify"] = "true"
    (root / ".collide" / "config.json").write_text(json.dumps(cfg))
    git = ["git", "-c", "user.email=t@example.com", "-c", "user.name=t"]
    subprocess.run(git + ["init", "-q"], cwd=root, check=True)
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    subprocess.run(git + ["commit", "-qm", "init"], cwd=root, check=True)
    env = env_for(home, tmp_path)
    runs = {"rs": lambda: subprocess.run([str(BINARY), "check", str(root), "sess-base", "baseline", "[]"], cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)}
    for name, run in runs.items():
        fake_server.reset()
        assert run().returncode == 0
        verified = [r["payload"] for r in fake_server.requests if r["path"] == "/verified"]
        assert verified == [{"repo_id": REPO_ID, "paths": ["a.py", "b.py"], "command": "true", "ok": True, "baseline": True}], (name, verified)
    cfg["verify"] = "false"
    (root / ".collide" / "config.json").write_text(json.dumps(cfg))
    for name, run in runs.items():
        fake_server.reset()
        assert run().returncode == 0
        assert not [r for r in fake_server.requests if r["path"] == "/verified"], (name, fake_server.requests)


def test_a_prefetch_is_printed_once_and_counted_as_briefed(tmp_path, fake_server):
    """The server predicted the next file and sent its facts: the hook prints
    the text with the write, remember the path as briefed (so a write to it
    without a read is a hit and the text is charged as a briefing), and say
    nothing the second time."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "core.py").write_text("def compute_tax(x):\n    return x\n")
    env = env_for(home, tmp_path)
    text = "Collide prefetch: after core.py, agents usually touch app.py next (4x). Its facts, so you need not open it: def invoice(items)"
    fake_server.http.canned["/report"] = {"ok": True, "parse": "clean", "prefetch": {"path": "app.py", "after": "core.py", "count": 4, "text": text}}
    stdin = json.dumps({"hook_event_name": "PostToolUse", "tool_name": "Edit", "session_id": "sess-prefetch", "cwd": str(root),
                        "tool_input": {"file_path": str(root / "core.py")}})
    state = home / ".collide" / "check" / "sess-pre.json"
    for name, run in (("rs", lambda: run_rust("report", stdin, root, env)),):
        if state.exists():
            state.unlink()
        fake_server.reset()
        first = run()
        assert first.returncode == 0, (name, first.stderr)
        assert text in json.loads(first.stdout)["hookSpecificOutput"]["additionalContext"], (name, first.stdout)
        after = json.loads(state.read_text())
        assert "app.py" in after["briefed_paths"] and after["brief_tokens"] == (len(text.encode()) + 3) // 4, (name, after)
        second = run()
        assert second.returncode == 0 and text not in (second.stdout or ""), (name, second.stdout)


def test_the_hook_passes_on_the_ask_for_a_reason(tmp_path, fake_server):
    """When the write path asks why, the hook says so in one line:
    where, how many others are on the file, and how to record the reason."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "core.py").write_text("def compute_tax(x, rate):\n    return x * rate\n")
    env = env_for(home, tmp_path)
    fake_server.http.canned["/report"] = {"ok": True, "parse": "clean", "ask_why": {"path": "core.py", "symbol": "compute_tax", "others": 2}}
    stdin = json.dumps({"hook_event_name": "PostToolUse", "tool_name": "Edit", "session_id": "sess-ask", "cwd": str(root),
                        "tool_input": {"file_path": str(root / "core.py")}})
    rs, rs_reqs = report_rust(stdin, root, env, fake_server)
    note = json.loads(rs.stdout)["hookSpecificOutput"]["additionalContext"]
    # no tool to call for it: a schema load and a call cost two messages
    assert ('Cork: core.py::compute_tax is hot (2 other agent(s) on this file). Say in one line, to the user and '
            'in your commit message, why you changed it.') in note, note
    assert "report_edit" not in note, note


def test_the_stop_hook_tallies_briefing_outcomes(tmp_path, fake_server):
    """At Stop each briefed path is settled once: written without a read is a
    HIT, read then written is NEEDED, a path the briefing only named and the
    session then wrote is FOUND, untouched is left open. A path that is only
    read is NOT a miss at Stop any more: that read is usually the read before
    an edit a few turns later, and calling it a miss one turn on wrote most
    of them off. It settles as a miss when the session ends, and a briefed
    path never opened settles as unused. The counts leave the machine with
    the repo-relative path each settled on (never a file), so the server can
    shape the repo's next briefings, and the briefing's own
    cost (its tokens injected, and replayed by every message since) rides
    along and is cleared once posted. A written briefed file whose callers
    the briefing listed in full (COVERED) is one more search not sent, the
    callers search."""
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    state = home / ".collide" / "check" / "sess-out.json"
    state.parent.mkdir(parents=True, exist_ok=True)
    before = {"briefed_paths": ["a.py", "b.py", "c.py", "d.py"], "named_paths": ["e.py", "f.py"], "covered_paths": ["a.py", "d.py"],
              "read_paths": ["a.py", "b.py", "e.py"], "written_paths": ["a.py", "c.py", "e.py"],
              "brief_tokens": 1500, "brief_injected": 1500, "brief_carried": 3000}
    # the transcript's last assistant message says what a message was worth: the whole context it carried
    (root / "t.jsonl").write_text(json.dumps({"type": "assistant", "uuid": "u1", "message": {"id": "m1", "model": "claude-sonnet-5", "role": "assistant",
        "usage": {"input_tokens": 100, "cache_creation_input_tokens": 200, "cache_read_input_tokens": 5000, "output_tokens": 10}}}) + "\n")
    stop = json.dumps({"hook_event_name": "Stop", "session_id": "sess-outcome", "cwd": str(root), "transcript_path": str(root / "t.jsonl")})
    end = json.dumps({"hook_event_name": "SessionEnd", "reason": "clear", "session_id": "sess-outcome", "cwd": str(root),
                      "transcript_path": str(root / "t.jsonl")})
    runners = (("rs", lambda stdin: run_rust("report", stdin, root, env)),)
    for name, run in runners:
        state.write_text(json.dumps(before))
        fake_server.reset()
        assert run(stop).returncode == 0
        posted = [r["payload"] for r in fake_server.requests if r["path"] == "/brief/outcome"]
        # the Stop is one more message that replayed the 1500 briefing tokens: 3000 carried becomes 4500
        # a.py was covered and written: the callers search it did not need; d.py is covered but untouched
        assert posted == [{"repo_id": REPO_ID, "session": "sess-outcome", "hits": 1, "misses": 0, "needed": 1, "found": 1, "callers": 1,
                           "brief_injected": 1500, "brief_carried": 4500, "read_avoided_carried": 0, "map_avoided_carried": 0,
                           "paths": {"needed": ["a.py"], "hit": ["c.py"], "found": ["e.py"]},
                           "context_tokens": 5300, "model": "claude-sonnet-5"}], (name, posted)
        after = json.loads(state.read_text())
        assert after["outcome_seen"] == ["a.py", "c.py", "e.py"] and "outcome_pending" not in after, (name, after)
        assert (after["brief_injected"], after["brief_carried"], after["brief_tokens"]) == (0, 0, 1500), (name, after)
        # a turn later b.py is still only read: nothing settles, nothing posts, the cost keeps counting
        # (one more message: the same message seen again carries nothing new)
        with (root / "t.jsonl").open("a") as out:
            out.write(json.dumps({"type": "assistant", "uuid": "u2", "message": {"id": "m2", "model": "claude-sonnet-5", "role": "assistant",
                "usage": {"input_tokens": 100, "cache_creation_input_tokens": 200, "cache_read_input_tokens": 5000, "output_tokens": 10}}}) + "\n")
        fake_server.reset()
        assert run(stop).returncode == 0
        assert not [r for r in fake_server.requests if r["path"] == "/brief/outcome"], name
        assert json.loads(state.read_text())["brief_carried"] == 1500, name
        # the session ends: the agent is retired FIRST, then b.py settles as the miss it turned out to be,
        # with the cost since the last report; d.py was briefed and never opened (unused), f.py only named
        fake_server.reset()
        assert run(end).returncode == 0
        order = [r["path"] for r in fake_server.requests if r["path"] in ("/presence", "/brief/outcome")]
        assert order == ["/presence", "/brief/outcome"], (name, order)
        ended = [r["payload"] for r in fake_server.requests if r["path"] == "/presence"]
        assert ended[0]["action"] == "ended" and ended[0]["session"] == "sess-outcome", (name, ended)
        posted = [r["payload"] for r in fake_server.requests if r["path"] == "/brief/outcome"]
        assert posted == [{"repo_id": REPO_ID, "session": "sess-outcome", "hits": 0, "misses": 1, "needed": 0, "found": 0, "callers": 0,
                           "brief_injected": 0, "brief_carried": 1500, "read_avoided_carried": 0, "map_avoided_carried": 0,
                           "paths": {"miss": ["b.py"], "unused": ["d.py"]},
                           "context_tokens": 5300, "model": "claude-sonnet-5"}], (name, posted)
        after = json.loads(state.read_text())
        assert after["outcome_seen"] == ["a.py", "b.py", "c.py", "d.py", "e.py"] and after["brief_carried"] == 0, (name, after)
        # ending again settles nothing and, with no cost outstanding, posts nothing
        fake_server.reset()
        assert run(end).returncode == 0 and not [r for r in fake_server.requests if r["path"] == "/brief/outcome"], name


def test_every_tool_call_counts_the_briefing_it_carries(tmp_path, fake_server):
    """The briefing text sits in the context, so every message the agent
    sends replays it at the cache-read rate. Each tool call Collide sees adds
    the briefing's size to what is carried; a session with no briefing counts
    nothing and writes nothing."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "x.py").write_text("x = 1\n")
    env = env_for(home, tmp_path)
    state = home / ".collide" / "check" / "sess-car.json"
    state.parent.mkdir(parents=True, exist_ok=True)
    read = json.dumps({"hook_event_name": "PostToolUse", "tool_name": "Read", "session_id": "sess-carry", "cwd": str(root),
                       "tool_input": {"file_path": str(root / "x.py")}})
    grep = json.dumps({"hook_event_name": "PostToolUse", "tool_name": "Grep", "session_id": "sess-carry", "cwd": str(root),
                       "tool_input": {"pattern": "x"}})
    for name, run in (("rs", lambda stdin: run_rust("report", stdin, root, env)),):
        state.write_text(json.dumps({"brief_tokens": 700}))
        fake_server.reset()
        assert run(read).returncode == 0 and run(grep).returncode == 0
        after = json.loads(state.read_text())
        assert after["brief_carried"] == 1400 and after["read_paths"] == ["x.py"], (name, after)
        state.write_text(json.dumps({}))
        assert run(grep).returncode == 0
        assert "brief_carried" not in json.loads(state.read_text()), name


def test_a_read_collide_made_unnecessary_is_carried_until_it_happens(tmp_path, fake_server):
    """A briefed file written without a read, and a grep the map answered,
    each stand for a read not sent; that read's file would also have ridden
    in every later message. The hook counts the file (bytes over four) on
    every message until the agent reads it after all or a compaction drops
    the context, keep briefing and map apart, and post both with the
    outcome, cleared once posted."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "a.py").write_text("a" * 4000 + "\n")  # 1001 tokens
    (root / "m.py").write_text("def mapped():\n    pass\n" + "#" * 3977 + "\n")  # 1001 tokens
    env = env_for(home, tmp_path)
    state = home / ".collide" / "check" / "sess-avo.json"
    state.parent.mkdir(parents=True, exist_ok=True)
    session = "sess-avoided"

    def event(tool: str, **tool_input) -> str:
        return json.dumps({"hook_event_name": "PostToolUse", "tool_name": tool, "session_id": session, "cwd": str(root),
                           "tool_input": tool_input})

    write = event("Edit", file_path=str(root / "a.py"))
    grep = event("Bash", command="grep -rn mapped .")
    other = event("Read", file_path=str(root / "README.md"))
    read_m = event("Read", file_path=str(root / "m.py"))
    stop = json.dumps({"hook_event_name": "Stop", "session_id": session, "cwd": str(root)})
    fake_server.http.canned["/report"] = {"ok": True, "parse": "clean"}
    fake_server.http.canned["/attribute"] = {"ok": True, "facts": {"mapped": {"path": "m.py", "signature": "def mapped()"}}}
    for name, run in (("rs", lambda stdin: run_rust("report", stdin, root, env)),):
        state.write_text(json.dumps({"briefed_paths": ["a.py"]}))
        fake_server.reset()
        assert run(write).returncode == 0 and run(grep).returncode == 0, name
        after = json.loads(state.read_text())
        assert after["avoided"] == {"a.py": {"t": 1001, "s": "brief"}, "m.py": {"t": 1001, "s": "map"}}, (name, after)
        # two more messages carry neither file; then m.py is read after all and stops counting
        assert run(other).returncode == 0 and run(read_m).returncode == 0, name
        after = json.loads(state.read_text())
        assert "m.py" not in after["avoided"], (name, after)
        brief_so_far, map_so_far = after["read_avoided_carried"], after["map_avoided_carried"]
        assert brief_so_far >= 2002 and map_so_far >= 1001 and map_so_far < brief_so_far, (name, after)
        fake_server.reset()
        assert run(stop).returncode == 0, name
        posted = [r["payload"] for r in fake_server.requests if r["path"] == "/brief/outcome"]
        assert len(posted) == 1 and posted[0]["hits"] == 1, (name, posted)
        assert posted[0]["read_avoided_carried"] == brief_so_far + 1001 and posted[0]["map_avoided_carried"] == map_so_far, (name, posted)
        after = json.loads(state.read_text())
        assert (after["read_avoided_carried"], after["map_avoided_carried"]) == (0, 0), (name, after)
        # a compaction empties the context: the skipped read would have gone with it
        assert run(json.dumps({"hook_event_name": "SessionStart", "source": "compact", "session_id": session, "cwd": str(root)})).returncode == 0
        assert json.loads(state.read_text()).get("avoided") == {}, name


def test_apply_saves_a_recipe_by_default_and_replace_body_needs_no_read(tmp_path, fake_server):
    """A batch with a target is a recipe unless it is itself a replay: the
    next agent on the same shape replays it instead of redoing it. And
    replace_body lands a new function body by symbol, so an agent edits
    without reading the file first."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "core").mkdir(); (root / "services").mkdir()
    (root / "core" / "mod7.py").write_text("FACTOR = 7\n\n\ndef compute(x):\n    \"\"\"Apply rule 7.\"\"\"\n    return x * FACTOR\n")
    (root / "services" / "svc7.py").write_text("from core.mod7 import compute\n\n\ndef serve(x):\n    return compute(x)\n")
    git = ["git", "-c", "user.email=t@example.com", "-c", "user.name=t"]
    subprocess.run(git + ["init", "-q"], cwd=root, check=True)
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    subprocess.run(git + ["commit", "-qm", "init"], cwd=root, check=True)
    env = env_for(home, tmp_path)
    ops = json.dumps([{"op": "add_param", "path": "$target.path", "symbol": "$target", "name": "region", "call_arg": "region"},
                      {"op": "add_param", "path": "$caller.path", "symbol": "$caller", "name": "region"},
                      {"op": "replace_body", "path": "$target.path", "symbol": "$target",
                       "body": "\"\"\"Apply rule 7, doubled in Europe.\"\"\"\nreturn x * FACTOR * (2 if region.startswith('eu') else 1)"}])
    fake_server.http.canned["/callers"] = {"ok": True, "callers": [{"path": "services/svc7.py", "symbol": "serve"}]}
    fake_server.http.canned["/intent/declare"] = {"intent_id": "i-1"}
    fake_server.http.canned["/report"] = {"ok": True}
    fake_server.http.canned["/recipe"] = {"ok": True, "id": "R-auto", "replay": "collide-hook apply --recipe R-auto --at <path>::compute"}
    fake_server.reset()
    out = subprocess.run([str(BINARY), "apply", "--at", "core/mod7.py::compute"], input=ops, cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)
    result = json.loads(out.stdout)
    assert result["ok"] is True and result["recipe_saved"] == "R-auto", result
    body = (root / "core" / "mod7.py").read_text()
    assert "def compute(x, region):\n    \"\"\"Apply rule 7, doubled in Europe.\"\"\"\n    return x * FACTOR * (2 if region.startswith('eu') else 1)\n" in body, body
    assert "def serve(x, region):\n    return compute(x, region)" in (root / "services" / "svc7.py").read_text()
    posted = {r["path"]: r["payload"] for r in fake_server.requests}
    assert posted["/recipe"]["name"] == "add region to compute (+2 op(s))" and posted["/recipe"]["target_symbol"] == "compute", posted["/recipe"]
    # what the batch saved: two files landed without a read or an edit by the agent, three ops, no recipe yet
    assert posted["/apply/done"] == {"repo_id": REPO_ID, "files": 2, "ops": 3, "recipe": "", "agent": "collide-hook/apply"}, posted["/apply/done"]
    # a replay of a recipe never re-saves it
    (root / "core" / "mod8.py").write_text("FACTOR = 8\n\n\ndef compute(x):\n    return x * FACTOR\n")
    (root / "services" / "svc8.py").write_text("from core.mod8 import compute\n\n\ndef serve(x):\n    return compute(x)\n")
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    fake_server.http.canned["/recipe/get"] = {"ok": True, "id": "R-auto", "target_symbol": "compute", "ops": json.loads(ops)}
    fake_server.http.canned["/callers"] = {"ok": True, "callers": [{"path": "services/svc8.py", "symbol": "serve"}]}
    fake_server.reset()
    out = subprocess.run([str(BINARY), "apply", "--recipe", "R-auto", "--at", "core/mod8.py::compute"], cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)
    assert json.loads(out.stdout)["ok"] is True, out.stdout
    assert "/recipe" not in {r["path"] for r in fake_server.requests}
    assert "region.startswith('eu')" in (root / "core" / "mod8.py").read_text()
    # the replay says which recipe it reused
    done = [r["payload"] for r in fake_server.requests if r["path"] == "/apply/done"]
    assert done == [{"repo_id": REPO_ID, "files": 2, "ops": 3, "recipe": "R-auto", "agent": "collide-hook/apply"}], done


def test_a_shell_command_that_shows_a_source_file_ships_it_to_the_map(tmp_path, fake_server):
    """`cat`, `head`, `tail`, `sed -n` and friends display a file the way Read
    does, so what they show joins the map: one file posts as a single
    observation (presence rides along server-side), several post as a batch.
    A command that shows nothing from the repo is presence, as before, and a
    command that writes belongs to the write path."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "a.py").write_text("def a():\n    return 1\n")
    (root / "b.py").write_text("def b():\n    return 2\n")
    (root / "notes.md").write_text("prose\n")
    env = env_for(home, tmp_path)

    def run(command):
        stdin = json.dumps({"tool_name": "Bash", "tool_input": {"command": command}, "cwd": str(root)})
        rs, rs_reqs = report_rust(stdin, root, env, fake_server)
        return rs_reqs

    one = run("cat a.py")
    assert [r["path"] for r in one] == ["/observe"] and one[0]["payload"]["path"] == "a.py"
    assert "content" not in one[0]["payload"] and one[0]["payload"]["structure"]["symbols"][0]["name"] == "a"
    piped = run("sed -n '1,5p' b.py | head -3")
    assert [r["path"] for r in piped] == ["/observe"] and piped[0]["payload"]["path"] == "b.py"
    two = run("cat a.py b.py")
    assert [r["path"] for r in two] == ["/observe"]
    assert sorted(f["path"] for f in two[0]["payload"]["files"]) == ["a.py", "b.py"]
    prose = run("cat notes.md")
    assert [r["path"] for r in prose] == ["/presence"] and prose[0]["payload"]["action"] == "running"
    edited = run("sed -i '' 's/1/2/' a.py")
    assert "/observe" not in [r["path"] for r in edited], "a write is not a read"


def test_apply_lands_a_typed_op_on_disk_and_reports_it(tmp_path, fake_server):
    """`collide-hook apply` is the executable half of the intent algebra:
    twenty tokens of op become the edit on the definition and every call
    site, written to disk and reported like any hook-reported write — and
    announced as one intent before the files land, completed after."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "core.py").write_text("FACTOR = 2\n\n\ndef compute(x):\n    return x * FACTOR\n")
    (root / "svc.py").write_text("from core import compute\n\n\ndef serve(x):\n    return compute(x) + 1\n")
    git = ["git", "-c", "user.email=t@example.com", "-c", "user.name=t"]
    subprocess.run(git + ["init", "-q"], cwd=root, check=True)
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    subprocess.run(git + ["commit", "-qm", "init"], cwd=root, check=True)
    fake_server.http.canned["/intent/declare"] = {"ok": True, "intent_id": "int-1"}
    op = json.dumps({"op": "add_param", "path": "core.py", "symbol": "compute", "name": "region", "call_arg": "region"})
    result = subprocess.run([str(BINARY), "apply", op], cwd=root, env=env_for(home, tmp_path),
                            capture_output=True, text=True, encoding="utf-8", timeout=30)
    assert result.returncode == 0, result.stdout + result.stderr
    summary = json.loads(result.stdout)
    assert summary["ok"] and sorted(summary["files_changed"]) == ["core.py", "svc.py"], summary
    assert summary["intent_id"] == "int-1" and summary["declared"] and summary["reported"]
    assert (root / "core.py").read_text() == "FACTOR = 2\n\n\ndef compute(x, region):\n    return x * FACTOR\n"
    assert "compute(x, region) + 1" in (root / "svc.py").read_text()
    # the plan, then the files, then the completion, then what the batch saved — in that order
    order = [(r["path"], r["payload"].get("path") or r["payload"].get("intent_id")) for r in fake_server.requests]
    assert order == [("/intent/declare", None), ("/report", "core.py"), ("/report", "svc.py"), ("/intent/complete", "int-1"),
                     ("/apply/done", None)], order
    declared = fake_server.requests[0]["payload"]
    assert declared["operations"] == [{"op": "add_param", "symbol": "compute", "name": "region"}]
    assert sorted(declared["paths"]) == ["core.py", "svc.py"] and declared["agent"] == "collide-hook/apply"
    # a refusal is a reason, never a guess
    bad = subprocess.run([str(BINARY), "apply", json.dumps({"op": "add_param", "path": "core.py", "symbol": "nope", "name": "r"})],
                         cwd=root, env=env_for(home, tmp_path), capture_output=True, text=True, encoding="utf-8", timeout=30)
    assert bad.returncode == 1 and "not defined" in json.loads(bad.stdout)["error"]


def test_a_batch_of_ops_is_one_intent_and_all_or_nothing(tmp_path, fake_server):
    """A list of ops is a whole change in one call: computed first, declared
    once, written and reported file by file, completed once. One refused op
    refuses the batch — nothing written, nothing declared, nothing reported."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "core.py").write_text("F = 1\n\n\ndef compute(x):\n    return x * F\n")
    (root / "svc.py").write_text("from core import compute\n\n\ndef serve(x):\n    return compute(x) + 1\n")
    (root / "handler.py").write_text("from svc import serve as serve_a\n\n\ndef handle(payload):\n    return serve_a(payload['x'])\n")
    git = ["git", "-c", "user.email=t@example.com", "-c", "user.name=t"]
    subprocess.run(git + ["init", "-q"], cwd=root, check=True)
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    subprocess.run(git + ["commit", "-qm", "init"], cwd=root, check=True)
    fake_server.http.canned["/intent/declare"] = {"ok": True, "intent_id": "int-2"}
    env = env_for(home, tmp_path)
    before = {p.name: p.read_text() for p in root.glob("*.py")}

    refused = json.dumps([
        {"op": "add_param", "path": "core.py", "symbol": "compute", "name": "region", "call_arg": "region"},
        {"op": "add_param", "path": "svc.py", "symbol": "missing", "name": "region"},
    ])
    result = subprocess.run([str(BINARY), "apply", refused], cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=30)
    assert result.returncode == 1 and "op 2 (add_param) refused" in json.loads(result.stdout)["error"]
    assert {p.name: p.read_text() for p in root.glob("*.py")} == before, "a refused batch writes nothing"
    assert fake_server.requests == [], "and says nothing to the server"

    batch = json.dumps([
        {"op": "add_param", "path": "core.py", "symbol": "compute", "name": "region", "call_arg": "region"},
        {"op": "add_param", "path": "svc.py", "symbol": "serve", "name": "region"},
        {"op": "pass_arg", "path": "svc.py", "symbol": "serve", "arg": "payload['region']", "in": ["handler.py"]},
    ])
    result = subprocess.run([str(BINARY), "apply", batch], cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=30)
    assert result.returncode == 0, result.stdout + result.stderr
    summary = json.loads(result.stdout)
    assert summary["ops"] == ["add_param", "add_param", "pass_arg"] and sorted(summary["files_changed"]) == ["core.py", "handler.py", "svc.py"]
    assert "def serve(x, region):\n    return compute(x, region) + 1" in (root / "svc.py").read_text()
    assert "serve_a(payload['x'], payload['region'])" in (root / "handler.py").read_text()
    paths = [r["path"] for r in fake_server.requests]
    assert paths == ["/intent/declare", "/report", "/report", "/report", "/intent/complete", "/apply/done"], paths
    assert fake_server.requests[0]["payload"]["operations"][2] == {"op": "modify", "symbol": "serve"}


def test_apply_repairs_the_single_quote_artifact_and_reads_stdin(tmp_path, fake_server):
    """A batch typed inside a single-quoted shell argument reaches the binary
    with backslash-quotes where the model meant quotes. The applier repairs
    that one artifact rather than charging the agent a turn — and a batch on
    stdin (a heredoc) needs no repair at all."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "svc.py").write_text("def serve(x, region):\n    return x\n")
    (root / "handler.py").write_text("from svc import serve\n\n\ndef handle(payload):\n    return serve(payload['x'])\n")
    git = ["git", "-c", "user.email=t@example.com", "-c", "user.name=t"]
    subprocess.run(git + ["init", "-q"], cwd=root, check=True)
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    subprocess.run(git + ["commit", "-qm", "init"], cwd=root, check=True)
    env = env_for(home, tmp_path)
    mangled = '[{"op":"pass_arg","path":"svc.py","symbol":"serve","arg":"payload[\\\'region\\\']","in":["handler.py"]}]'
    result = subprocess.run([str(BINARY), "apply", mangled], cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=30)
    assert result.returncode == 0, result.stdout
    assert "serve(payload['x'], payload['region'])" in (root / "handler.py").read_text()
    (root / "handler.py").write_text("from svc import serve\n\n\ndef handle(payload):\n    return serve(payload['x'])\n")
    clean = '[{"op":"pass_arg","path":"svc.py","symbol":"serve","arg":"payload[\'region\']","in":["handler.py"]}]'
    result = subprocess.run([str(BINARY), "apply"], input=clean, cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=30)
    assert result.returncode == 0, result.stdout
    assert "serve(payload['x'], payload['region'])" in (root / "handler.py").read_text()


def test_apply_verifies_with_the_repo_check_and_restores_on_failure(tmp_path, fake_server):
    """Verification by the compiler, not by inference: with `verify` in the
    repo config, apply runs it on the written files before declaring or
    reporting anything. A failing check restores every file and says so; a
    passing one proceeds. A batch that breaks the build never becomes repo
    state, a ledger row or a dashboard event."""
    root, home = make_repo(tmp_path, fake_server.url)
    cfg = json.loads((root / ".collide" / "config.json").read_text())
    cfg["verify"] = "python3 -c \"import svc; assert svc.serve(1) == 3\""
    (root / ".collide" / "config.json").write_text(json.dumps(cfg))
    (root / "core.py").write_text("def compute(x):\n    return x * 2\n")
    (root / "svc.py").write_text("from core import compute\n\n\ndef serve(x):\n    return compute(x) + 1\n")
    git = ["git", "-c", "user.email=t@example.com", "-c", "user.name=t"]
    subprocess.run(git + ["init", "-q"], cwd=root, check=True)
    subprocess.run(git + ["add", "-A"], cwd=root, check=True)
    subprocess.run(git + ["commit", "-qm", "init"], cwd=root, check=True)
    fake_server.http.canned["/intent/declare"] = {"ok": True, "intent_id": "int-v"}
    env = env_for(home, tmp_path)
    before = (root / "svc.py").read_text()
    # adding a required parameter to compute without threading it breaks serve(1): the check fails
    breaking = json.dumps({"op": "add_param", "path": "core.py", "symbol": "compute", "name": "region"})
    result = subprocess.run([str(BINARY), "apply", breaking], cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)
    assert result.returncode == 1, result.stdout
    out = json.loads(result.stdout)
    assert out["reverted"] and "verify failed" in out["error"] and "TypeError" in out["verify"]["tail"], out
    assert (root / "core.py").read_text() == "def compute(x):\n    return x * 2\n" and (root / "svc.py").read_text() == before
    assert fake_server.requests == [], "nothing declared, nothing reported"
    # the same change with the default threaded keeps serve(1) == 3: the check passes and the batch lands
    fine = json.dumps({"op": "add_param", "path": "core.py", "symbol": "compute", "name": "region", "default": "'us'"})
    result = subprocess.run([str(BINARY), "apply", fine], cwd=root, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)
    assert result.returncode == 0, result.stdout
    assert [r["path"] for r in fake_server.requests] == ["/intent/declare", "/report", "/intent/complete", "/apply/done"]
    assert "def compute(x, region = 'us'):" in (root / "core.py").read_text()
    # and the report says what verified it
    # the check command is shortened before it leaves: no inline script
    assert fake_server.requests[1]["payload"]["verified"] == {"command": "python3 -c \u2026", "ok": True}


def test_a_subagents_tool_call_names_its_worker(tmp_path, fake_server):
    """A tool call made inside a subagent reaches the hook with the parent's
    session_id and its own agent_id/agent_type. The hook forwards them as
    `worker` and `worker_type` on the post it makes, so the
    server can count the hands one conversation has on the repo."""
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    (root / "pkg").mkdir()
    (root / "pkg" / "core.py").write_text("def load(user_id):\n    return user_id\n")
    read = json.dumps({"hook_event_name": "PostToolUse", "session_id": "sess-parent", "cwd": str(root),
                       "agent_id": "agent-7f3a", "agent_type": "Explore", "tool_name": "Read",
                       "tool_input": {"file_path": str(root / "pkg" / "core.py")}, "tool_response": {}})

    def posted(run):
        fake_server.reset()
        result = run(read)
        assert result.returncode == 0, result.stderr
        rows = [r["payload"] for r in fake_server.requests if r["path"] in ("/observe", "/presence")]
        assert rows, [r["path"] for r in fake_server.requests]
        return {k: rows[0].get(k) for k in ("session", "worker", "worker_type")}

    rs = posted(lambda stdin: run_rust("report", stdin, root, env))
    assert rs == {"session": "sess-parent", "worker": "agent-7f3a", "worker_type": "Explore"}, rs

    # no agent_id: nothing is named
    plain = json.loads(read)
    plain.pop("agent_id"); plain.pop("agent_type")
    rs = posted(lambda stdin: run_rust("report", json.dumps(plain), root, env))
    assert rs == {"session": "sess-parent", "worker": None, "worker_type": None}, rs


# ------------------------------------------------------- first touch (touch.rs)

FIRST_TOUCH = "Collide — first look at github.com/acme/api this session:\n  Becca: editing billing.py, 1m ago"


def _project_folder(tmp_path: Path) -> Path:
    """A chat's starting folder that is no repo, as Codex's projects are."""
    project = tmp_path / "project"
    project.mkdir()
    return project


def test_a_chat_started_outside_the_repo_is_briefed_on_its_first_read_there_once(tmp_path, fake_server):
    fake_server.http.canned["/brief/touch"] = {"ok": True, "text": FIRST_TOUCH}
    root, home = make_repo(tmp_path, fake_server.url)
    project = _project_folder(tmp_path)
    (root / "billing.py").write_text("def charge(user, amount):\n    return amount\n")
    env = env_for(home, tmp_path)
    read = json.dumps({
        "hook_event_name": "PostToolUse", "session_id": "codex-s1", "cwd": str(project),
        "tool_name": "Read", "tool_input": {"file_path": str(root / "billing.py")},
    })
    first, reqs = report_rust(read, project, env, fake_server)
    asked = [r for r in reqs if r["path"] == "/brief/touch"]
    assert len(asked) == 1
    assert asked[0]["payload"] == {"repo_id": REPO_ID, "session": "codex-s1", "paths": ["billing.py"], "write": False}
    said = json_or_text(first.stdout)
    assert FIRST_TOUCH in said["hookSpecificOutput"]["additionalContext"]
    # the second call in the same repo asks nobody and says nothing of it
    again, reqs = report_rust(read, project, env, fake_server)
    assert not [r for r in reqs if r["path"] == "/brief/touch"]
    assert FIRST_TOUCH not in again.stdout


def test_a_codex_command_run_in_another_repos_folder_is_that_repos_first_touch(tmp_path, fake_server):
    fake_server.http.canned["/brief/touch"] = {"ok": True, "text": FIRST_TOUCH}
    root, home = make_repo(tmp_path, fake_server.url)
    project = _project_folder(tmp_path)
    (root / "billing.py").write_text("def charge(user, amount):\n    return amount\n")
    shell = json.dumps({
        "hook_event_name": "PostToolUse", "session_id": "codex-s2", "cwd": str(project),
        "tool_name": "Bash", "tool_input": {"cmd": ["bash", "-lc", "sed -n 1,20p billing.py"], "workdir": str(root)},
        "tool_response": {"output": "def charge(user, amount):"},
    })
    result = run_rust("report", shell, project, env_for(home, tmp_path), "--harness", "codex")
    asked = [r for r in fake_server.requests if r["path"] == "/brief/touch"]
    assert len(asked) == 1 and asked[0]["payload"]["repo_id"] == REPO_ID
    assert FIRST_TOUCH in json_or_text(result.stdout)["hookSpecificOutput"]["additionalContext"]


def test_the_session_start_repo_is_never_a_first_touch_until_a_compaction(tmp_path, fake_server):
    fake_server.http.canned["/brief"] = {"ok": True, "text": "Collide briefing", "paths": []}
    fake_server.http.canned["/brief/touch"] = {"ok": True, "text": FIRST_TOUCH}
    root, home = make_repo(tmp_path, fake_server.url)
    (root / "billing.py").write_text("x = 1\n")
    env = env_for(home, tmp_path)
    start = {"hook_event_name": "SessionStart", "session_id": "s3", "cwd": str(root), "source": "startup"}
    run_rust("report", json.dumps(start), root, env)
    read = json.dumps({
        "hook_event_name": "PostToolUse", "session_id": "s3", "cwd": str(root),
        "tool_name": "Read", "tool_input": {"file_path": str(root / "billing.py")},
    })
    _, reqs = report_rust(read, root, env, fake_server)
    assert not [r for r in reqs if r["path"] == "/brief/touch"]
    # a compaction from a folder that is no repo still forgets the briefing
    project = _project_folder(tmp_path)
    run_rust("report", json.dumps({**start, "source": "compact", "cwd": str(project)}), project, env)
    _, reqs = report_rust(read.replace(str(root), str(root)), project, env, fake_server)
    assert len([r for r in reqs if r["path"] == "/brief/touch"]) == 1


def test_a_first_touch_with_nothing_to_say_says_nothing_and_is_not_asked_again(tmp_path, fake_server):
    fake_server.http.canned["/brief/touch"] = {"ok": True, "text": ""}
    root, home = make_repo(tmp_path, fake_server.url)
    project = _project_folder(tmp_path)
    target = root / "billing.py"
    target.write_text("x = 1\n")
    env = env_for(home, tmp_path)
    write = json.dumps({
        "hook_event_name": "PostToolUse", "session_id": "s4", "cwd": str(project),
        "tool_name": "Write", "tool_input": {"file_path": str(target)},
    })
    first, reqs = report_rust(write, project, env, fake_server)
    asked = [r for r in reqs if r["path"] == "/brief/touch"]
    assert len(asked) == 1 and asked[0]["payload"]["write"] is True
    assert "first look" not in first.stdout
    _, reqs = report_rust(write, project, env, fake_server)
    assert not [r for r in reqs if r["path"] == "/brief/touch"]
