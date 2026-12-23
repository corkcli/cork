---
name: eval
description: Evaluate how the user works with AI coding agents and keep it in Cork. Use when the user asks to be evaluated, scored, rated or graded on how they use agents ("evaluate me", "score me", "how am I doing with agents", "am I getting better at this", "write my eval sheet"), to keep or share that evaluation in Cork, or for their Cork eval.
---

# Evaluate the user with Cork

Cork evals how a person works with coding agents (steering, execution, engineering, planning and coordination) from their Claude Code and Codex sessions on this machine, and has their own agent write one page about it: how they work, what works, where sessions slip, and three things to try.

## Write the sheet

Run this in a shell, with a 10-minute timeout (it takes a few minutes):

```sh
"${CLAUDE_PLUGIN_ROOT}/bin/cork" eval --write
```

It runs the user's own agent on their own plan, with no tools and no hooks, and prints the sheet. Show the sheet to the user as it is.

## Keep it in Cork

- When the user asked to keep, store or save it in Cork, run `"${CLAUDE_PLUGIN_ROOT}/bin/cork" eval --write --save` instead: it writes the eval and keeps it for the Cork server this machine signs in to, where everyone in the server can read it (a repo eval: those with access to the repo).
- Where and what about: add `--server NAME` for another server; `--repo .` (or `--repo REPO`) when they mean one repo, which makes it an eval of what works best there; `--desc "…"` with what they want it to be about, in their words ("how I do API work").
- Saved, its rules go to their own agents' sessions in that server or repo; shared, to their teammates' agents there too, and those agents coach each person to ask the way the rules say.
- After a plain `--write`, offer that once. On a yes, run `"${CLAUDE_PLUGIN_ROOT}/bin/cork" eval --save` to keep the sheet just written.
- `"${CLAUDE_PLUGIN_ROOT}/bin/cork" eval --share` (with the same `--server` / `--repo`) has their teammates' agents there work by its rules; `--unshare` takes that back. Share only when they ask.
- Without a Cork account the sheet stays on the machine; `"${CLAUDE_PLUGIN_ROOT}/bin/cork" login` adds one.

For the numbers alone (the score, its weeks, their agents' record in each repo), run `"${CLAUDE_PLUGIN_ROOT}/bin/cork" eval` and summarize it in a few lines.

The program is `bin/cork` in this plugin's folder, two levels above this skill's folder; if the path above comes out empty, run it from there.

Installed as a skill without the plugin, there is no plugin folder: run `cork eval --write` instead (Cork's machine install, `npx corkcli`, puts `cork` in `~/.cork/bin`).
