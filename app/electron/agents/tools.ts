// The tools an API-key agent works with, and Cork's protocol around each
// one, as Claude Code runs it: the gate before a read, write or command
// (named as Claude Code names the tool, the vocabulary Cork's hooks speak),
// the report after, and whatever Cork says back handed to the model.
import { spawn } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";

import type { Access } from "../../shared/types";
import { hook } from "../cork";
import { run, shellEnv, which } from "../env";
import { listFiles, resolveInside } from "../workspace";

export const TOOL_DEFS = [
  {
    type: "function",
    function: {
      name: "read_file",
      description: "Read a file in the repo. Lines come numbered; the numbers are not part of the file.",
      parameters: {
        type: "object",
        properties: {
          path: { type: "string", description: "Path relative to the repo root" },
          offset: { type: "integer", description: "First line to read (1-based)" },
          limit: { type: "integer", description: "How many lines" },
        },
        required: ["path"],
      },
    },
  },
  {
    type: "function",
    function: {
      name: "edit_file",
      description: "Replace exact text in a file. old_string must match the file exactly and only once (or set replace_all).",
      parameters: {
        type: "object",
        properties: {
          path: { type: "string" },
          old_string: { type: "string" },
          new_string: { type: "string" },
          replace_all: { type: "boolean" },
        },
        required: ["path", "old_string", "new_string"],
      },
    },
  },
  {
    type: "function",
    function: {
      name: "write_file",
      description: "Create a file, or replace one whole. Prefer edit_file for changes to an existing file.",
      parameters: { type: "object", properties: { path: { type: "string" }, content: { type: "string" } }, required: ["path", "content"] },
    },
  },
  {
    type: "function",
    function: {
      name: "list_files",
      description: "List the repo's files, optionally only those whose path contains a text or matches a glob like src/**/*.tsx.",
      parameters: { type: "object", properties: { pattern: { type: "string" } } },
    },
  },
  {
    type: "function",
    function: {
      name: "search",
      description: "Search the repo's files for a regular expression. Returns path:line:text.",
      parameters: { type: "object", properties: { pattern: { type: "string" }, path: { type: "string" } }, required: ["pattern"] },
    },
  },
  {
    type: "function",
    function: {
      name: "run_command",
      description: "Run a shell command in the repo (tests, builds, git). Needs the person to have given full access.",
      parameters: { type: "object", properties: { command: { type: "string" } }, required: ["command"] },
    },
  },
  {
    type: "function",
    function: {
      name: "team_agents",
      description: "Who else is working in this repo right now: people, their agents, and what each is doing.",
      parameters: { type: "object", properties: {} },
    },
  },
  {
    type: "function",
    function: {
      name: "message_agent",
      description: "Send a message to another agent (by name) or to everyone. It arrives in their session as a new turn.",
      parameters: { type: "object", properties: { to: { type: "string", description: "An agent's name, or 'everyone'" }, text: { type: "string" } }, required: ["to", "text"] },
    },
  },
];

/** Each of our tools as Claude Code names it, with its input in Claude Code's shape. */
function asClaude(root: string, name: string, args: Record<string, any>): { tool: string; input: Record<string, unknown> } | null {
  const abs = (p: unknown) => path.resolve(root, String(p ?? ""));
  switch (name) {
    case "read_file":
      return { tool: "Read", input: { file_path: abs(args.path), offset: args.offset, limit: args.limit } };
    case "edit_file":
      return { tool: "Edit", input: { file_path: abs(args.path), old_string: args.old_string, new_string: args.new_string, replace_all: Boolean(args.replace_all) } };
    case "write_file":
      return { tool: "Write", input: { file_path: abs(args.path), content: args.content } };
    case "run_command":
      return { tool: "Bash", input: { command: args.command } };
    case "search":
      return { tool: "Grep", input: { pattern: args.pattern, path: args.path ? abs(args.path) : root } };
    case "list_files":
      return { tool: "Glob", input: { pattern: args.pattern ?? "**/*" } };
    default:
      return null;
  }
}

