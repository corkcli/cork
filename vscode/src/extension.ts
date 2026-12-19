/**
 * Cork — Live Agent Awareness.
 *
 * Zero-config: Cork is installed once per machine, so the server and
 * workspace come from ~/.cork/machine.json (a machine on its team's
 * servers), the repo id from the git origin, and the token from
 * ~/.cork/credentials.json (the same workspace-keyed token the hooks use).
 * A machine set up before the rename keeps ~/.collide, which is read when
 * ~/.cork is not there. A repo still on the retired per-repo setup carries
 * .cork/config.json (or .collide/config.json), which is read first. Anything
 * else (the free version, which stays on the machine) and the extension
 * stays silent.
 *
 * Settings are cork.*; a collide.* setting from before the rename is still
 * read while its cork.* form is unset, and the collide.* command ids still
 * run (for existing keybindings).
 *
 * What it does:
 *  - polls the activity API and decorates the open file's gutter with the
 *    line ranges teammates (human or agent) recently edited — hover shows
 *    who, which model, tokens, branch, and how long ago
 *  - flags OVERLAPS in red: their recent range intersects lines you have
 *    changed locally (uncommitted, vs HEAD) — a conflict you can still avoid
 *  - a Team view: everyone in the workspace, what they're editing/reading
 *    right now, their intents in flight (with issue refs), live/idle
 *  - a status bar presence counter that opens the dashboard
 */

import { execFile } from "child_process";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import * as vscode from "vscode";

/* ---------------- config discovery (same rules as the hooks) ---------------- */

type RepoConfig = { server: string; repo: string; workspace: string; root: string; token: string };

function readJson(file: string): Record<string, unknown> | null {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8")) as Record<string, unknown>;
  } catch {
    return null;
  }
}

