"""Evals end to end with the real `cork` program, on a throwaway install's
local server: two agent sessions change one function and the second puts it
back, `cork evals` reads that as an undone change, a bar in watch mode
records the write it would hold and lets it through, and enforced, the gate
holds it with the numbers. usage: evals_e2e.py <path to cork>"""
import json, os, shutil, subprocess, sys, tempfile

CORK = os.path.abspath(sys.argv[1])
root = tempfile.mkdtemp(prefix="cork-evals-e2e-")
home, repo = os.path.join(root, "home"), os.path.join(root, "repo")
os.makedirs(home)
os.makedirs(os.path.join(repo, "db"))
env = {**os.environ, "HOME": home, "COLLIDE_HOME": home, "CORK_HOME": home, "COLLIDE_NATIVE_INSTALL": "0",
       "COLLIDE_CLAUDE_CLI": "0", "CORK_CLAUDE_CLI": "0", "NO_COLOR": "1", "GIT_CONFIG_GLOBAL": os.path.join(home, ".gitconfig")}
ok = True


def cork(*args, stdin=None):
    r = subprocess.run([CORK, *args], capture_output=True, text=True, env=env, cwd=repo, input=stdin, timeout=60)
    return r.returncode, (r.stdout + r.stderr).strip()


def check(what, cond, detail=""):
    global ok
    print(("PASS  " if cond else "FAIL  ") + what + ("" if cond else f"\n      {detail}"))
    ok = ok and bool(cond)


def write(session, name, body):
    path = os.path.join(repo, name)
    open(path, "w").write(body)
    event = {"hook_event_name": "PostToolUse", "tool_name": "Write", "session_id": session, "cwd": repo,
             "tool_input": {"file_path": path, "content": body}, "tool_response": {"success": True}}
    return cork("report", stdin=json.dumps(event))


def gate(session, name):
    event = {"hook_event_name": "PreToolUse", "tool_name": "Write", "session_id": session, "cwd": repo,
             "tool_input": {"file_path": os.path.join(repo, name), "content": "x = 1\n"}}
    return cork("gate", stdin=json.dumps(event))


try:
    subprocess.run(["git", "config", "--file", env["GIT_CONFIG_GLOBAL"], "user.email", "kevin@x.test"], check=True)
    code, out = cork("install")
    check("cork install", code == 0, out)
    subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
    subprocess.run(["git", "remote", "add", "origin", "https://github.com/acme/evals-demo.git"], cwd=repo, check=True)

    v1 = "def charge(cents):\n    return cents\n"
    v2 = "def charge(cents):\n    return cents * 2\n"
    write("sess-a", "billing.py", v1)          # first sight: the map learns it
    write("sess-a", "billing.py", v2)          # a change
    write("sess-b", "billing.py", v1)          # another session puts it back
    write("sess-a", "db/schema.py", "def up():\n    return 1\n")
    write("sess-a", "db/schema.py", "def up():\n    return 2\n")

    code, out = cork("evals")
    check("cork evals: the change put back counts as undone", code == 0 and "this machine: 3 changes, 1 undone (33%)" in out, out)
    print("      " + out.replace("\n", "\n      "))

    code, out = cork("evals", "require", "db", "--changes", "5", "--undone-at-most", "10%")
    check("cork evals require db (watch)", code == 0 and "db/" in out and "watch mode" in out, out)
    code, out = gate("sess-c", "db/schema.py")
    check("watch: the gate lets the write through", code == 0 and "Cork evals" not in out, out)
    code, out = cork("evals")
    check("cork evals: it would have held one write", "would have held 1 write" in out, out)

    code, out = cork("evals", "enforce")
    check("cork evals enforce", code == 0 and "enforced" in out, out)
    code, out = gate("sess-d", "db/schema.py")
    check("enforce: the gate holds the write and says why", "Cork evals" in out and "at least 5" in out, out)
    code, out = gate("sess-d", "billing.py")
    check("enforce: an area with no bar is not held", "Cork evals" not in out, out)
finally:
    subprocess.run(["pkill", "-f", f"{home}/.cork/bin/cork local"])
    shutil.rmtree(root, ignore_errors=True)

print("ALL PASS" if ok else "FAILED")
sys.exit(0 if ok else 1)
