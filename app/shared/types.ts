// What the main process, the renderer and the live room say to each other.
// Plain data only: every value here crosses IPC or a WebSocket as JSON.

/** Where an agent's model comes from. Claude Code runs on the person's own
 * Claude sign-in (or an Anthropic key); the rest are API keys the person
 * pastes in, spoken to through their OpenAI-compatible endpoints. */
export type ProviderId = "claude-code" | "openai" | "openrouter" | "gemini";

export const PROVIDERS: Record<ProviderId, { label: string; keyLabel?: string; keyUrl?: string; models: string[] }> = {
  "claude-code": { label: "Claude", models: ["default", "opus", "sonnet", "haiku", "fable"] },
  openai: { label: "OpenAI", keyLabel: "OpenAI API key", keyUrl: "https://platform.openai.com/api-keys", models: [] },
  openrouter: { label: "OpenRouter", keyLabel: "OpenRouter API key", keyUrl: "https://openrouter.ai/keys", models: [] },
  gemini: { label: "Gemini", keyLabel: "Gemini API key", keyUrl: "https://aistudio.google.com/apikey", models: [] },
};

/** What an agent may do without asking: edit files only, or edit and run commands. */
export type Access = "edits" | "full";

export type AgentStatus = "starting" | "thinking" | "typing" | "running" | "idle" | "error" | "stopped";

export type Person = {
  /** stable per person: the Cork uid, or the email when that is all there is */
  uid: string;
  name: string;
  email?: string;
  color: string;
};

export type AgentInfo = {
  id: string;
  name: string;
  provider: ProviderId;
  model: string;
  access: Access;
  status: AgentStatus;
  /** the task in a few words: the first prompt, cut short */
  task: string;
  /** the file it is working in now */
  file?: string;
  owner: Person;
  startedAt: number;
  costUsd?: number;
  tokens?: number;
};

export type ToolState = "running" | "done" | "error" | "blocked";

export type AgentItem =
  | { kind: "user"; id: string; text: string; from?: string; at: number }
  | { kind: "text"; id: string; text: string; at: number }
  | { kind: "thinking"; id: string; text: string; at: number }
  | {
      kind: "tool";
      id: string;
      tool: string;
      title: string;
      file?: string;
      detail?: string;
      state: ToolState;
      result?: string;
      added?: number;
      removed?: number;
      at: number;
    }
  | { kind: "notice"; id: string; text: string; tone: "info" | "warn" | "error"; at: number };

/** An edit as the model writes it: where it goes (`anchor`, the text it
 * replaces) and the new text so far. `done` once the edit has landed. */
export type Typing = { file: string; anchor?: string; text: string; whole: boolean; done?: boolean };

/** What an edit touches on screen: strings and classes the preview can find. */
export type Touch = { file: string; texts: string[]; classes: string[]; route?: string; at: number };

export type AgentEvent =
  | { type: "info"; agent: AgentInfo }
  | { type: "item"; agentId: string; item: AgentItem }
  | { type: "append"; agentId: string; itemId: string; text: string }
  | { type: "patch"; agentId: string; itemId: string; patch: Partial<Extract<AgentItem, { kind: "tool" }>> }
  | { type: "typing"; agentId: string; typing: Typing | null }
  | { type: "touch"; agentId: string; touch: Touch }
  | { type: "removed"; agentId: string };

/** A pointer over the preview, as a path to the element under it and where
 * in that element: the same spot on every screen size. */
export type PreviewPointer = { route: string; path: string; rx: number; ry: number };

export type Presence = {
  view: "preview" | "code";
  file?: string;
  line?: number;
  route?: string;
  pointer?: PreviewPointer | null;
};

/** Who sent a frame, stamped by the server (never by the sender). */
export type Peer = { conn: string; uid: string; email: string; name: string };

/** Frames a client sends into its repo's live room. */
export type LiveOut =
  | { t: "hello"; name: string; color: string; client: string }
  | { t: "presence"; presence: Presence }
  | { t: "agents"; agents: AgentInfo[] }
  | { t: "agent"; event: AgentEvent }
  | { t: "message"; to: string; text: string; fromAgent?: string };

