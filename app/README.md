# Cork app

A multiplayer IDE for macOS, Windows and Linux.

- Open a repo, run it, and see everyone in it live: the people and their pointers, every agent, and the edit each agent is typing.
- Agents show up both in the running app and in the code.
- Your agents and your teammates' agents see each other, can message each other, and run through Cork's gate, so none of them overwrites another's work.

```sh
npm install
npm run dev        # Vite + Electron, reloading as you edit
npm test           # unit tests (node --test)
npm run typecheck
npm run dist       # installers in release/ (unsigned for now)
```

## How it fits together

| Where | What |
| --- | --- |
| `electron/main.ts` | The window, one repo at a time, and every IPC call. The window draws; disk, network, Cork and models all live in the main process. |
| `electron/cork.ts` | Cork on this machine, found the way the hooks and the VS Code extension find it (`~/.cork/machine.json`, `credentials.json`). Uses the machine's `cork` if there is one, else a copy bundled in the app. Runs Cork's hooks (`cork gate`, `cork report`) for the agents the app drives itself. |
| `electron/agents/claude-code.ts` | Claude on your own plan: the app drives your installed Claude Code headless (`claude -p --output-format stream-json --input-format stream-json --include-partial-messages`). Claude Code runs Cork's hooks; when the machine doesn't have them, they're passed per launch with `--settings`. |
| `electron/agents/api.ts`, `tools.ts` | OpenAI, OpenRouter and Gemini on API keys, through each one's OpenAI-compatible endpoint. The app runs the tool loop, with Cork's gate before every read, write and command and a report after. It also writes a Claude Code-shaped transcript, so Cork bills and attributes these agents like any other. |
| `electron/mcp-bridge.ts` | `team_agents` and `message_agent` as MCP tools for Claude Code agents, answered by the app over a local socket. |
| `electron/live.ts` | The repo's live room on Cork's server (`/live/<repo>`, `free/src/live.rs`): presence, every agent's stream, and messages between agents. Without a Cork account the room is just you. |
| `electron/preview.ts`, `preview-preload.ts` | Runs the repo's dev command and shows it. Inside the page, the preload shares your pointer as a path to the element under it, so it lands on the same spot on every screen size. It also finds the elements an agent's edit names (`shared/touch.ts`). |
| `src/` | The window: React with one external store, Monaco (VS Code's editor) loaded the first time the Code view opens, and hand-written CSS. |

Keys live encrypted in the OS keychain (`safeStorage`). The window only learns which providers have one.

## For developing and testing

- `CORK_APP_SERVER`, `CORK_APP_TOKEN`, `CORK_APP_WORKSPACE` and `CORK_APP_REPO_ID` point the app at a Cork server (a local one) instead of the machine's.
- `CORK_APP_USER_DATA` gives a second person on one computer their own settings.
- `CORK_APP_CORK_BIN` points at a stand-in for the `cork` program.
- `OPENAI_BASE_URL` points the OpenAI provider at any OpenAI-compatible endpoint.

## Not done yet

- **Signing and auto-update.** This needs an Apple Developer ID plus notarization and a Windows certificate. Builds are unsigned for now.
- **Claude plans in a shipped product.** Running people's own Claude Code on their own sign-in is fine for us. Before this ships to customers, confirm the setup with Anthropic: their terms don't let third-party products offer claude.ai sign-in or plan limits without approval. API keys are always fine.
- **More agent tools.** Codex CLI (ChatGPT plans) and Gemini CLI as drivers; today Gemini runs on an API key.
- **More of an IDE.** Language servers (Monaco has syntax checks only), a terminal, a git panel.
- **Mapping edits to elements.** It works from the text and classes an edit names. React's source locations would make it exact in dev builds.
