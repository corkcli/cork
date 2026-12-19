// What the window does, in one place: the components call these.
import type { PreviewTarget, StartAgent } from "../shared/types";
import { fileTab, focusedGroup, loadDocks, loadEditors, openTab } from "./layout";
import { get, loadStudio, roomFrame, set, studio, toast } from "./store";

const cork = () => window.cork;

export async function boot(): Promise<void> {
  const [settings, cork_, claude, repo, recent, agents, live, preview, services] = await Promise.all([
    cork().settings(),
    cork().corkStatus(),
    cork().claudeCode(),
    cork().currentRepo(),
    cork().recentRepos(),
    cork().agents(),
    cork().live(),
    cork().preview(),
    cork().services(),
  ]);
  const own = Object.fromEntries(agents.map(({ info, items }) => [info.id, { info, items, typing: null, touch: null }]));
  set({ settings, cork: cork_, claude, repo, recent, agents: own, live: { state: live.state, you: live.you }, preview, services, studio: loadStudio(), docks: loadDocks(), editors: repo ? loadEditors(repo.root) : get().editors, ready: true });
  // a window that loaded after the room's welcome: the room as it stands
  if (live.you) {
    roomFrame({ t: "welcome", you: live.you, peers: live.peers ?? [] });
    for (const frame of live.frames ?? []) roomFrame(frame);
  }
  if (repo) void refreshFiles();
}

/** Back to Home: the project closes (what it runs stops), the window reloads. */
export async function goHome(): Promise<void> {
  await cork().closeRepo();
  window.location.reload();
}

/** Another repo: VS Code's services start once per window, so the window
 * reloads onto it. */
export async function openRepo(dir?: string): Promise<void> {
  const repo = dir ? await cork().openRepoAt(dir) : await cork().openRepo();
  if (repo) window.location.reload();
}

export async function refreshFiles(): Promise<void> {
  set({ files: await cork().listFiles() });
}

/** A file in an editor tab, in the code view: a preview tab (replaced by
 * the next one) unless kept, the way a single click in the file tree opens one. */
export function openFile(path: string, opts: { preview?: boolean; side?: boolean } = {}): void {
  if (get().studio.mode !== "code") studio({ mode: "code" });
  openTab(fileTab(path, opts.preview ?? false), { side: opts.side });
}

export function showPreview(): void {
  studio({ mode: "preview" });
}

export function showCode(): void {
  studio({ mode: "code" });
}

export function openSettings(): void {
  set({ settingsOpen: true });
}

/** Where this person is looking: the preview, or the focused file. */
export function looking(): { view: "code" | "preview"; file?: string } {
  if (get().studio.mode !== "code") return { view: "preview" };
  const g = focusedGroup();
  const tab = g?.tabs.find((t) => t.id === g.active);
  return tab?.kind === "file" ? { view: "code", file: tab.path } : { view: "code" };
}

export async function startAgent(request: StartAgent): Promise<void> {
  try {
    const info = await cork().startAgent(request);
    set({ selected: info.id });
  } catch (error) {
    toast(error instanceof Error ? error.message.replace(/^Error invoking remote method '[^']+': (Error: )?/, "") : "Could not start the agent");
  }
}

/** To one of this app's agents, or to a teammate's through the room. */
export async function sendTo(agentId: string, text: string): Promise<void> {
  const view = get().agents[agentId];
  if (!view) return;
  if (view.remote) {
    await cork().messageAgent(agentId, text);
    toast(`Sent to ${view.info.name}`);
  } else await cork().sendToAgent(agentId, text);
}

export async function runPreview(target?: PreviewTarget): Promise<void> {
  showPreview();
  await cork().startPreview(target);
}

export function follow(conn: string | null): void {
  set({ following: conn });
  if (conn) {
    const peer = get().peers[conn];
    if (peer) toast(`Following ${peer.name}. Press Esc to stop.`);
  }
}

/** Where this person is, for everyone else; sent at most every 50 ms. */
let presenceTimer = 0;
let pointer: { route: string; path: string; rx: number; ry: number } | null = null;
let line: number | undefined;
export function presenceChanged(patch: { pointer?: typeof pointer; line?: number } = {}): void {
  if ("pointer" in patch) pointer = patch.pointer ?? null;
  if ("line" in patch) line = patch.line;
  if (presenceTimer) return;
  presenceTimer = window.setTimeout(() => {
    presenceTimer = 0;
    const s = get();
    const where = looking();
    cork().setPresence({
      view: where.view,
      file: where.file,
      line: where.view === "code" ? line : undefined,
      route: s.route,
      pointer: where.view === "preview" ? pointer : null,
    });
  }, 50);
}
