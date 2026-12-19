"""What the native hook does with the server's answer to a write, driven end
to end through `collide-hook report` against a fake server.

These replace unit tests of the retired Python reporter's internals
(_apply_mechanical, _adopt_preferred_repo_id, _setup_note, _artifacts_note,
_settings_digest, _agents_block_version, _git_sync_note): the same promises,
now asserted on the binary that keeps them.
"""

from __future__ import annotations

import json
import re
import subprocess
from pathlib import Path

# skips with it when the binary is not built; fake_server is its fixture
from test_rust_hooks import REPO_ID, WORKSPACE, env_for, fake_server, make_repo, report_rust  # noqa: F401


def _write_event(root: Path, rel: str, session: str = "sess-resp") -> str:
    return json.dumps({"hook_event_name": "PostToolUse", "tool_name": "Write", "session_id": session, "cwd": str(root),
                       "tool_input": {"file_path": str(root / rel)}, "tool_response": {}})


def _context(result) -> str:
    return json.loads(result.stdout)["hookSpecificOutput"]["additionalContext"] if result.stdout.strip() else ""


# what the server expects, from the server's own source (envelope.rs)
BLOCK_VERSION = int(re.search(r"pub const BLOCK_VERSION: i64 = (\d+);",
                              (Path(__file__).resolve().parents[1] / "free" / "src" / "envelope.rs").read_text()).group(1))

# a hook command of the retired per-repo setup, as its settings carried it
REPO_HOOK = ('b="${CLAUDE_PROJECT_DIR:-.}/.collide/bin/collide-hook"; [ -x "$b" ] || b="$(command -v collide-hook 2>/dev/null)"; '
             'if [ -n "$b" ]; then "$b" report 2>/dev/null || true; exit 0; fi; f="${CLAUDE_PROJECT_DIR:-.}/.collide/report_hook.py"')