/** Frames the room sends: anything another client sent, stamped `from`, plus
 * the welcome (everyone already here, as they last said) and departures. */
export type LiveIn =
  | (LiveOut & { from: Peer })
  | { t: "welcome"; you: Peer; peers: Array<{ peer: Peer; hello?: LiveOut; presence?: LiveOut; agents?: LiveOut }> }
  | { t: "left"; from: Peer };

export type LiveState = "off" | "connecting" | "live" | "local";

/** Cork on this machine, as the app found it. */
export type CorkStatus = {
  installed: boolean;
  binary?: string;
  version?: string;
  mode?: "cloud" | "free" | string;
  server?: string;
  workspace?: string;
  account?: string;
  signedIn: boolean;
  harnesses: string[];
};

export type RepoInfo = {
  root: string;
  name: string;
  /** github.com/owner/name, as Cork names a repo */
  repoId: string;
  branch: string;
};

export type FileEntry = { path: string; dir: boolean };

export type PreviewTarget = { dir: string; command: string; label: string };

/** Something a project runs: a web app, an API, a container, a database. */
export type ServiceKind = "web" | "api" | "container" | "database" | "worker";
export type Service = {
  id: string;
  name: string;
  kind: ServiceKind;
  /** the folder it runs in, from the repo's root ("." for the root) */
  dir: string;
  command: string;
  framework?: string;
  image?: string;
  port?: number;
  /** another script for the same folder, not its main one */
  alternate?: boolean;
};
export type ServiceState = {
  status: "stopped" | "starting" | "running" | "crashed" | "exited";
  log: string;
  url?: string;
  startedAt?: number;
  exitCode?: number;
};
export type ServicesSnapshot = { services: Service[]; states: Record<string, ServiceState>; preview: string | null };

/** A starting point for a new project. */
export type Template = { id: string; name: string; blurb: string; tags: string[]; needs?: string };
export type CreateProject = { template: string; name: string; prompt?: string; repoUrl?: string };

/** Every state carries every way to run the repo, so the window can always
 * offer something else to run. */
export type PreviewState =
  | { state: "idle"; targets: PreviewTarget[] }
  | { state: "starting"; target: PreviewTarget; log: string; targets: PreviewTarget[] }
  | { state: "running"; target: PreviewTarget; url: string; log: string; targets: PreviewTarget[] }
  | { state: "failed"; target: PreviewTarget; log: string; targets: PreviewTarget[] };

/** A teammate in Cork's activity feed: agents running anywhere (a terminal,
 * an IDE) that report through Cork's hooks, not only those in this app. */
export type Teammate = {
  user: string;
  agent?: string;
  model?: string;
  online?: boolean;
  doing?: string;
  path?: string;
  lastActivityS?: number;
};

export type Settings = {
  name: string;
  color: string;
  theme: "system" | "light" | "dark";
  defaultProvider: ProviderId;
  defaultModel: Record<ProviderId, string>;
  access: Access;
  /** which providers have a key stored (the keys themselves never leave main) */
  keys: Partial<Record<ProviderId, boolean>>;
  /** the window's zoom level (0 is 100%, each step 20%) */
  zoom?: number;
  /** the desktop, blurred, behind the window (macOS and Windows; Linux has
   * no blur behind windows, so the window paints its own light) */
  glass?: boolean;
  /** animations kept to a minimum */
  reduceMotion?: boolean;
};

export type StartAgent = { provider: ProviderId; model: string; access: Access; prompt: string; name?: string };

export const COLORS = ["#7C5CFF", "#FF5C8A", "#18A0FB", "#14AE5C", "#FF8A00", "#E2B203", "#00B8D9", "#F24822"];

/** A colour for anyone, the same on every screen: from their uid. */
export function colorFor(uid: string): string {
  let hash = 0;
  for (const ch of uid) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
  return COLORS[hash % COLORS.length];
}

export function shortName(user: string): string {
  const base = user.includes("@") ? user.split("@")[0] : user;
  return base.charAt(0).toUpperCase() + base.slice(1);
}
