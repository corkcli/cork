// Cork on this machine: where its program is, which server and workspace it
// reports to, the token it uses (the same rules as the hooks and the VS Code
// extension), and the hooks themselves, run for the agents this app drives
// on its own (the API-key ones; Claude Code runs Cork's hooks by itself).
import { spawn } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

import type { CorkStatus, RepoInfo, Teammate } from "../shared/types";
import { run, shellEnv } from "./env";

type Json = Record<string, unknown>;

function readJson(file: string): Json | null {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8")) as Json;
  } catch {
    return null;
  }
}

/** ~/.cork/<name>, else the pre-rename ~/.collide/<name>. */
function machineFile(name: string): Json | null {
  return readJson(path.join(os.homedir(), ".cork", name)) ?? readJson(path.join(os.homedir(), ".collide", name));
}

/** The machine's Cork (it updates itself, and agents outside the app run it),
 * else the copy this app ships, which covers the agents the app starts. */
/** The Cork account this machine is signed in as, when it is. */
export function accountUser(): string | null {
  const account = (machineFile("machine.json")?.account ?? {}) as Json;
  return typeof account.user === "string" && account.user ? account.user : null;
}

export function corkBinary(): string | null {
  if (process.env.CORK_APP_CORK_BIN) return process.env.CORK_APP_CORK_BIN;
  const exe = process.platform === "win32" ? ".exe" : "";
  for (const dir of [".cork", ".collide"]) {
    const file = path.join(os.homedir(), dir, "bin", `cork${exe}`);
    if (fs.existsSync(file)) return file;
  }
  const bundled = path.join(process.resourcesPath ?? "", "bin", `cork${exe}`);
  return process.resourcesPath && fs.existsSync(bundled) ? bundled : null;
}

/** Whether Claude Code on this machine already runs Cork's hooks (the
 * machine install puts them in its user settings): then a session the app
 * starts needs nothing more, and adding them again would run each twice. */
export function claudeHasCorkHooks(): boolean {
  const text = (() => {
    try {
      return fs.readFileSync(path.join(os.homedir(), ".claude", "settings.json"), "utf8");
    } catch {
      return "";
    }
  })();
  return /cork-machine|\.cork\/bin\/cork|collide-hook/.test(text);
}

/** Cork's hooks as Claude Code settings, for `claude --settings`. */
export function claudeHookSettings(binary: string): string {
  const command = (verb: string) => `"${binary}" ${verb}`;
  const report = [{ hooks: [{ type: "command", command: command("report"), timeout: 30 }] }];
  const tools = "Edit|Write|MultiEdit|NotebookEdit|Read|Grep|Glob|Bash";
  return JSON.stringify({
    hooks: {
      SessionStart: report,
      UserPromptSubmit: report,
      PreToolUse: [{ matcher: "Edit|Write|MultiEdit|Bash|Read", hooks: [{ type: "command", command: command("gate"), timeout: 30 }] }],
      PostToolUse: [{ matcher: tools, hooks: [{ type: "command", command: command("report"), timeout: 30 }] }],
      PostToolUseFailure: [{ matcher: tools, hooks: [{ type: "command", command: command("report"), timeout: 30 }] }],
      Stop: report,
      SessionEnd: report,
    },
  });
}

export type Link = { server: string; workspace: string; token: string; repoId: string };

/** The server, workspace and token for a repo: its own retired per-repo
 * config first, then the machine's. Null when Cork stays on this machine. */
export function linkFor(repo: RepoInfo | null): Link | null {
  // a server named outright (a local Cork server while developing, the tests)
  const env = process.env;
  if (env.CORK_APP_SERVER && env.CORK_APP_TOKEN) {
    return { server: env.CORK_APP_SERVER.replace(/\/+$/, ""), workspace: env.CORK_APP_WORKSPACE ?? "", token: env.CORK_APP_TOKEN, repoId: env.CORK_APP_REPO_ID || repo?.repoId || "" };
  }
  const machine = machineFile("machine.json") ?? {};
  let server = "";
  let workspace = "";
  if (repo) {
    const own = readJson(path.join(repo.root, ".cork", "config.json")) ?? readJson(path.join(repo.root, ".collide", "config.json")) ?? {};
    server = String(own.server_url ?? "");
    workspace = String(own.workspace ?? "");
  }
  if (!server && machine.mode === "cloud") {
    server = String(machine.server_url ?? "");
    workspace = String(machine.workspace ?? "");
  }
  server = server.replace(/\/+$/, "");
  if (!server) return null;
  const creds = machineFile("credentials.json") ?? {};
  const token = String((workspace && creds[`${server}#${workspace}`]) || creds[server] || creds.token || "");
  if (!token) return null;
  return { server, workspace, token, repoId: repo?.repoId ?? "" };
}