def test_every_write_carries_the_block_version_and_whether_the_repo_wires_its_own_hooks(tmp_path, fake_server):
    """The setup checks ride the constant call: the hook reads the AGENTS.md
    block version off disk, and fingerprints the Collide hooks the repo's own
    .claude/settings.json wires. The machine's hooks live in the user's
    settings, so a non-empty fingerprint means the retired per-repo setup is
    still there, which the server answers with repo_hooks_retired."""
    root, home = make_repo(tmp_path, fake_server.url)
    (root / ".claude").mkdir()
    settings = {"permissions": {"allow": ["mcp__collide"]},
                "hooks": {"PostToolUse": [{"matcher": "Edit", "hooks": [{"type": "command", "command": REPO_HOOK}]}]}}
    (root / ".claude" / "settings.json").write_text(json.dumps(settings, indent=2))
    block = (f"<!-- collide:start -->\n## Collide: cross-agent collision awareness (v{BLOCK_VERSION}) — REQUIRED\n"
             "...\n<!-- collide:end -->")
    (root / "AGENTS.md").write_text(f"# Repo\n\n{block}\n", encoding="utf-8")
    (root / "a.py").write_text("x = 1\n")
    _rs, reqs = report_rust(_write_event(root, "a.py"), root, env_for(home, tmp_path), fake_server)
    [report] = [r["payload"] for r in reqs if r["path"] == "/report"]
    assert report["agents_version"] == BLOCK_VERSION
    assert re.fullmatch(r"[0-9a-f]{12}", report["settings_digest"]), report["settings_digest"]

    # the developer's own hooks are not Collide's: no fingerprint
    (root / ".claude" / "settings.json").write_text(json.dumps(
        {"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "say done"}]}]}}))
    _rs, reqs = report_rust(_write_event(root, "a.py"), root, env_for(home, tmp_path), fake_server)
    [report] = [r["payload"] for r in reqs if r["path"] == "/report"]
    assert report["settings_digest"] == ""

    # no AGENTS.md block and no settings file: zero and silence, never a wrong answer
    (root / "AGENTS.md").unlink()
    (root / ".claude" / "settings.json").unlink()
    _rs, reqs = report_rust(_write_event(root, "a.py"), root, env_for(home, tmp_path), fake_server)
    [report] = [r["payload"] for r in reqs if r["path"] == "/report"]
    assert report["agents_version"] == 0 and report["settings_digest"] == ""


def test_the_retired_per_repo_setup_is_said_once_even_when_the_binary_updates_itself(tmp_path, fake_server):
    """repo_hooks_retired is its own key: a managed binary answers
    artifacts_outdated by updating itself and saying nothing, and no update
    can take a repo's committed files out. Said once, again only when it
    changes."""
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    (root / "a.py").write_text("x = 1\n")
    fake_server.http.canned["/report"] = {"ok": True, "repo_hooks_retired": "Collide: this repo still carries the old setup."}
    first = _context(report_rust(_write_event(root, "a.py"), root, env, fake_server)[0])
    assert "Collide: this repo still carries the old setup." in first, first
    assert "old setup" not in _context(report_rust(_write_event(root, "a.py"), root, env, fake_server)[0])
    fake_server.http.canned["/report"] = {"ok": True, "repo_hooks_retired": "Collide: still the old setup, run migrate."}
    assert "run migrate" in _context(report_rust(_write_event(root, "a.py"), root, env, fake_server)[0])
    fake_server.http.canned.pop("/report")


def test_setup_and_staleness_notices_are_said_once_not_on_every_edit(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    (root / "a.py").write_text("x = 1\n")

    fake_server.http.canned["/report"] = {"ok": True, "setup_pending": "setup is outdated (v1 < v18): call setup"}
    first = _context(report_rust(_write_event(root, "a.py"), root, env, fake_server)[0])
    assert "setup is outdated (v1 < v18)" in first and "sync_agents_block" in first, first
    assert "setup is outdated" not in _context(report_rust(_write_event(root, "a.py"), root, env, fake_server)[0])
    # a changed notice speaks again
    fake_server.http.canned["/report"] = {"ok": True, "setup_pending": "setup is outdated (v2 < v18): call setup"}
    assert "v2 <" in _context(report_rust(_write_event(root, "a.py"), root, env, fake_server)[0])

    fake_server.http.canned["/report"] = {"ok": True, "artifacts_outdated": "Collide: your hooks are old."}
    assert "Collide: your hooks are old." in _context(report_rust(_write_event(root, "a.py"), root, env, fake_server)[0])
    assert "hooks are old" not in _context(report_rust(_write_event(root, "a.py"), root, env, fake_server)[0])
    fake_server.http.canned["/report"] = {"ok": True, "artifacts_outdated": "Collide: your settings block is old."}
    assert "settings block is old" in _context(report_rust(_write_event(root, "a.py"), root, env, fake_server)[0])
    fake_server.http.canned.pop("/report")


def test_a_mechanical_fix_lands_only_in_auto_mode_and_reports_itself(tmp_path, fake_server):
    """Auto mode: the certified rename is applied to the file just reported
    and re-reported under its own agent name (the loop guard). Any other
    mode leaves the file alone."""
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    reported = "from api.users import fetch_user\n\ndef show(u):\n    return fetch_user(u)\n"
    finding = {"rule": "stale_name", "symbol": "fetch_user", "renamed_to": "fetch_user_by_id", "lines": [1, 4],
               "fix": {"class": "mechanical", "kind": "rename", "from": "fetch_user", "to": "fetch_user_by_id"}}

    (root / "views.py").write_text(reported)
    fake_server.http.canned["/report"] = {"ok": True, "autofix_mode": "propose", "findings": [finding]}
    _rs, reqs = report_rust(_write_event(root, "views.py"), root, env, fake_server)
    assert (root / "views.py").read_text() == reported
    assert not [r for r in reqs if r["payload"].get("agent") == "collide-autofix"], reqs

    fake_server.http.canned["/report"] = {"ok": True, "autofix_mode": "auto", "findings": [finding]}
    rs, reqs = report_rust(_write_event(root, "views.py"), root, env, fake_server)
    fixed = (root / "views.py").read_text()
    assert "fetch_user_by_id(u)" in fixed and "fetch_user(u)" not in fixed, fixed
    assert "re-read it before editing" in _context(rs)
    [fix] = [r["payload"] for r in reqs if r["payload"].get("agent") == "collide-autofix"]
    assert fix["path"] == "views.py" and "content" not in fix
    assert "fetch_user_by_id" in fix["names"] and "fetch_user" not in fix["names"], "the fixed file's structure, not its text"
    fake_server.http.canned.pop("/report")


def test_a_mechanical_fix_lands_in_a_file_with_windows_line_endings_and_keeps_them(tmp_path, fake_server):
    """A report carries a file's text with \\r\\n as \\n, the way every OS
    reports it. The fix still lands in a CRLF file (it was skipped: the file
    on disk never matched what was reported), and the file keeps its CRLF."""
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    crlf = b"from api.users import fetch_user\r\n\r\ndef show(u):\r\n    return fetch_user(u)\r\n"
    finding = {"rule": "stale_name", "symbol": "fetch_user", "renamed_to": "fetch_user_by_id", "lines": [1, 4],
               "fix": {"class": "mechanical", "kind": "rename", "from": "fetch_user", "to": "fetch_user_by_id"}}

    (root / "views.py").write_bytes(crlf)
    fake_server.http.canned["/report"] = {"ok": True, "autofix_mode": "auto", "findings": [finding]}
    rs, reqs = report_rust(_write_event(root, "views.py"), root, env, fake_server)
    fixed = (root / "views.py").read_bytes()
    assert fixed == crlf.replace(b"fetch_user", b"fetch_user_by_id"), fixed
    assert "re-read it before editing" in _context(rs)
    [fix] = [r["payload"] for r in reqs if r["payload"].get("agent") == "collide-autofix"]
    assert "fetch_user_by_id" in fix["names"] and "fetch_user" not in fix["names"]
    fake_server.http.canned.pop("/report")


def test_a_renamed_repo_is_adopted_only_when_this_checkouts_origin_agrees(tmp_path, fake_server):
    root, home = make_repo(tmp_path, fake_server.url)
    env = env_for(home, tmp_path)
    subprocess.run(["git", "init", "-q"], cwd=root, check=True)
    subprocess.run(["git", "remote", "add", "origin", "git@github.com:lithometric/collide.git"], cwd=root, check=True)
    (root / "a.py").write_text("x = 1\n")
    config = root / ".collide" / "config.json"

    # no preferred id, or one this checkout's origin does not name: untouched
    for canned in ({"ok": True}, {"ok": True, "preferred_repo_id": "github.com/someone-else/collide"}):
        fake_server.http.canned["/report"] = canned
        rs, _reqs = report_rust(_write_event(root, "a.py"), root, env, fake_server)
        assert json.loads(config.read_text())["repo_id"] == REPO_ID, canned
        assert "renamed" not in _context(rs)

    fake_server.http.canned["/report"] = {"ok": True, "preferred_repo_id": "github.com/lithometric/collide"}
    rs, _reqs = report_rust(_write_event(root, "a.py"), root, env, fake_server)
    assert json.loads(config.read_text())["repo_id"] == "github.com/lithometric/collide"
    assert "renamed to github.com/lithometric/collide" in _context(rs), rs.stdout
    fake_server.http.canned.pop("/report")


def test_every_hook_fire_pulls_including_reads(tmp_path, fake_server):
    """The pull used to live inside the write branch, so a session that only
    read drifted arbitrarily far behind, silently. With auto_pull on, a Read
    fast-forwards the checkout and says so."""
    def git(*args, cwd):
        return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True)

    origin = tmp_path / "origin.git"
    git("init", "--bare", str(origin), cwd=tmp_path)
    seed = tmp_path / "seed"
    git("clone", str(origin), str(seed), cwd=tmp_path)
    git("config", "user.email", "t@t", cwd=seed)
    git("config", "user.name", "t", cwd=seed)
    (seed / "a.txt").write_text("one\n")
    git("add", ".", cwd=seed)
    git("commit", "-m", "one", cwd=seed)
    git("push", "-u", "origin", "HEAD", cwd=seed)
    clone = tmp_path / "clone"
    git("clone", str(origin), str(clone), cwd=tmp_path)
    (clone / ".collide").mkdir()
    (clone / ".collide" / "config.json").write_text(
        json.dumps({"server_url": fake_server.url, "repo_id": REPO_ID, "workspace": WORKSPACE, "auto_pull": True}))
    _root, home = make_repo(tmp_path / "creds", fake_server.url)

    # a teammate pushes while this session does nothing but read
    (seed / "a.txt").write_text("two\n")
    git("commit", "-am", "two", cwd=seed)
    git("push", "origin", "HEAD", cwd=seed)

    read = json.dumps({"hook_event_name": "PostToolUse", "tool_name": "Read", "session_id": "sess-pull", "cwd": str(clone),
                       "tool_input": {"file_path": str(clone / "a.txt")}, "tool_response": {}})
    rs, _reqs = report_rust(read, clone, env_for(home, tmp_path), fake_server)
    assert (clone / "a.txt").read_text() == "two\n", "the READ pulled it"
    note = _context(rs)
    # pushes here land through Collide: said as a fast-forward, never "pull"
    assert "fast-forwarded this checkout by 1 commit(s)" in note and "re-read" in note, rs.stdout
    assert "pull" not in note.lower(), rs.stdout
