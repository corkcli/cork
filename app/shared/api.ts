// The one surface the renderer has: `window.cork`, built by the preload.
import type {
  AgentEvent,
  AgentInfo,
  AgentItem,
  CorkStatus,
  FileEntry,
  LiveIn,
  LiveState,
  Peer,
  Presence,
  PreviewState,
  PreviewTarget,
  ProviderId,
  RepoInfo,
  Settings,
  ServicesSnapshot,
  StartAgent,
  Teammate,
  Template,
  CreateProject,
} from "./types";

export type Unsubscribe = () => void;

export type DiskStat = { type: "file" | "dir" | "link-file" | "link-dir"; ctime: number; mtime: number; size: number; readonly: boolean };
export type DiskResult = { ok: unknown } | { error: { code: string; message: string } };
export type DiskChange = { path: string; type: "updated" | "added" | "deleted" };

export interface CorkApi {
  platform: string;

  openRepo(): Promise<RepoInfo | null>;
  openRepoAt(dir: string): Promise<RepoInfo | null>;
  recentRepos(): Promise<string[]>;
  currentRepo(): Promise<RepoInfo | null>;
  /** close the open project (Home shows next) */
  closeRepo(): Promise<void>;
  listFiles(): Promise<FileEntry[]>;
  readFile(path: string): Promise<string>;
  writeFile(path: string, text: string): Promise<void>;
  onFilesChanged(cb: (paths: string[]) => void): Unsubscribe;
  /** VS Code's file service: the repo, and the person's VS Code files */
  disk(scheme: "file" | "vscode-userdata", op: string, path: string, a?: unknown, b?: unknown): Promise<DiskResult>;
  onDiskChanged(cb: (changes: DiskChange[]) => void): Unsubscribe;
  createFile(path: string): Promise<boolean>;
  mkdir(path: string): Promise<boolean>;
  rename(from: string, to: string): Promise<boolean>;
  /** to the system's trash, not gone */
  trash(path: string): Promise<boolean>;
  reveal(path: string): void;
  search(query: string, flags: { caseSensitive: boolean; word: boolean; regex: boolean }): Promise<Array<{ path: string; line: number; text: string }>>;
  /** the settings changed in the main process (the zoom, from the menu) */
  onSettings(cb: (settings: Settings) => void): Unsubscribe;

  corkStatus(): Promise<CorkStatus>;
  /** the workspace's agent code sharing, and where its owner changes it; null without a workspace */
  codeSharing(): Promise<{ on: boolean | null; page: string } | null>;
  installCork(): Promise<{ ok: boolean; log: string }>;
  corkLogin(): Promise<{ ok: boolean; log: string }>;
  onTeammates(cb: (rows: Teammate[]) => void): Unsubscribe;

  claudeCode(): Promise<{ path?: string; version?: string }>;
  listModels(provider: ProviderId): Promise<string[]>;
  startAgent(request: StartAgent): Promise<AgentInfo>;
  sendToAgent(id: string, text: string): Promise<void>;
  stopAgent(id: string): Promise<void>;
  removeAgent(id: string): Promise<void>;
  agents(): Promise<Array<{ info: AgentInfo; items: AgentItem[] }>>;
  /** to any agent in the room: this app's, or a teammate's */
  messageAgent(to: string, text: string): Promise<void>;
  onAgentEvent(cb: (event: AgentEvent) => void): Unsubscribe;

  settings(): Promise<Settings>;
  setSettings(patch: Partial<Settings>): Promise<Settings>;
  setKey(provider: ProviderId, key: string | null): Promise<Settings>;

  preview(): Promise<PreviewState>;
  startPreview(target?: PreviewTarget): Promise<void>;
  stopPreview(): Promise<void>;
  onPreview(cb: (state: PreviewState) => void): Unsubscribe;

  /** everything the project runs, and how each is doing */
  services(): Promise<ServicesSnapshot>;
  startService(id: string): Promise<void>;
  stopService(id: string): Promise<void>;
  refreshServices(): Promise<void>;
  onServices(cb: (snapshot: ServicesSnapshot) => void): Unsubscribe;

  templates(): Promise<{ templates: Template[]; available: Record<string, boolean>; home: string }>;
  /** a new project from a template, opened, running, with its first agent on the prompt */
  createProject(request: CreateProject): Promise<RepoInfo | null>;
  onProjectProgress(cb: (text: string) => void): Unsubscribe;

  /** the room's state, with everyone in it and their agents' events so far */
  live(): Promise<{ state: LiveState; you?: Peer; peers?: Extract<LiveIn, { t: "welcome" }>["peers"]; frames?: LiveIn[] }>;
  onLive(cb: (frame: LiveIn) => void): Unsubscribe;
  onLiveState(cb: (state: { state: LiveState; you?: Peer }) => void): Unsubscribe;
  setPresence(presence: Presence): void;

  openExternal(url: string): void;
  onMenu(cb: (command: string) => void): Unsubscribe;
  /** -1 smaller, 1 bigger, 0 back to 100% */
  zoom(step: -1 | 0 | 1): void;
  /** the colour theme changed: the window's own frame follows it */
  themeChanged(dark: boolean, titleBar: string): void;
}

declare global {
  interface Window {
    cork: CorkApi;
  }
}
