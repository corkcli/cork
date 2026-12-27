---
name: eval
description: Evaluate how the user works with AI coding agents and keep it in Cork. Use when the user asks to be evaluated, scored, rated or graded on how they use agents ("evaluate me", "score me", "how am I doing with agents", "am I getting better at this", "write my eval sheet"), to keep or share that evaluation in Cork, to see the whole eval they keep there or change it ("show me my eval", "edit my eval", "change rule 3 of my eval"), or for their Cork eval.
---

# Evaluate the user with Cork

Cork evals how a person works with coding agents (steering, execution, engineering, planning and coordination) from their Claude Code and Codex sessions on this machine, and has their own agent write one page about it: how they work, what works, where sessions slip, and three things to try.

## Write the sheet

Run this in a shell, with a 10-minute timeout (it takes a few minutes):

```sh
"${CLAUDE_PLUGIN_ROOT}/bin/cork" evaluate --write
```

It runs the user's own agent on their own plan, with no tools and no hooks, and prints the sheet. Show the sheet to the user as it is.

## Keep it in Cork

- When the user asked to keep, store or save it in Cork, run `"${CLAUDE_PLUGIN_ROOT}/bin/cork" evaluate --write --save` instead: it writes the eval and keeps it for the Cork server this machine signs in to, where everyone in the server can read it (a repo eval: those with access to the repo).
- Where and what about: add `--server NAME` for another server; `--repo .` (or `--repo REPO`) when they mean one repo, which makes it an eval of what works best there; `--desc "…"` with what they want it to be about, in their words ("how I do API work").
- Saved, its rules go to their own agents' sessions in that server or repo; shared, to their teammates' agents there too, and those agents coach each person to ask the way the rules say.
- After a plain `--write`, offer that once. On a yes, run `"${CLAUDE_PLUGIN_ROOT}/bin/cork" evaluate --save` to keep the sheet just written.
- `"${CLAUDE_PLUGIN_ROOT}/bin/cork" evaluate --share` (with the same `--server` / `--repo`) has their teammates' agents there work by its rules; `--unshare` takes that back. Share only when they ask.
- Without a Cork account the sheet stays on the machine; `"${CLAUDE_PLUGIN_ROOT}/bin/cork" login` adds one.

## See it, or change it

- To see the whole eval kept on Cork (both parts), run `"${CLAUDE_PLUGIN_ROOT}/bin/cork" evaluate --show` and show it as it is. Add `--server NAME` or `--repo REPO` for one kept elsewhere; it lists the others.
- To change it, run `"${CLAUDE_PLUGIN_ROOT}/bin/cork" evaluate --edit`: it writes the eval's two parts as Markdown text files and prints their paths. Edit them as the user asked with your edit tools: part one says how they work with agents; part two is the rules, one numbered rule a line with its evidence in brackets. Show them what changed, then run `"${CLAUDE_PLUGIN_ROOT}/bin/cork" evaluate --save` to upload the edited text in place of the copy on Cork.

For the numbers alone (the score, its weeks, their agents' record in each repo), run `"${CLAUDE_PLUGIN_ROOT}/bin/cork" evaluate` and summarize it in a few lines.

The program is `bin/cork` in this plugin's folder, two levels above this skill's folder; if the path above comes out empty, run it from there.

Installed as a skill without the plugin, there is no plugin folder: run `cork evaluate --write` instead (Cork's machine install, `npx corkcli`, puts `cork` in `~/.cork/bin`).