export type ToolContext = {
  root: string;
  access: Access;
  sessionId: string;
  transcript: string;
  team: () => string;
  message: (to: string, text: string) => Promise<string>;
};

export type ToolOutcome = { output: string; state: "done" | "error" | "blocked"; edit?: { file: string; oldText: string; newText: string; whole: boolean } };

const GATED = new Set(["Read", "Edit", "Write", "Bash"]);

export async function runTool(ctx: ToolContext, name: string, args: Record<string, any>): Promise<ToolOutcome> {
  const claude = asClaude(ctx.root, name, args);
  const base = { session_id: ctx.sessionId, transcript_path: ctx.transcript, cwd: ctx.root, permission_mode: ctx.access === "full" ? "bypassPermissions" : "acceptEdits" };
  if (claude && GATED.has(claude.tool)) {
    const gate = await hook("gate", { ...base, hook_event_name: "PreToolUse", tool_name: claude.tool, tool_input: claude.input });
    if (gate.blocked) {
      // a big file's whole read gets its outline first: that is an answer, not a refusal
      const state = claude.tool === "Read" ? "done" : "blocked";
      return { output: `Cork: ${gate.blocked}`, state };
    }
  }
  let outcome: ToolOutcome;
  try {
    outcome = await execute(ctx, name, args);
  } catch (error) {
    outcome = { output: error instanceof Error ? error.message : String(error), state: "error" };
  }
  if (claude) {
    const event = outcome.state === "error" ? "PostToolUseFailure" : "PostToolUse";
    const report = await hook("report", {
      ...base,
      hook_event_name: event,
      tool_name: claude.tool,
      tool_input: claude.input,
      tool_response: outcome.state === "error" ? { error: outcome.output } : { output: outcome.output.slice(0, 20_000) },
      ...(outcome.state === "error" ? { error: outcome.output } : {}),
    });
    if (report.context) outcome = { ...outcome, output: `${outcome.output}\n\n<cork>\n${report.context}\n</cork>` };
  }
  return outcome;
}

function numbered(text: string, offset = 1, limit = 2000): string {
  const lines = text.split("\n");
  const start = Math.max(1, offset);
  const slice = lines.slice(start - 1, start - 1 + limit);
  const width = String(start + slice.length).length;
  const body = slice.map((line, i) => `${String(start + i).padStart(width)}\t${line.length > 2000 ? line.slice(0, 2000) + "…" : line}`).join("\n");
  const more = start - 1 + slice.length < lines.length ? `\n… ${lines.length - (start - 1 + slice.length)} more lines (read with offset)` : "";
  return body + more;
}

function globToRegExp(glob: string): RegExp {
  let re = "";
  for (let i = 0; i < glob.length; i += 1) {
    const ch = glob[i];
    if (ch === "*" && glob[i + 1] === "*") {
      re += ".*";
      i += 1;
      if (glob[i + 1] === "/") i += 1;
    } else if (ch === "*") re += "[^/]*";
    else if (ch === "?") re += "[^/]";
    else re += ch.replace(/[.+^${}()|[\]\\]/g, "\\$&");
  }
  return new RegExp(`^${re}$`);
}