export async function corkStatus(repo: RepoInfo | null): Promise<CorkStatus> {
  const binary = corkBinary();
  const machine = machineFile("machine.json") ?? {};
  const account = (machine.account ?? {}) as Json;
  const harnesses = machine.harnesses && typeof machine.harnesses === "object" ? (machine.harnesses as Json) : {};
  const on = Object.entries(harnesses)
    .filter(([, value]) => !(value && typeof value === "object" && (value as Json).removed))
    .map(([name]) => name);
  let version: string | undefined;
  if (binary) {
    const answer = await run(binary, ["--version"], { timeoutMs: 5000 });
    version = (answer.stdout || answer.stderr).trim().split("\n")[0] || undefined;
  }
  const link = linkFor(repo);
  return {
    installed: Boolean(binary),
    binary: binary ?? undefined,
    version,
    mode: typeof machine.mode === "string" ? machine.mode : undefined,
    server: link?.server,
    workspace: String(account.workspace_name ?? link?.workspace ?? "") || undefined,
    account: typeof account.user === "string" ? account.user : undefined,
    signedIn: Boolean(link),
    harnesses: on,
  };
}

/** Install Cork the way the site's one line does. */
export async function installCork(): Promise<{ ok: boolean; log: string }> {
  const answer =
    process.platform === "win32"
      ? await run("npx", ["-y", "corkcli"], { timeoutMs: 300_000 })
      : await run("/bin/sh", ["-c", "curl -fsSL https://corkcli.com/install.sh | sh"], { timeoutMs: 300_000 });
  return { ok: answer.code === 0 && Boolean(corkBinary()), log: (answer.stdout + answer.stderr).slice(-6000) };
}

/** `cork login`: the browser signs in and the machine gets its credential. */
export async function corkLogin(): Promise<{ ok: boolean; log: string }> {
  const binary = corkBinary();
  if (!binary) return { ok: false, log: "Cork is not installed yet." };
  const answer = await run(binary, ["login"], { timeoutMs: 600_000 });
  return { ok: answer.code === 0, log: (answer.stdout + answer.stderr).slice(-4000) };
}

export type HookAnswer = { blocked?: string; context?: string };

/** One of Cork's hooks, run as Claude Code runs it: the event as JSON on
 * stdin, `gate` before a tool and `report` for everything else. Whatever
 * goes wrong, the agent carries on: Cork never stops work by failing. */
export function hook(kind: "gate" | "report", payload: Json): Promise<HookAnswer> {
  const binary = corkBinary();
  if (!binary) return Promise.resolve({});
  return new Promise((resolve) => {
    const child = spawn(binary, [kind], {
      env: { ...shellEnv(), CORK_MACHINE: "1", CLAUDE_PROJECT_DIR: String(payload.cwd ?? "") },
      cwd: String(payload.cwd ?? os.homedir()),
      windowsHide: true,
    });
    let stdout = "";
    let stderr = "";
    const timer = setTimeout(() => child.kill(), 30_000);
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("error", () => {
      clearTimeout(timer);
      resolve({});
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code === 2) return resolve({ blocked: stderr.trim() || "Cork stopped this write." });
      let answer: Json = {};
      try {
        answer = JSON.parse(stdout.trim() || "{}") as Json;
      } catch {
        return resolve(stdout.trim() ? { context: stdout.trim() } : {});
      }
      const specific = (answer.hookSpecificOutput ?? {}) as Json;
      const denied = specific.permissionDecision === "deny" || answer.decision === "block";
      const reason = String(specific.permissionDecisionReason ?? answer.reason ?? "");
      const context = [specific.additionalContext, answer.systemMessage].filter((v) => typeof v === "string" && v).join("\n");
      resolve({ blocked: denied ? reason || "Cork stopped this write." : undefined, context: context || undefined });
    });
    child.stdin.end(JSON.stringify(payload));
  });
}

type ActivityRow = {
  user: string;
  agent?: string;
  model?: string;
  online?: boolean;
  current_path?: string | null;
  last_activity_s?: number;
  editing?: { path: string; symbols: string[] } | null;
  focus?: { path: string; action: string } | null;
  task?: string;
};

/** Everyone Cork sees in this repo right now, from the activity API the
 * dashboard and the VS Code extension read. */
export async function teammates(link: Link): Promise<Teammate[]> {
  const url = `${link.server}/api/activity/${encodeURIComponent(link.repoId)}?workspace=${encodeURIComponent(link.workspace)}`;
  const response = await fetch(url, { headers: { Authorization: `Bearer ${link.token}` }, signal: AbortSignal.timeout(8000) });
  if (!response.ok) throw new Error(`activity ${response.status}`);
  const body = (await response.json()) as { workspaces?: ActivityRow[] };
  return (body.workspaces ?? []).map((row) => ({
    user: row.user,
    agent: row.agent,
    model: row.model,
    online: row.online,
    path: row.editing?.path ?? row.focus?.path ?? row.current_path ?? undefined,
    doing: row.editing ? "editing" : row.focus ? row.focus.action : row.task,
    lastActivityS: row.last_activity_s,
  }));
}
