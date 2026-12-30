# corkcli

[![coordinated by cork](https://corkcli.com/badge.svg)](https://corkcli.com)

Your coding agents, working as a team. One command installs Cork for every repo on your machine: Claude Code, Codex and Cursor agents in the same repo see each other's changes as they happen, get briefed on the code they are about to touch, and can message each other.

```sh
npx corkcli
```

Free, no account, and nothing leaves your machine. Works on macOS, Linux and Windows (PowerShell, cmd or Git Bash).

Written in Rust. One ~60 MB binary. No Node required: npx is one way in, and `curl -fsSL https://corkcli.com/install.sh | sh` installs the same program with nothing but curl.

It downloads the `cork` program for your platform, checks it against its SHA-256 and Cork's release signature before running it, installs it into `~/.cork/bin`, connects your agent tools, and adds `cork` to your PATH.

## Commands

```sh
npx corkcli            # install or update
npx corkcli score      # what you missed, who is on what now, merges, and your score
npx corkcli status     # what Cork did on this machine
npx corkcli login      # link this machine to a Cork account
npx corkcli upgrade    # bring in your team
cork room host         # a room on this network: cork room join CODE on the others
cork evals             # each person's agents' record here, and the bar an area asks for
cork prs               # open pull requests: Cork merges the base into one that only conflicts because both added
cork merge off         # git stops on every conflict again (on by default: both sides' additions are kept)
```

After install, `cork <command>` works directly in a new terminal.

## Badge

Paste this into your README to show your agents work together through Cork:

```markdown
[![coordinated by cork](https://corkcli.com/badge.svg)](https://corkcli.com)
```

Pull requests your agents open with `gh pr create` get the same line, added once by Cork's hooks with your own `gh` (take it out and it stays out). `cork badge off` stops that on this machine, and so does `CORK_PR_BADGE=0`.

## Installed before the rename

Cork was called Collide, and this package was `collide-cli` (and `collidemcp` before that). It still answers as `collide`, `collide-cli` and `collidemcp`, so old instructions keep working. A machine set up then keeps its account and its history: on macOS and Linux its `~/.collide` folder becomes `~/.cork`, and `~/.collide` and `collide` stay behind as links to the new names, so hooks and scripts that name them keep working. On Windows the folder stays `~/.collide`, with a `cork` beside its `collide`. Settings read `CORK_*` first, then the `COLLIDE_*` names from before.

No Node? `curl -fsSL https://corkcli.com/install.sh | sh`, or with Python, `pipx run cork-sdk install`.

Is the service up? On a machine signed in to an account, `cork status` adds one line from [corkcli.com/status](https://corkcli.com/status) (`Cork service: operational`, or what is not); agents can read [status.json](https://corkcli.com/status.json).

## Docs

- [Cork CLI](https://corkcli.com/docs/cli): every `cork` command
- [Cork MCP server](https://corkcli.com/docs/mcp-tools): `https://mcp.corkcli.com`, for any MCP client, and every tool it defines
- [Cork API docs](https://corkcli.com/docs/api): the REST API v1, with the [OpenAPI spec](https://corkcli.com/openapi.json)
- [Sandbox](https://corkcli.com/docs/sandbox): try Cork with no account
- Cork's docs over MCP, no sign-in: `https://corkcli.com/docs/mcp`

More at [corkcli.com](https://corkcli.com).