async function execute(ctx: ToolContext, name: string, args: Record<string, any>): Promise<ToolOutcome> {
  const root = ctx.root;
  switch (name) {
    case "read_file": {
      const full = resolveInside(root, String(args.path ?? ""));
      if (!fs.existsSync(full)) return { output: `${args.path} does not exist.`, state: "error" };
      return { output: numbered(fs.readFileSync(full, "utf8"), Number(args.offset) || 1, Number(args.limit) || 2000), state: "done" };
    }
    case "edit_file": {
      const rel = String(args.path ?? "");
      const full = resolveInside(root, rel);
      if (!fs.existsSync(full)) return { output: `${rel} does not exist. Use write_file to create it.`, state: "error" };
      const before = fs.readFileSync(full, "utf8");
      const oldText = String(args.old_string ?? "");
      const newText = String(args.new_string ?? "");
      if (!oldText) return { output: "old_string is empty.", state: "error" };
      const count = before.split(oldText).length - 1;
      if (count === 0) return { output: `old_string was not found in ${rel}. Read the file again; it may have changed.`, state: "error" };
      if (count > 1 && !args.replace_all) return { output: `old_string is in ${rel} ${count} times. Add more surrounding text, or set replace_all.`, state: "error" };
      const after = args.replace_all ? before.split(oldText).join(newText) : before.replace(oldText, () => newText);
      fs.writeFileSync(full, after);
      return { output: `Edited ${rel}.`, state: "done", edit: { file: rel, oldText, newText, whole: false } };
    }
    case "write_file": {
      const rel = String(args.path ?? "");
      const full = resolveInside(root, rel);
      fs.mkdirSync(path.dirname(full), { recursive: true });
      const content = String(args.content ?? "");
      fs.writeFileSync(full, content);
      return { output: `Wrote ${rel} (${content.split("\n").length} lines).`, state: "done", edit: { file: rel, oldText: "", newText: content, whole: true } };
    }
    case "list_files": {
      const pattern = String(args.pattern ?? "").trim();
      const all = await listFiles(root, 100_000);
      const match = !pattern ? () => true : /[*?]/.test(pattern) ? (p: string) => globToRegExp(pattern).test(p) : (p: string) => p.includes(pattern);
      const hits = all.map((f) => f.path).filter(match);
      return { output: hits.slice(0, 400).join("\n") + (hits.length > 400 ? `\n… ${hits.length - 400} more` : "") || "No files match.", state: "done" };
    }
    case "search": {
      const pattern = String(args.pattern ?? "");
      const where = args.path ? resolveInside(root, String(args.path)) : root;
      const rg = which("rg");
      const answer = rg
        ? await run(rg, ["--line-number", "--no-heading", "--color", "never", "--max-count", "20", "-e", pattern, where], { cwd: root, timeoutMs: 20_000 })
        : await run("git", ["-C", root, "grep", "-n", "-I", "-E", pattern, "--", path.relative(root, where) || "."], { timeoutMs: 20_000 });
      const lines = answer.stdout.split("\n").filter(Boolean).map((l) => (l.startsWith(root) ? l.slice(root.length + 1) : l));
      return { output: lines.slice(0, 200).join("\n") + (lines.length > 200 ? `\n… ${lines.length - 200} more` : "") || "No matches.", state: "done" };
    }
    case "run_command": {
      if (ctx.access !== "full")
        return {
          output: "Running commands needs full access, which the person has not given this agent. Say what you would run and why, and they can switch it on.",
          state: "error",
        };
      return runShell(root, String(args.command ?? ""));
    }
    case "team_agents":
      return { output: ctx.team() || "Nobody else is working in this repo right now.", state: "done" };
    case "message_agent":
      return { output: await ctx.message(String(args.to ?? ""), String(args.text ?? "")), state: "done" };
    default:
      return { output: `There is no tool called ${name}.`, state: "error" };
  }
}

function runShell(cwd: string, command: string): Promise<ToolOutcome> {
  return new Promise((resolve) => {
    const child = spawn(command, { cwd, env: shellEnv(), shell: true, windowsHide: true });
    let out = "";
    const take = (chunk: Buffer) => {
      out = (out + chunk.toString("utf8")).slice(-30_000);
    };
    child.stdout.on("data", take);
    child.stderr.on("data", take);
    const timer = setTimeout(() => child.kill(), 120_000);
    child.on("close", (code) => {
      clearTimeout(timer);
      resolve({ output: `${out.trim()}\n[exit ${code ?? "killed after 120s"}]`, state: code === 0 ? "done" : "error" });
    });
    child.on("error", (error) => {
      clearTimeout(timer);
      resolve({ output: error.message, state: "error" });
    });
  });
}
