"""Build the Cork plugin as each plugin directory lists it.

    python3 scripts/listing_plugin.py claude|chatgpt <out dir>

Neither directory takes what the full plugin (plugin/) sets Cork up
with. Claude's refuses hooks that download a program and run it, and takes
command hooks and a bin/ folder only from Verified organizations; OpenAI's
(ChatGPT and Codex) takes no lifecycle hooks at all. So each listing is the
same plugin without them: Cork's skills and its remote MCP server, nothing
that runs on the user's computer by itself. Cork's hooks come from the
machine install (`npx corkcli`), which the cork-setup skill runs once the
user says yes; login and status use that install's program. The full
plugin stays where it is for `/plugin install cork@cork` and
`codex plugin add cork@cork`.

- claude: the Claude Code manifest (.claude-plugin/), with the icon where
  the Claude directory looks for it, .claude-plugin/icon.png.
- chatgpt: the Codex manifest (.codex-plugin/) with its listing fields, and
  the skills worded for any agent: OpenAI asks for no Claude-only wording.
  OpenAI's portal takes it as a ZIP (plugin/scripts/openai-zip.sh).

export_free.py writes them into the public repo as listings/claude and
listings/chatgpt; the Claude directory submission points at listings/claude.
"""
import json
import os
import re
import shutil
import sys

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
PLUGIN = os.path.join(REPO, "plugin")
FREE_SKILLS = os.path.join(REPO, "skills")
TREE = "https://github.com/corkcli/cork/tree/main/listings"

# login, status and eval run the plugin's launcher; in a listing there is
# none, so they run the machine install's program, and say how to get it
LAUNCHER_LINES = {
    '"${CLAUDE_PLUGIN_ROOT}/bin/cork" login': "~/.cork/bin/cork login",
    '"${CLAUDE_PLUGIN_ROOT}/bin/cork" status': "~/.cork/bin/cork status",
}
# any other command a skill runs through the launcher
LAUNCHER = ('"${CLAUDE_PLUGIN_ROOT}/bin/cork" ', "~/.cork/bin/cork ")
LAUNCHER_NOTE = (
    "The program is `bin/cork` in this plugin's folder, two levels above this skill's folder; "
    "if the path above comes out empty, run it from there."
)
MACHINE_NOTE = (
    "The program is Cork's machine install, `~/.cork/bin/cork` (`cork` on the PATH in a shell opened "
    "after the install). If it is not there, Cork is not set up on this machine yet: use the cork-setup "
    "skill, which asks the user first."
)
# ChatGPT has no shell of its own: the user runs the command
NO_SHELL = " Where you cannot run commands, give the user the command to run in a terminal instead."
# what only Claude Code understands, said for any agent (each must be found)
NEUTRAL = [
    ("Read only that range (offset/limit)", "read only that range"),
    ("(`/cork:login`)", "(Cork's login skill)"),
    (re.compile(r"From inside Claude Code, the plugin does the same:.*?come from the machine install above\.\n", re.S),
     "This plugin brings Cork's skills and MCP server; the hooks come from the machine install above.\n"),
    ("Ask the user before installing anything.", "Ask the user before installing anything." + NO_SHELL),
    (MACHINE_NOTE, MACHINE_NOTE + NO_SHELL),
]

ABOUT = """Cork keeps several coding agents (Claude Code, Codex, Cursor and others), on
one machine or across a team, from overwriting each other on one codebase,
and hands each agent what the others already learned.

- **cork-setup** installs Cork's hooks for the whole machine with
  `npx corkcli`, after asking you. That is what briefs each agent, tells it
  when another agent changes code it depends on, and holds a clashing write.
- **cork** teaches your agent to read what Cork tells it.
- **login** and **status** sign the machine in and say what Cork is doing.
- **eval** evaluates how you work with agents when you ask ("evaluate me"):
  your own agent writes one page, kept in Cork when you say so.
- The **MCP server** looks up any symbol, its blast radius and the team's
  notes; it asks you to sign in the first time an agent uses it.
"""

README_CLAUDE = f"""# Cork for the Claude plugin directory

The Cork plugin as the Claude plugin directory lists it: Cork's skills and its
remote MCP server (`https://mcp.corkcli.com`). It runs nothing on your
computer by itself.

{ABOUT}
The full plugin, which sets the hooks up by itself, is in the repository's
`plugin/` folder: `/plugin marketplace add corkcli/cork`, then
`/plugin install cork@cork`.

Website: https://corkcli.com · Docs: https://corkcli.com/docs/claude-code ·
Privacy: https://corkcli.com/privacy
"""

README_CHATGPT = f"""# Cork for ChatGPT and Codex

The Cork plugin as OpenAI's plugin directory lists it: Cork's skills and its
remote MCP server (`https://mcp.corkcli.com`). It runs nothing on your
computer by itself.

{ABOUT}
In Codex, the full plugin is in the repository's `plugin/` folder:
`codex plugin marketplace add corkcli/cork`, then `codex plugin add cork@cork`.

Website: https://corkcli.com · Docs: https://corkcli.com/docs/codex ·
Privacy: https://corkcli.com/privacy
"""


def write_json(path: str, value: dict) -> None:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        json.dump(value, f, indent=2, ensure_ascii=False)
        f.write("\n")


