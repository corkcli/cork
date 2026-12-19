// What the window does, in one place: the components call these.
import type { PreviewTarget, StartAgent } from "../shared/types";
import { get, roomFrame, set, toast } from "./store";

const cork = () => window.cork;

export async function boot(): Promise<void> {
  const [settings, cork_, claude, repo, recent, agents, live, preview] = await Promise.all([
    cork().settings(),
    cork().corkStatus(),
    cork().claudeCode(),
    cork().currentRepo(),
    cork().recentRepos(),
    cork().agents(),
    cork().live(),
    cork().preview(),
  ]);
  const own = Object.fromEntries(agents.map(({ info, items }) => [info.id, { info, items, typing: null, touch: null }]));
  set({ settings, cork: cork_, claude, repo, recent, agents: own, live: { state: live.state, you: live.you }, preview, ready: true });
  // a window that loaded after the room's welcome: the room as it stands
  if (live.you) {
    roomFrame({ t: "welcome", you: live.you, peers: live.peers ?? [] });
    for (const frame of live.frames ?? []) roomFrame(frame);
  }
  applyTheme(settings.theme);
  if (repo) void refreshFiles();
}

export function applyTheme(theme: "system" | "light" | "dark"): void {
  if (theme === "system") document.documentElement.removeAttribute("data-theme");
  else document.documentElement.setAttribute("data-theme", theme);
}

export async function openRepo(dir?: string): Promise<void> {
  const repo = dir ? await cork().openRepoAt(dir) : await cork().openRepo();
  if (!repo) return;
  set({ repo, tabs: [], active: null, dirty: {}, agents: {}, selected: null, peers: {}, following: null, route: "/", recent: await cork().recentRepos() });
  set({ cork: await cork().corkStatus(), preview: await cork().preview() });
  await refreshFiles();
}

export async function refreshFiles(): Promise<void> {
  set({ files: await cork().listFiles() });
}

export function openFile(path: string, show = true): void {
  const s = get();
  set({ tabs: s.tabs.includes(path) ? s.tabs : [...s.tabs, path], active: path, ...(show ? { view: "code" as const } : {}) });
}

export function closeTab(path: string): void {
  const s = get();
  const tabs = s.tabs.filter((t) => t !== path);
  const at = s.tabs.indexOf(path);
  set({ tabs, active: s.active === path ? (tabs[Math.min(at, tabs.length - 1)] ?? null) : s.active });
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
  set({ view: "preview" });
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
    cork().setPresence({
      view: s.view,
      file: s.view === "code" ? (s.active ?? undefined) : undefined,
      line: s.view === "code" ? line : undefined,
      route: s.route,
      pointer: s.view === "preview" ? pointer : null,
    });
  }, 50);
}
