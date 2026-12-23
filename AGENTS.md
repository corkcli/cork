# Working on Cork's open-source code

This repository is where everything of Cork you can download is developed
and released: the hooks that run in agent sessions, the `cork` program and
its local engine, the code parser, the real-time protocol, the Claude Code
and Codex plugin, the npm CLI, the Python SDK, the VS Code extension and the
desktop app. Changes land here by pull request. Cork's cloud (accounts,
billing, teams across machines, embeddings) and its website are not here.

## Layout

| Folder | What it is | License |
|---|---|---|
| `hooks/` | `cork-hooks`: what runs in agent sessions (briefings, the write gate, landing, messages, the MCP bridge, install) | MIT |
| `core/` | `cork-core`: the code parser and graph the hooks and the engine share | MIT |
| `protocol/` | The real-time protocol: spec, schema and golden vectors, the sans-IO engine, the code, notes and tasks domains, a reference server, a TypeScript client, the conformance suite | MIT |
| `free/` | `cork-free`: the local engine. It builds the one program, `cork`, with the hooks linked in, and runs as `cork local` on 127.0.0.1 | FSL-1.1-MIT |
| `plugin/` | The Claude Code and Codex plugin | MIT |
| `listings/` | The plugin as each plugin directory lists it, made from `plugin/` and `skills/` by `scripts/listing_plugin.py` | MIT |
| `skills/` | Official Cork skills for agents that use Cork | MIT |
| `npm/` | `corkcli` on npm: `npx corkcli` installs `cork` on a machine | MIT |
| `python/` | `cork-sdk`: Cork's Python SDK, and an installer for people with Python but no Node | MIT |
| `vscode/` | Cork's VS Code extension | MIT |
| `app/` | Cork, the desktop app (Electron) | FSL-1.1-MIT |
| `scripts/`, `tests/` | The smoke tests, the hooks' suite against a recorded server, and the scripts that make the listings and the protocol's own export | MIT |

A new file takes the license of the folder it is in.

## Build and test

What CI runs (`.github/workflows/build.yml`; the Rust on Linux, macOS and
Windows, the rest on Linux):

```sh
cd hooks && cargo test --release
cd free && cargo build --release && cargo test --release
cd core && cargo test --release
cd protocol && cargo test --release
python scripts/hook_smoke.py hooks/target/release/cork-hook
python scripts/free_smoke.py free/target/release/cork
python -m pytest hooks/tests/python
cd python && pip install -e ".[test]" && python -m pytest
cd vscode && npm ci && npm run compile
cd app && npm ci && npm run typecheck && npm test && npm run build
cd protocol/clients/ts && npm install && npm test
```

`cd hooks && cargo test --lib` runs only the hooks' unit tests, in seconds.

The end-to-end tests in `hooks/tests/` need git (`hooks/tests/python/`
drives the built hook against a recorded server instead). They build `../free` and
the protocol's reference server in release mode, so the first run takes
minutes. `shared_checkout.rs` also needs node and npm, and skips itself
without them.

## Rules for changes

- **The cloud is not in this tree.** Each cloud module the engine calls has a
  stand-in under `free/src/free/`, with the same names and free answers
  (for example, `effective_access` is always "write": on one machine there
  are no viewers). Cork's server is this engine built with
  `--no-default-features --features cloud,embeddings` and the cloud's own
  modules put in `free/cloud/`, which is ignored here and never committed.
  Never make the free build depend on the `cloud` feature, and keep a
  module's stand-in in step when its cloud side changes what it answers.
- **Tests run without the cloud.** A test, or the part of one, that needs a
  cloud module or asserts cloud-only behavior goes behind
  `#[cfg(feature = "cloud")]`. Keep the rest of the test running in the free
  build.
- **Hooks fail open.** If the engine is down or slow, the agent's tool call
  still goes ahead. `hooks/tests/protocol.rs` checks this.
- **Source code stays on the machine.** The hooks send a file's structure
  (names, signatures, docstrings, who calls what, a hash per line), never its
  text. The free version makes no calls out except to check for a signed
  update of itself. corkcli.com/data lists every request; keep it true.
- **Match the code around you**: its naming, its idioms and its comment
  density. Comments say why, in plain sentences.
- **`plugin/hooks.lock`** pins the released `cork` binaries by SHA-256. It
  changes with a release, not by hand.

## Releases

Each is a workflow in `.github/workflows/`, and each publishes a GitHub
release here:

- **The hooks and `cork`** (`release.yml`): a merge to main that changes
  `hooks/` or `core/` takes the next hook artifact version (the three lines
  in `hooks/src/report.rs`, `free/src/envelope.rs` and
  `free/src/blocks_golden.json`; a pull request never raises it), and that
  commit is built for every platform, signed and published as `hooks-vN`.
  Cork's server serves it to `install.sh`, `npx corkcli` and the hooks'
  self-update.
- **The npm CLI** (`npm.yml`): to npm, when `npm/package.json` has a new version.
- **The Python SDK** (`python.yml`): `python-vX.Y.Z`, and PyPI.
- **The VS Code extension** (`vscode.yml`): `vscode-vX.Y.Z` with the .vsix, and the Marketplace and Open VSX.
- **The desktop app** (`app.yml`): `app-vX.Y.Z` with the installers for every platform.

So releasing the npm CLI, the SDK, the extension or the app is raising its
version in a pull request.

## When Cork itself is running here

If you run Cork while you work on this repo (`npx corkcli`), its hooks brief
your agents and coordinate them like in any other repo. The skills in
`skills/` explain what arrives and how to act on it.

## Questions and changes

Open an issue or a pull request at
[github.com/corkcli/cork](https://github.com/corkcli/cork). More
about Cork: [corkcli.com](https://corkcli.com).