def common(out: str, readme: str) -> None:
    """What both listings carry: the MCP server, the license, the README."""
    if os.path.exists(out):
        shutil.rmtree(out)
    os.makedirs(out)
    shutil.copy2(os.path.join(PLUGIN, ".mcp.json"), os.path.join(out, ".mcp.json"))
    shutil.copy2(os.path.join(PLUGIN, "LICENSE"), os.path.join(out, "LICENSE"))
    with open(os.path.join(out, "README.md"), "w") as f:
        f.write(readme)


def write_skills(out: str, neutral: bool) -> None:
    skills = os.path.join(out, "skills")
    texts = {}
    for name in ("cork", "login", "status", "eval"):
        text = open(os.path.join(PLUGIN, "skills", name, "SKILL.md")).read()
        for old, new in LAUNCHER_LINES.items():
            text = text.replace(old, new)
        text = text.replace(*LAUNCHER)
        text = text.replace(LAUNCHER_NOTE, MACHINE_NOTE)
        # the line for a skill installed without the plugin says the same as the note now
        text = "\n".join(line for line in text.split("\n") if not line.startswith("Installed as a skill without the plugin"))
        texts[name] = text.replace("\n\n\n", "\n\n")
        assert "CLAUDE_PLUGIN_ROOT" not in text and "bin/cork\" " not in text, f"{name} still runs the launcher"
    texts["cork-setup"] = open(os.path.join(FREE_SKILLS, "cork-setup", "SKILL.md")).read()
    if neutral:
        for old, new in NEUTRAL:
            hits = sum(len(old.findall(t)) if isinstance(old, re.Pattern) else t.count(old) for t in texts.values())
            assert hits, f"no skill says {old!r} any more: update NEUTRAL"
            for name, text in texts.items():
                texts[name] = old.sub(new, text) if isinstance(old, re.Pattern) else text.replace(old, new)
        for name, text in texts.items():
            for claude_only in ("/plugin ", "/cork:", "offset/limit", "CLAUDE_"):
                assert claude_only not in text, f"{name} still says {claude_only!r}"
    for name, text in texts.items():
        os.makedirs(os.path.join(skills, name))
        with open(os.path.join(skills, name, "SKILL.md"), "w") as f:
            f.write(text)
    assert os.listdir(os.path.join(FREE_SKILLS, "cork-setup")) == ["SKILL.md"], "cork-setup has more files: copy them"


def build_claude(out: str) -> None:
    common(out, README_CLAUDE)
    # the manifest: the full plugin's, which declares no hooks (hooks.json is
    # found by its place, and the listing has no hooks/ folder)
    manifest = json.load(open(os.path.join(PLUGIN, ".claude-plugin", "plugin.json")))
    manifest.pop("hooks", None)
    manifest["repository"] = f"{TREE}/claude"
    # the directory reads the icon from .claude-plugin/icon.png
    os.makedirs(os.path.join(out, ".claude-plugin"))
    shutil.copy2(os.path.join(PLUGIN, manifest["icon"]), os.path.join(out, ".claude-plugin", "icon.png"))
    manifest["icon"] = "./.claude-plugin/icon.png"
    write_json(os.path.join(out, ".claude-plugin", "plugin.json"), manifest)
    write_skills(out, neutral=False)


def openai_mcp() -> dict:
    """The full plugin's MCP servers as OpenAI's portal takes them: each names
    its sign-in (`extensions["com.openai"].auth`, which a new public
    submission must carry), a client that registers itself (DCR) at the
    server's own endpoints, and no transport `type`, as Codex's .mcp.json has none."""
    servers = json.load(open(os.path.join(PLUGIN, ".mcp.json")))["mcpServers"]
    entries = {}
    for name, server in servers.items():
        base = server["url"].rstrip("/")
        entries[name] = {"url": server["url"], "extensions": {"com.openai": {"auth": {
            "type": "oauth",
            "authorizationUrl": f"{base}/authorize",
            "tokenUrl": f"{base}/token",
            "registrationUrl": f"{base}/register",
            "oidcUserinfoEndpoint": f"{base}/userinfo",
            "client": {"mode": "dcr"},
        }}}}
    return {"mcpServers": entries}


def build_chatgpt(out: str) -> None:
    common(out, README_CHATGPT)
    write_json(os.path.join(out, ".mcp.json"), openai_mcp())
    manifest = json.load(open(os.path.join(PLUGIN, ".codex-plugin", "plugin.json")))
    # the full plugin's empty `hooks` keeps Codex from loading hooks/hooks.json;
    # OpenAI's portal refuses a plugin that names hooks at all
    manifest.pop("hooks", None)
    manifest["repository"] = f"{TREE}/chatgpt"
    write_json(os.path.join(out, ".codex-plugin", "plugin.json"), manifest)
    shutil.copytree(os.path.join(PLUGIN, "assets"), os.path.join(out, "assets"))
    write_skills(out, neutral=True)


BUILDS = {"claude": build_claude, "chatgpt": build_chatgpt}

if __name__ == "__main__":
    if len(sys.argv) < 3 or sys.argv[1] not in BUILDS:
        sys.exit(__doc__)
    BUILDS[sys.argv[1]](os.path.abspath(sys.argv[2]))
    print(sys.argv[1], "listing written to", sys.argv[2])
