"""Assemble the standalone, public Cork protocol repo from this one.

    python3 scripts/export_protocol.py <out dir>

Everything under protocol/ (MIT): the spec, the JSON Schema and golden
vectors, the sans-IO engine, the code/notes/tasks domains, the reference
server, the TypeScript client and the conformance suite. Nothing of Cork's
cloud is in that tree; free/ and hooks/ depend on it, never the
other way. The output is a plain tree with no git history and builds on its
own (`cargo test`, and `npm install && npm test` in clients/ts).
"""
import os
import shutil
import subprocess
import sys

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
SRC = "protocol"
OUT = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else sys.exit(__doc__)
HERE = os.path.dirname(os.path.abspath(__file__))


def files(path):
    """Tracked files plus new ones git does not ignore (never build output)."""
    out = subprocess.run(["git", "ls-files", "--cached", "--others", "--exclude-standard", path],
                         cwd=REPO, capture_output=True, text=True, check=True).stdout
    return [line for line in out.splitlines() if line and os.path.exists(os.path.join(REPO, line))]


if os.path.exists(OUT):
    shutil.rmtree(OUT)
os.makedirs(OUT)

for rel in files(SRC):
    target = os.path.join(OUT, os.path.relpath(rel, SRC))
    os.makedirs(os.path.dirname(target), exist_ok=True)
    shutil.copy2(os.path.join(REPO, rel), target)

# the in-tree README is written for Cork's own developers; outsiders get
# their own, and the in-tree one stays as the engine's guide
shutil.move(os.path.join(OUT, "README.md"), os.path.join(OUT, "GUIDE.md"))
shutil.copy2(os.path.join(HERE, "protocol_readme.md"), os.path.join(OUT, "README.md"))
shutil.copy2(os.path.join(REPO, "hooks", "LICENSE"), os.path.join(OUT, "LICENSE"))

# nothing in the export may point back into this repo's layout
for root, _, names in os.walk(OUT):
    for n in names:
        if not n.endswith((".rs", ".toml", ".json", ".md", ".ts")):
            continue
        p = os.path.join(root, n)
        text = open(p, encoding="utf-8").read()
        for bad in ("../free", "../hooks", "../cork-rs", "../cork-hooks", "nextjs-app", "/Users/"):
            if bad in text:
                raise SystemExit(f"export_protocol: {os.path.relpath(p, OUT)} mentions {bad!r}")

print(f"export_protocol: wrote {OUT}")
