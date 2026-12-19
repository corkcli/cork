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
  StartAgent,
  Teammate,
} from "./types";

export type Unsubscribe = () => void;

export interface CorkApi {
  platform: string;

  openRepo(): Promise<RepoInfo | null>;
  openRepoAt(dir: string): Promise<RepoInfo | null>;
  recentRepos(): Promise<string[]>;
  currentRepo(): Promise<RepoInfo | null>;
  listFiles(): Promise<FileEntry[]>;
  readFile(path: string): Promise<string>;
  writeFile(path: string, text: string): Promise<void>;
  onFilesChanged(cb: (paths: string[]) => void): Unsubscribe;

  corkStatus(): Promise<CorkStatus>;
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

  /** the room's state, with everyone in it and their agents' events so far */
  live(): Promise<{ state: LiveState; you?: Peer; peers?: Extract<LiveIn, { t: "welcome" }>["peers"]; frames?: LiveIn[] }>;
  onLive(cb: (frame: LiveIn) => void): Unsubscribe;
  onLiveState(cb: (state: { state: LiveState; you?: Peer }) => void): Unsubscribe;
  setPresence(presence: Presence): void;

  openExternal(url: string): void;
  onMenu(cb: (command: string) => void): Unsubscribe;
}

declare global {
  interface Window {
    cork: CorkApi;
  }
}
