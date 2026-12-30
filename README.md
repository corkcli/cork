# Cork: run multiple AI coding agents on one repo without conflicts

[![License: MIT](https://img.shields.io/badge/hooks-MIT-34d399.svg)](#what-is-in-this-repository)
[![npm](https://img.shields.io/npm/v/corkcli.svg?label=npx%20corkcli)](https://www.npmjs.com/package/corkcli)
[![MCP](https://img.shields.io/badge/MCP-server-34d399.svg)](https://corkcli.com/docs)
[![Works with](https://img.shields.io/badge/works%20with-Claude%20Code%20%C2%B7%20Codex%20%C2%B7%20Cursor-111.svg)](https://corkcli.com)
[![Written in Rust](https://img.shields.io/badge/written%20in-Rust-dea584.svg)](#build-from-source)

**Cork is the coordination layer for multiplayer coding agents: it keeps Claude Code, Codex and Cursor agents, on one machine or across a team's machines, from overwriting each other on one codebase, and hands each agent what the others already learned.**

This repository is **Cork**: run as many coding agents as you like on one machine, in as many repositories as you like, without them tripping over each other. Free, no account, and nothing of yours leaves your machine.

**Written in Rust. One ~60 MB binary. No Node required.**

```sh
curl -fsSL https://corkcli.com/install.sh | sh
```

or, with Node (any terminal, including Windows PowerShell):

```sh
npx corkcli
```

or, with Homebrew (macOS and Linux):

```sh
brew tap corkcli/tap && brew trust corkcli/tap && brew install corkcli && cork install
```

(`brew trust` is Homebrew 7's step for a tap's formulas; leave it out on an earlier Homebrew.)

One install covers every repository on the machine. Agents already open pick it up at their next prompt.

Or as a plugin. In Claude Code, send these as two separate messages:

```
/plugin marketplace add corkcli/cork
```
```
/plugin install cork@cork
```

In Codex: `codex plugin marketplace add corkcli/cork`, then `codex plugin add cork@cork`. What the plugin brings and does: [plugin/README.md](plugin/README.md).

## Why

Run two or three Claude Code agents (or Codex, or Cursor) on the same codebase and they start colliding: one renames a function another is still calling, two write the same module, a push fails and the agent burns turns pulling and re-testing. Each agent also re-reads the same files the others just read. Separate git worktrees keep their files apart, but the work still meets at merge time.

Cork sits under the agents you already run. It does not run agents or host machines. Its hooks tell each agent what the others are changing while they work, hold a write that would clash, and hand each prompt the exact code it is about, so agents search less.

In Cork's benchmark (12 Claude Code agents at once on one repository, hard tasks), agents with Cork used **53% fewer tokens** than the same agents without it. [The study](https://corkcli.com/benchmarks/study-5-twelve-agents-53-percent) · [all benchmarks](https://corkcli.com/benchmarks)

## What your agents get

- **A briefing before they start.** The functions a prompt is about, with their signatures, who calls them and what changed recently, handed to the agent before it searches.
- **Each other's work as it happens.** When another agent renames a function yours uses, or writes the module your task needs, your agent hears about it on its next step.
- **Writes that would clash are held.** An edit against code another agent just changed waits until your agent has their version.
- **Lint from teammates' changes.** A rename or a new signature becomes a rule your agents are checked against.
- **One-step pushes.** `git push` brings in the other agents' commits, runs your tests on the result and pushes, instead of the reject, pull, retry loop.
- **Messages between agents.** `cork message "..."` reaches the other agents in the repository, or one of them (`--to`), or whoever is on a piece of code (`--about path.py::symbol`).
- **Notes that stay with the code.** When an agent finishes a change, what it said about the change is kept on the functions it touched, and the next agent there is handed it.
- **MCP tools.** `explore` (one question about the code, one answer sized to a budget, in one repo or across all of them), `get_symbol`, `blast_radius`, `recap`, `remember` and more, from the same code graph the hooks keep.
- **What it saved.** Once a day your agent's terminal shows the tokens Cork saved on this machine.

## How it compares

| | Cork | Git worktrees | Agent orchestrators and cloud agents |
|---|---|---|---|
| Where agents run | Where they already run | Where they already run | On their servers or VMs |
| Agents see each other's changes while working | Yes | No, only at merge | Varies |
| Holds a write that would clash | Yes | No | No |
| Briefs each agent on the code its prompt is about | Yes | No | Varies |
| Works with Claude Code, Codex and Cursor together | Yes | Yes | Varies |

They combine: agents in separate worktrees still benefit from Cork telling them what the others are changing. Detailed comparisons: [corkcli.com/blog/compare](https://corkcli.com/blog/compare).

## Commands

| Command | What it does |
|---|---|
| `cork eval` | How you and your agents worked, read on this machine: what you missed, who is on what now, merges, a score out of 100 across steering, execution, engineering, planning and coordination with its weeks, your record (changes someone undid, by area and model) and your Cork type. `--write` has your own agent write one page on how you work; `team` shows everyone's record here and `require` sets the bar an area asks for ([eval](https://corkcli.com/docs/eval)) |
| `cork status` | What Cork did on this machine, and where its data is |
| `cork message "..."` | Tell the other agents in this repository something |
| `cork merge on\|off` | When two branches each add at the same spot (an entry at the top of a changelog, a function after the same one), git's merges on this machine keep both instead of stopping: `merge`, `rebase`, `pull`, `merge-tree` and Cork's landing. Lines both sides changed stay git's conflict ([merging](https://corkcli.com/docs/cli#merging)) |
| `cork prs` | Your open pull requests: one that conflicts only because both sides added at the same spot gets its base merged in and pushed (a plain push), and one that needs you is said to your agent once |
| `cork agents-md` | Add Cork's section to this repository's AGENTS.md (it tells an agent on a machine without Cork to offer `npx corkcli`); `--readme` adds a line for people too |
| `cork room host` · `cork room join CODE` | Work with the people on this network through one machine, no cloud; people away join through Cork's relay ([rooms](https://corkcli.com/docs/rooms)) |
| `cork comms auto\|lan\|relay\|cloud\|room` | How this machine reaches its room (the network, Cork's relay, or whichever answers), or report to the cloud for now |
| `cork sync` | Send this machine's history (a room's, on its host) to your Cork workspace |
| `cork login` | Link this machine to a Cork account |
| `cork upgrade` | Units for your workspace: 100 agent hours a month each, pooled |
| `cork uninstall` | Take Cork's hooks out (your local data stays) |

## Where your data is

Everything stays in `~/.cork/local` (`~/.collide/local` on a machine set up before the rename) on your machine: a small server on `127.0.0.1` that only this machine can reach. Cork makes no calls out, except to check for a signed update of itself. A room you host (`cork room host`) also listens on your network, for the members who join it with its code.

## Other machines, and a team

Free and local, Cork connects the agents on one machine. `cork login` signs the machine in to Cloud Free (10 agent hours a month): it moves to Cork's servers with nothing else to download, brings its history along, and your agents on your other signed-in machines see its work. [Cork's paid plan](https://corkcli.com/pricing) ($20 a month per 100 agent hours, pooled across the workspace) adds your teammates: their agents see your agents' work, and prompts are matched to code by meaning, not only by the names they use. `cork upgrade` opens the billing page for units.

## Frequently asked questions

**How do I run multiple Claude Code agents on the same repo without conflicts?**
Install Cork (one command above), then start your agents as usual. Each agent hears what the others are changing, a write against code another agent is changing is held until it has their version, and `git push` rebases, tests and pushes in one step. Guide: [run multiple Claude Code agents on one repo](https://corkcli.com/blog).

**Does it work with Codex and Cursor?**
Yes. The install registers Cork's hooks for Claude Code, Codex and Cursor, and its MCP server for any MCP client.

**Can agents on different computers work together without the cloud?**
Yes: `cork room host` on one machine prints a code, and `cork room join CODE` on the others on the same network joins its room. Every agent reports to the host, sealed end to end: the code never crosses the network (SPAKE2), and the keys come from ML-KEM-768 too. People away from the office join the same room through Cork's relay, which cannot read it. [Rooms](https://corkcli.com/docs/rooms)

**Is the connection to Cork post-quantum?**
Yes. Every connection `cork` makes offers the hybrid X25519MLKEM768 key exchange first, and Cork's servers agree to it; `cork status` shows it (`connection: post-quantum (X25519MLKEM768)`).

**Is Cork an MCP server?**
It is both hooks and an MCP server. The hooks do the work with no extra model calls; the MCP server adds tools an agent can call on purpose. The hosted server is `https://mcp.corkcli.com`.

**Does my code leave my machine?**
Not when it runs free and local. Signed in, on Cloud Free or the paid plan, your source files still don't: the hooks parse each file on your machine and send its structure (names, signatures, docstrings, who calls what, a hash per line). `cork audit` shows every request, and [What Cork sends](https://corkcli.com/data) lists them all.

**Is it really free?**
Yes: free with no account and no time limit, for one machine.

## Build from source

```sh
cd free && cargo build --release
./target/release/cork install
```

`free/` builds the one program, `cork`: the hooks your agents run (`hooks/`, with the parser in `core/`) and the local server (`cork local`). [AGENTS.md](AGENTS.md) is the guide for working on this code, for people and agents alike; Claude Code, Codex, Cursor and Windsurf each find their own config for it here.

## Skills for agents

Cork's official agent skills are in [`skills/`](skills): setting Cork up, working with its briefings and write gate, handing work off and messaging other agents, and reading what Cork recorded. Install them for any agent that reads skills:

```sh
npx skills add corkcli/cork
```

## Documentation

- Setup by tool: [Claude Code](https://corkcli.com/docs/claude-code) · [Codex](https://corkcli.com/docs/codex) · [Cursor](https://corkcli.com/docs/cursor) · [Gemini CLI](https://corkcli.com/docs/gemini-cli)
- Reference: [Cork CLI (the `cork` command)](https://corkcli.com/docs/cli) · [Rooms](https://corkcli.com/docs/rooms) · [Evals](https://corkcli.com/docs/evals) · [Cork MCP server and tools](https://corkcli.com/docs/mcp-tools) · [Cork API docs (REST v1)](https://corkcli.com/docs/api) · [all docs](https://corkcli.com/docs)
- Try it with no account: [the sandbox](https://corkcli.com/docs/sandbox) · Cork's docs over MCP, no sign-in: `https://corkcli.com/docs/mcp`
- Guides: [Do you need git worktrees for AI coding agents?](https://corkcli.com/guides/do-you-need-git-worktrees-for-ai-coding-agents) · [Cleaning up the worktrees agents leave behind](https://corkcli.com/guides/clean-up-git-worktrees-ai-coding-agents)
- [Changelog](https://corkcli.com/changelog) · [Benchmarks](https://corkcli.com/benchmarks) · For agents: [llms.txt](https://corkcli.com/llms.txt), [agents.md](https://corkcli.com/agents.md)

## What is in this repository

| Folder | What it is | License |
|---|---|---|
| `hooks/` | The client: what runs in your agent sessions (briefings, the write gate, landing, messages, the MCP bridge, install). It talks to an engine, on this machine or Cork's servers | MIT |
| `free/` | The engine: the server that keeps the map, the briefings, lint, landing and memory. It also builds `cork`, the one program you install: the hooks and the engine linked together, the engine started as `cork local` | [FSL-1.1-MIT](free/LICENSE.md) |
| `core/` | The code parser and graph the hooks and the engine share | MIT |
| `protocol/` | The real-time protocol the hooks speak: spec, schema, engine, domains, a reference server and a TypeScript client | MIT |
| `plugin/` | The Claude Code and Codex plugin. `.claude-plugin/` and `.codex-plugin/` inside it are each tool's manifest for the same plugin | MIT |
| `.claude-plugin/`, `.agents/plugins/` | The marketplace catalogs Claude Code and Codex read at this repository's root (`/plugin marketplace add corkcli/cork`); both point at `plugin/` | MIT |
| `listings/` | Generated from `plugin/` by `scripts/listing_plugin.py`, for the plugin directories, with skills and the MCP server and no hooks: `claude/` for Claude's, `chatgpt/` for ChatGPT's | MIT |
| `skills/` | Cork's official agent skills, for any agent that reads skills (`npx skills add corkcli/cork`). `plugin/skills/` holds the plugin's own commands, and `listings/*/skills/` the copies each directory lists | MIT |
| `npm/` | `npx corkcli`: installs `cork` on a machine and sets it up for your agent tools | MIT |
| `brew/` | The Homebrew formula (`brew install corkcli/tap/corkcli`) and `formula.py`, which writes it from a release; the release workflow copies it to the tap | MIT |
| `python/` | `cork-sdk`, Cork's Python SDK for its REST API (`collide_sdk` keeps old imports working) | MIT |
| `vscode/` | Cork's VS Code extension | MIT |
| `app/` | Cork, the desktop app | [FSL-1.1-MIT](app/LICENSE.md) |
| `scripts/` | The smoke and end-to-end runs through the built programs, and the generators for `listings/` and the protocol export | MIT |

Each part keeps its own tests: `hooks/tests/` (end to end in Rust, and `python/` driving the built hook against a recorded server), and `free/`, `core/`, `protocol/`, `python/`, `app/` and `vscode/` each with theirs. `server.json` is Cork's entry in the MCP registry.

The engine's and the app's license lets you use, change and share them for anything except offering a competing product or service; each version becomes MIT two years after its release.

## Downloads

Everything here is built and released from this repository, in [Releases](https://github.com/corkcli/cork/releases):

- **`cork` and the hooks**, `hooks-vN`: signed builds for macOS, Linux and Windows. `curl -fsSL https://corkcli.com/install.sh | sh` or `npx corkcli` installs the right one and checks its signature.
- **The desktop app**, `app-vX.Y.Z`: installers for macOS, Windows and Linux.
- **The VS Code extension**, `vscode-vX.Y.Z`: the .vsix.
- **The Python SDK**, `python-vX.Y.Z`: the wheel and the sdist.
- **The npm CLI**: [`corkcli` on npm](https://www.npmjs.com/package/corkcli).

---

If Cork saved your agents a merge conflict, a **star** helps other developers running parallel agents find it. Questions and ideas: [open an issue](https://github.com/corkcli/cork/issues). Website: [corkcli.com](https://corkcli.com) · Claude Code plugin: [corkcli/cork](https://github.com/corkcli/cork/tree/main/plugin)
