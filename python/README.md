# cork-sdk

The Python client for [Cork](https://corkcli.com)'s REST API v1, and a way to install the native `cork` program without Node.

Cork used to be called Collide, and this package was `collide-sdk`. Code written for it keeps working: `import collide_sdk` still imports (with a `DeprecationWarning`), `Collide` and `AsyncCollide` are the same classes as `Cork` and `AsyncCork`, and every `COLLIDE_*` environment variable is still read when its `CORK_*` form is not set.

Cork lets your coding agents (Claude Code, Codex, Cursor) work as a team: agents in the same repo see each other's changes as they happen, get briefed on the code they are about to touch, and can message each other. This package lets a Python program or agent read and act on the same data: who is working where, the message thread, team notes and decisions, savings and costs, the weekly waste report and the code graph.

```sh
pip install cork-sdk
```

Python 3.9 or newer. One dependency: [httpx](https://www.python-httpx.org/).

## Quickstart

```python
from cork_sdk import Cork

client = Cork()  # CORK_TOKEN, or the credential `cork login` saved

for repo in client.repos.list():
    activity = client.activity.get(repo.id)
    for session in activity.sessions:
        print(repo.id, session.user, session.agent, session.current_path)

client.messages.send("github.com/acme/api", "Rebasing main in 5 minutes", anchor="api/app.py::create_app")
client.notes.remember("github.com/acme/api", "Retries go through send_with_backoff", anchor="api/http.py::send_with_backoff")
print(client.notes.recall("github.com/acme/api", "retries").notes)
print(client.savings.get("github.com/acme/api").tokens_saved)
```

Async, with the same resources and arguments:

```python
import asyncio
from cork_sdk import AsyncCork

async def main() -> None:
    async with AsyncCork() as client:
        report = await client.waste.get(weeks=4)
        print(report.totals["stale_writes_blocked"])

asyncio.run(main())
```

## Authentication and configuration

The token is taken from, in order:

1. `Cork(token="...")`
2. the `CORK_TOKEN` environment variable (or `COLLIDE_TOKEN`)
3. the machine credential in `~/.cork/credentials.json` (`~/.collide/credentials.json` on a machine set up before the rename), which `cork login` writes. The SDK only reads that file, picks the token the same way Cork's hooks do (server and workspace first, then the bare server, then the legacy `token`), and never prints it.

A token can be an OAuth access token (the `collide` scope, which keeps its name; see [auth.md](https://corkcli.com/auth.md)), the machine credential, or a dashboard sign-in token.

| Setting | Argument | Environment | Default |
| --- | --- | --- | --- |
| Server | `base_url=` | `CORK_BASE_URL` | `https://api.corkcli.com` |
| Workspace | `workspace=` | `CORK_WORKSPACE` | your default workspace, from `/api/v1/me` |
| Retries | `max_retries=` |  | 3 |
| Timeout | `timeout=` |  | 30 seconds |

Each `CORK_*` variable falls back to its `COLLIDE_*` form, so a machine configured before the rename needs no change.

## What it covers

| Resource | Methods |
| --- | --- |
| `client.me()`, `client.plans()`, `client.health()` | the account, the public plans, server health |
| `client.status()` | whether Cork is up: [corkcli.com/status](https://corkcli.com/status)'s JSON (public, no credential sent; [schema](https://corkcli.com/docs/api#status)) |
| `client.workspaces` | `list()`, `members()` |
| `client.repos` | `list()`, `clear_job(repo, "map" or "notes")` |
| `client.activity` | `get(repo)` (live sessions and intents), `ledger(repo)`, `sessions(repo)`, `search(repo, query)` |
| `client.messages` | `list(repo)`, `send(repo, text, to=, anchor=)` |
| `client.inbox` | `list(repo, session=)`, `wait(repo, timeout_s=)`, `wait_job(...)` |
| `client.notes` | `remember(repo, fact, anchor=, tags=)`, `recall(repo, query)`, `decisions(repo)`, `decide(repo, fact)`, `withdraw(repo, id)` |
| `client.tasks` | `defer(repo, note, paths=, symbols=)` |
| `client.savings`, `client.costs` | `get(repo, days=)` |
| `client.waste` | `get(weeks=)`, `report_job(weeks=)` |
| `client.graph` | `get(repo)`, `export(repo, format=)`, `export_job(repo)` |
| `client.jobs` | `create(operation, params)`, `get(job)`, `list()`, `cancel(job)`, `wait(job)`, `result(job)`, `run(operation, params)` |
| `client.request(method, path)` | any other route, as parsed JSON |

Every model types the common fields and keeps the full response in `.raw`; `model["field"]` reads anything else the server sent.

Not covered: claims (an MCP tool, not a REST route), workspace administration (invites, seats, billing), and the hook routes that report edits. Those belong to the dashboard and to Cork's own hooks.

## Retries, rate limits and idempotency

- `429` and `5xx` answers, timeouts and dropped connections are retried up to `max_retries` times. The SDK waits as long as `Retry-After` says, or until `RateLimit` resets, and otherwise backs off exponentially. It never waits more than 60 seconds for one retry.
- Every `POST`, `PUT`, `PATCH` and `DELETE` carries an `Idempotency-Key`. A call keeps one key across its retries, so a retried write lands once. Pass `idempotency_key=` to choose the key yourself.
- `client.rate_limit` holds the latest `RateLimit-*` headers (`limit`, `remaining`, `reset`).

## Async jobs

Long operations run as jobs: `202 Accepted` with a `Location` to poll.

```python
job = client.graph.export_job("github.com/acme/api")
job = client.jobs.wait(job, timeout=600)  # polls, honouring Retry-After
graph = client.jobs.result(job)           # inline, or fetched from result_url
```

`client.jobs.run(operation, params)` does all three. The operations are `graph-export`, `waste-report`, `repo-clear`, `inbox-wait` and `land-turn`. A job that fails or is cancelled raises `JobFailedError`, and one that outlives `timeout` raises `JobTimeoutError`.

## Errors

Every error is a `CorkError` (also importable as `CollideError`). Cork's answers raise `APIError` subclasses, which carry `.status`, `.code`, `.message`, `.body` and `.request_id`:

`BadRequestError` (400, 422), `AuthenticationError` (401), `PermissionDeniedError` (403), `NotFoundError` (404), `ConflictError` (409), `RateLimitError` (429, with `.retry_after`), `ServerError` (5xx).

`APIConnectionError` and `APITimeoutError` mean Cork could not be reached, and `ConfigError` means no token or workspace was found.

## Installing the native `cork` program

Without Node, this package installs Cork on your machine the same way `npx corkcli` and `curl -fsSL https://corkcli.com/install.sh | sh` do:

```sh
pipx run cork-sdk install     # or: pip install cork-sdk && cork-sdk install
```

Written in Rust. One ~60 MB binary. No Node required.

It downloads this platform's build from Cork's releases and checks it against its SHA-256 and the Ed25519 signature made with Cork's release key. Nothing is installed if either check fails. It then puts the program in `~/.cork/bin` and runs `cork install`, which connects Claude Code, Codex and Cursor. After that, `cork-sdk <command>` and `cork <command>` both forward to the native program.

On a machine set up before the rename, `~/.collide/bin` stays where it is: the program is written there as both `cork` and `collide`. The `collide-sdk` and `collide` commands this package used to install are still installed and do the same as `cork-sdk` and `cork`.

## Links

- Docs: https://corkcli.com/docs/python
- API reference: https://corkcli.com/openapi.json
- Licence: MIT