/** `github.com/owner/name` from the checkout's origin, as the hooks name a repo. */
function originRepoId(root: string): string {
  let text = "";
  try {
    text = fs.readFileSync(path.join(root, ".git", "config"), "utf8");
  } catch {
    return "";
  }
  const section = text.split(/^\[/m).find((part) => part.startsWith('remote "origin"]'));
  const url = section?.match(/^\s*url\s*=\s*(\S+)/m)?.[1] ?? "";
  return url
    .replace(/^[a-z+]+:\/\//, "")
    .replace(/^[^@/]+@/, "")
    .replace(/^([^/:]+):/, "$1/")
    .replace(/\.git$/, "")
    .replace(/\/+$/, "");
}

/** ~/.cork/<name>, else the pre-rename ~/.collide/<name> (never moved). */
function machineFile(name: string): Record<string, unknown> | null {
  return (
    readJson(path.join(os.homedir(), ".cork", name)) ??
    readJson(path.join(os.homedir(), ".collide", name))
  );
}

/** A cork.* setting, else the same collide.* one a user set before the rename. */
function setting<T>(key: string, fallback: T): T {
  const isSet = (section: string): boolean => {
    const seen = vscode.workspace.getConfiguration(section).inspect<T>(key);
    return (
      seen?.globalValue !== undefined ||
      seen?.workspaceValue !== undefined ||
      seen?.workspaceFolderValue !== undefined
    );
  };
  const section = !isSet("cork") && isSet("collide") ? "collide" : "cork";
  return vscode.workspace.getConfiguration(section).get<T>(key) ?? fallback;
}

function tokenFor(server: string, workspace: string): string {
  const creds = machineFile("credentials.json") ?? {};
  return String((workspace && creds[`${server}#${workspace}`]) || creds[server] || creds["token"] || "");
}

function discoverConfig(): RepoConfig | null {
  const machine = machineFile("machine.json") ?? {};
  for (const folder of vscode.workspace.workspaceFolders ?? []) {
    const root = folder.uri.fsPath;
    // a repo still on the retired per-repo setup names its own server
    const own =
      readJson(path.join(root, ".cork", "config.json")) ??
      readJson(path.join(root, ".collide", "config.json")) ??
      {};
    let server = String(own.server_url ?? "").replace(/\/+$/, "");
    let repo = String(own.repo_id ?? "");
    let workspace = String(own.workspace ?? "");
    if (!server && machine.mode === "cloud") {
      server = String(machine.server_url ?? "").replace(/\/+$/, "");
      workspace = String(machine.workspace ?? "");
      repo = originRepoId(root);
    }
    if (!server || !repo) continue;
    const token = tokenFor(server, workspace);
    if (!token) continue;
    return { server, repo, workspace, root, token };
  }
  return null;
}

/* ---------------- activity shapes (the dashboard API) ---------------- */

type Hunk = { op?: string; new_start?: number; new_end?: number };
type ActivityEvent = {
  kind: string;
  ts: number;
  user?: string;
  agent?: string;
  model?: string;
  tokens?: number;
  branch?: string;
  path?: string;
  action?: string;
  hunks?: Hunk[];
  lines_added?: number;
  lines_removed?: number;
};
type WorkspaceRow = {
  user: string;
  agent?: string;
  model?: string;
  branch?: string;
  task?: string;
  tokens_total?: number;
  online?: boolean;
  current_path?: string | null;
  last_activity_s?: number;
  editing?: { path: string; symbols: string[] } | null;
  focus?: { path: string; action: string; age_s?: number } | null;
};
type Intent = {
  intent_id: string;
  owner: string;
  summary?: string;
  change_type?: string;
  ref?: string;
  idle?: boolean;
  paths?: string[];
};
type Activity = { workspaces: WorkspaceRow[]; intents: Intent[]; recent_events: ActivityEvent[] };

/* ---------------- helpers ---------------- */

const EDIT_WINDOW_S = 4 * 3600; // gutters show the last few hours of motion

function shortUser(user: string): string {
  return user.includes("@") ? user.split("@")[0] : user;
}

function ago(seconds: number): string {
  if (seconds < 60) return `${Math.round(seconds)}s`;
  if (seconds < 3600) return `${Math.round(seconds / 60)}m`;
  return `${Math.round(seconds / 3600)}h`;
}

function shortModel(model?: string): string {
  return (model ?? "").replace(/^claude-/, "");
}

/** Local uncommitted line ranges (vs HEAD, staged + unstaged) for one file. */
function localChangedRanges(root: string, file: string): Promise<Array<[number, number]>> {
  return new Promise((resolve) => {
    execFile(
      "git",
      ["-C", root, "diff", "HEAD", "--unified=0", "--", file],
      { timeout: 3000 },
      (error, stdout) => {
        if (error) return resolve([]);
        const ranges: Array<[number, number]> = [];
        for (const match of stdout.matchAll(/^@@ [^+]*\+(\d+)(?:,(\d+))? @@/gm)) {
          const start = Number(match[1]);
          const count = match[2] === undefined ? 1 : Number(match[2]);
          if (count > 0) ranges.push([start, start + count - 1]);
        }
        resolve(ranges);
      },
    );
  });
}

function overlaps(a: [number, number], b: [number, number]): boolean {
  return a[0] <= b[1] && b[0] <= a[1];
}

/* ---------------- the extension ---------------- */

export function activate(context: vscode.ExtensionContext): void {
  let cfg = discoverConfig();
  let activity: Activity | null = null;
  let lastError = "";

  const teammateDeco = vscode.window.createTextEditorDecorationType({
    overviewRulerColor: new vscode.ThemeColor("editorInfo.foreground"),
    overviewRulerLane: vscode.OverviewRulerLane.Right,
    backgroundColor: "rgba(52, 211, 153, 0.07)",
    borderWidth: "0 0 0 2px",
    borderStyle: "solid",
    borderColor: "rgba(52, 211, 153, 0.65)",
    isWholeLine: true,
  });
  const conflictDeco = vscode.window.createTextEditorDecorationType({
    overviewRulerColor: new vscode.ThemeColor("editorError.foreground"),
    overviewRulerLane: vscode.OverviewRulerLane.Right,
    backgroundColor: "rgba(248, 113, 113, 0.10)",
    borderWidth: "0 0 0 2px",
    borderStyle: "solid",
    borderColor: "rgba(248, 113, 113, 0.9)",
    isWholeLine: true,
  });

  const statusBar = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 90);
  statusBar.command = "cork.openDashboard";
  context.subscriptions.push(statusBar, teammateDeco, conflictDeco);

  const teamProvider = new TeamProvider(() => activity);
  context.subscriptions.push(vscode.window.registerTreeDataProvider("corkTeam", teamProvider));

  async function poll(): Promise<void> {
    if (!cfg) {
      cfg = discoverConfig();
      if (!cfg) {
        statusBar.text = "$(broadcast) cork: off";
        statusBar.tooltip = "Cork is not on its team's servers for this workspace: install it once per machine (call Cork's setup tool from your agent) and link it to a workspace on Team.";
        statusBar.show();
        return;
      }
    }
    try {
      const url =
        `${cfg.server}/api/activity/${encodeURIComponent(cfg.repo)}` +
        `?workspace=${encodeURIComponent(cfg.workspace)}`;
      const response = await fetch(url, { headers: { Authorization: `Bearer ${cfg.token}` } });
      if (!response.ok) throw new Error(`activity ${response.status}`);
      activity = (await response.json()) as Activity;
      lastError = "";
    } catch (problem) {
      lastError = problem instanceof Error ? problem.message : "unreachable";
    }
    updateStatusBar();
    teamProvider.refresh();
    await decorateVisibleEditors();
  }

  function updateStatusBar(): void {
    if (!activity) {
      statusBar.text = "$(broadcast) cork: …";
      statusBar.tooltip = lastError ? `Cork unreachable: ${lastError}` : "connecting";
      statusBar.show();
      return;
    }
    const online = activity.workspaces.filter((row) => row.online).length;
    const inFlight = activity.intents.length;
    statusBar.text = `$(broadcast) cork: ${online} live${inFlight ? ` · ${inFlight} in flight` : ""}`;
    statusBar.tooltip = new vscode.MarkdownString(
      activity.workspaces
        .map((row) => {
          const doing = row.editing
            ? `editing ${row.editing.path}`
            : row.focus
              ? `${row.focus.action} ${row.focus.path}`
              : (row.current_path ?? "idle");
          return `**${shortUser(row.user)}** ${shortModel(row.model) || row.agent || ""} — ${doing}`;
        })
        .join("\n\n") || "nobody here yet",
    );
    statusBar.show();
  }

  async function decorateVisibleEditors(): Promise<void> {
    if (!cfg || !activity) return;
    const ignore = new Set(setting<string[]>("ignoreUsers", []));
    const now = Date.now() / 1000;

    for (const editor of vscode.window.visibleTextEditors) {
      const rel = path.relative(cfg.root, editor.document.uri.fsPath).split(path.sep).join("/");
      if (rel.startsWith("..")) continue;

      const edits = activity.recent_events.filter(
        (event) =>
          event.kind === "edit" &&
          event.path === rel &&
          !ignore.has(event.user ?? "") &&
          now - event.ts < EDIT_WINDOW_S &&
          (event.hunks ?? []).length > 0,
      );
      const local = await localChangedRanges(cfg.root, rel);

      const teamRanges: vscode.DecorationOptions[] = [];
      const conflictRanges: vscode.DecorationOptions[] = [];
      for (const event of edits) {
        for (const hunk of event.hunks ?? []) {
          if (hunk.op === "delete" || hunk.new_start == null) continue;
          const start = hunk.new_start;
          const end = Math.max(start, hunk.new_end ?? start);
          const range = new vscode.Range(
            Math.max(0, start - 1), 0,
            Math.min(editor.document.lineCount - 1, end - 1), 0,
          );
          const who = shortUser(event.user ?? "someone");
          const via = shortModel(event.model) || event.agent || "";
          const hover = new vscode.MarkdownString(
            `**${who}**${via ? ` (${via})` : ""} edited L${start}–${end}` +
              ` (+${event.lines_added ?? 0} −${event.lines_removed ?? 0})` +
              ` · ${ago(now - event.ts)} ago` +
              (event.branch ? ` · ⎇ ${event.branch}` : "") +
              (event.tokens ? ` · ${event.tokens.toLocaleString()} tok` : ""),
          );
          const conflicting = local.some((mine) => overlaps(mine, [start, end]));
          (conflicting ? conflictRanges : teamRanges).push({
            range,
            hoverMessage: conflicting
              ? new vscode.MarkdownString(`⚠ **overlaps your uncommitted changes** — ` + hover.value)
              : hover,
          });
        }
      }
      editor.setDecorations(teammateDeco, teamRanges);
      editor.setDecorations(conflictDeco, conflictRanges);
    }
  }

  const seconds = Math.max(
    4,
    setting<number>("pollSeconds", 8),
  );
  const timer = setInterval(() => void poll(), seconds * 1000);

  const refresh = (): void => void poll();
  const openDashboard = (): void => {
    const dash = setting<string>("dashboardUrl", "").replace(/\/+$/, "");
    if (dash) void vscode.env.openExternal(vscode.Uri.parse(`${dash}/dashboard`));
  };
  context.subscriptions.push({ dispose: () => clearInterval(timer) });

  context.subscriptions.push(
    vscode.commands.registerCommand("cork.refresh", refresh),
    vscode.commands.registerCommand("cork.openDashboard", openDashboard),
    // the pre-rename ids, so existing keybindings keep working
    vscode.commands.registerCommand("collide.refresh", refresh),
    vscode.commands.registerCommand("collide.openDashboard", openDashboard),
    vscode.window.onDidChangeVisibleTextEditors(() => void decorateVisibleEditors()),
    vscode.workspace.onDidSaveTextDocument(() => void decorateVisibleEditors()),
  );

  void poll();
}

export function deactivate(): void {
  /* timers and decorations are disposed via context.subscriptions */
}

/* ---------------- team tree ---------------- */

class TeamProvider implements vscode.TreeDataProvider<TeamItem> {
  private emitter = new vscode.EventEmitter<void>();
  readonly onDidChangeTreeData = this.emitter.event as vscode.Event<void | TeamItem | null | undefined>;

  constructor(private readonly activityOf: () => Activity | null) {}

  refresh(): void {
    this.emitter.fire();
  }

  getTreeItem(item: TeamItem): vscode.TreeItem {
    return item;
  }

  getChildren(item?: TeamItem): TeamItem[] {
    const activity = this.activityOf();
    if (!activity) return [];
    if (!item) {
      const people = activity.workspaces.map((row) => {
        const doing = row.editing
          ? `editing ${row.editing.symbols?.slice(0, 2).join(", ") || row.editing.path}`
          : row.focus
            ? `${row.focus.action} ${row.focus.path}`
            : (row.current_path ?? "");
        const node = new TeamItem(
          `${row.online ? "●" : "○"} ${shortUser(row.user)}`,
          vscode.TreeItemCollapsibleState.None,
        );
        node.description = [shortModel(row.model) || row.agent, row.branch && `⎇ ${row.branch}`, doing]
          .filter(Boolean)
          .join(" · ");
        node.tooltip = [
          row.user,
          row.task && `task: ${row.task}`,
          row.tokens_total ? `Σ ${row.tokens_total.toLocaleString()} tokens` : "",
        ]
          .filter(Boolean)
          .join("\n");
        return node;
      });
      const intents = activity.intents.map((intent) => {
        const node = new TeamItem(
          `⇢ ${shortUser(intent.owner)}: ${intent.summary || intent.change_type || "working"}`,
          vscode.TreeItemCollapsibleState.None,
        );
        node.description = [intent.ref, intent.idle ? "idle" : "", intent.paths?.[0]]
          .filter(Boolean)
          .join(" · ");
        return node;
      });
      return [...people, ...intents];
    }
    return [];
  }
}

class TeamItem extends vscode.TreeItem {}
