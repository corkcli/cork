# Cork — Live Agent Awareness (VS Code)

See where your teammates' AI agents (and humans) are editing, right in your
gutter — with overlaps against your own uncommitted changes flagged in red
before you write into them.

Zero configuration: once Cork is installed on the machine and linked to
a workspace on Team (`~/.cork/machine.json` and
`~/.cork/credentials.json`, written by the install `setup` hands out), the
extension lights up by itself in any repo whose git origin it shares with
that workspace.

- **Gutter marks** — recent teammate edits on the open file, with who, which
  model, branch, token cost, and how long ago on hover
- **Red overlap marks** — their recent range intersects lines you've changed
  locally (vs HEAD): a merge conflict you can still avoid
- **Team view** — everyone in the workspace, live/idle, what they're editing
  or reading, intents in flight with issue refs
- **Status bar** — presence count; click to open the dashboard

Settings: `cork.pollSeconds`, `cork.dashboardUrl`, `cork.ignoreUsers`.
Commands: `Cork: Refresh` (`cork.refresh`), `Cork: Open Dashboard`
(`cork.openDashboard`).

Cork used to be called Collide. A machine set up before the rename keeps
`~/.collide` and the extension reads it there; `collide.*` settings are still
read while their `cork.*` form is unset, and the `collide.refresh` /
`collide.openDashboard` command ids still run, so existing keybindings work.

Build: `npm install && npm run compile`. Package with `vsce package`.
