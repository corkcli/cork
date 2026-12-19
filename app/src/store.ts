// The window's state: one object, replaced on change, read through
// selectors. Agent events and room frames arrive dozens of times a second,
// so they queue and apply once per animation frame.
import { useSyncExternalStore } from "react";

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
  RepoInfo,
  Settings,
  Teammate,
  Touch,
  Typing,
} from "../shared/types";
import { colorFor, shortName } from "../shared/types";

export type AgentView = {
  info: AgentInfo;
  items: AgentItem[];
  typing: Typing | null;
  touch: Touch | null;
  /** the room connection whose app runs it; absent for this app's own */
  remote?: string;
};

export type PeerView = { peer: Peer; name: string; color: string; presence?: Presence };

export type State = {
  ready: boolean;
  repo: RepoInfo | null;
  recent: string[];
  settings: Settings | null;
  cork: CorkStatus | null;
  claude: { path?: string; version?: string };
  view: "preview" | "code";
  sidebar: boolean;
  files: FileEntry[];
  tabs: string[];
  active: string | null;
  dirty: Record<string, boolean>;
  /** a path changed on disk, and when: the editor reloads it */
  changed: Record<string, number>;
  agents: Record<string, AgentView>;
  selected: string | null;
  live: { state: LiveState; you?: Peer };
  peers: Record<string, PeerView>;
  teammates: Teammate[];
  preview: PreviewState;
  route: string;
  following: string | null;
  palette: boolean;
  settingsOpen: boolean;
  toast: string | null;
};

let state: State = {
  ready: false,
  repo: null,
  recent: [],
  settings: null,
  cork: null,
  claude: {},
  view: "preview",
  sidebar: true,
  files: [],
  tabs: [],
  active: null,
  dirty: {},
  changed: {},
  agents: {},
  selected: null,
  live: { state: "off" },
  peers: {},
  teammates: [],
  preview: { state: "idle", targets: [] },
  route: "/",
  following: null,
  palette: false,
  settingsOpen: false,
  toast: null,
};

const listeners = new Set<() => void>();
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};

export function get(): State {
  return state;
}

export function set(patch: Partial<State> | ((s: State) => Partial<State>)): void {
  state = { ...state, ...(typeof patch === "function" ? patch(state) : patch) };
  for (const listener of listeners) listener();
}

export function useStore<T>(select: (s: State) => T): T {
  return useSyncExternalStore(subscribe, () => select(state));
}

let toastTimer = 0;
export function toast(text: string): void {
  set({ toast: text });
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => set({ toast: null }), 2600);
}

/* ---------------------------------------------------------- agent events */

function applyAgent(agents: Record<string, AgentView>, event: AgentEvent, remote?: string): Record<string, AgentView> {
  if (event.type === "info") {
    const was = agents[event.agent.id];
    return { ...agents, [event.agent.id]: was ? { ...was, info: event.agent, remote } : { items: [], typing: null, touch: null, info: event.agent, remote } };
  }
  if (event.type === "removed") {
    const { [event.agentId]: _gone, ...rest } = agents;
    return rest;
  }
  const view = agents[event.agentId];
  if (!view) return agents;
  let next: AgentView = view;
  switch (event.type) {
    case "item":
      next = { ...view, items: [...view.items, event.item].slice(-2000) };
      break;
    case "append":
      next = {
        ...view,
        items: view.items.map((item) => (item.id === event.itemId && "text" in item ? { ...item, text: item.text + event.text } : item)),
      };
      break;
    case "patch":
      next = {
        ...view,
        items: view.items.map((item) => (item.id === event.itemId && item.kind === "tool" ? { ...item, ...event.patch } : item)),
      };
      break;
    case "typing":
      next = { ...view, typing: event.typing };
      break;
    case "touch":
      next = { ...view, touch: event.touch };
      break;
  }
  return { ...agents, [event.agentId]: next };
}

type Queued = { kind: "agent"; event: AgentEvent; remote?: string } | { kind: "room"; frame: LiveIn };
let queue: Queued[] = [];
let scheduled = 0;

function drain(): void {
  scheduled = 0;
  const batch = queue;
  queue = [];
  let agents = state.agents;
  let peers = state.peers;
  let live = state.live;
  for (const entry of batch) {
    if (entry.kind === "agent") {
      agents = applyAgent(agents, entry.event, entry.remote);
      continue;
    }
    const frame = entry.frame;
    switch (frame.t) {
      case "welcome": {
        live = { ...live, you: frame.you };
        peers = {};
        agents = Object.fromEntries(Object.entries(agents).filter(([, a]) => !a.remote));
        for (const entry of frame.peers) {
          const hello = entry.hello?.t === "hello" ? entry.hello : undefined;
          const presence = entry.presence?.t === "presence" ? entry.presence.presence : undefined;
          peers[entry.peer.conn] = {
            peer: entry.peer,
            name: hello?.name ?? shortName(entry.peer.name || entry.peer.email),
            color: hello?.color ?? colorFor(entry.peer.uid),
            presence,
          };
          if (entry.agents?.t === "agents")
            for (const info of entry.agents.agents) agents = applyAgent(agents, { type: "info", agent: info }, entry.peer.conn);
        }
        break;
      }
      case "left": {
        const { [frame.from.conn]: _gone, ...rest } = peers;
        peers = rest;
        agents = Object.fromEntries(Object.entries(agents).filter(([, a]) => a.remote !== frame.from.conn));
        break;
      }
      default: {
        const conn = frame.from.conn;
        const known = peers[conn] ?? { peer: frame.from, name: shortName(frame.from.name || frame.from.email), color: colorFor(frame.from.uid) };
        if (frame.t === "hello") peers = { ...peers, [conn]: { ...known, name: frame.name, color: frame.color } };
        else if (frame.t === "presence") peers = { ...peers, [conn]: { ...known, presence: frame.presence } };
        else if (frame.t === "agents") {
          peers = peers[conn] ? peers : { ...peers, [conn]: known };
          const keep = new Set(frame.agents.map((a) => a.id));
          agents = Object.fromEntries(Object.entries(agents).filter(([id, a]) => a.remote !== conn || keep.has(id)));
          for (const info of frame.agents) agents = applyAgent(agents, { type: "info", agent: info }, conn);
        } else if (frame.t === "agent") {
          peers = peers[conn] ? peers : { ...peers, [conn]: known };
          agents = applyAgent(agents, frame.event, conn);
        }
      }
    }
  }
  set({ agents, peers, live });
}

function enqueue(entry: Queued): void {
  queue.push(entry);
  if (!scheduled) scheduled = requestAnimationFrame(drain);
}

export function agentEvent(event: AgentEvent): void {
  enqueue({ kind: "agent", event });
}

export function roomFrame(frame: LiveIn): void {
  enqueue({ kind: "room", frame });
}

/* ---------------------------------------------------------- derived */

/** This person: the room's word for them when live, else the settings.
 * Built from stable slices, so a render that reads it cannot loop. */
export function useMe(): { uid: string; name: string; color: string } {
  const uid = useStore((s) => s.live.you?.uid ?? "me");
  const name = useStore((s) => s.settings?.name ?? "You");
  const color = useStore((s) => s.settings?.color ?? "#7C5CFF");
  return { uid, name, color };
}

/** An agent's colour: its owner's, so a person and their agents read as one. */
export function agentColor(view: AgentView, s: State): string {
  if (view.remote) return s.peers[view.remote]?.color ?? view.info.owner.color;
  return s.settings?.color ?? view.info.owner.color;
}

export function busy(status: AgentInfo["status"]): boolean {
  return status === "thinking" || status === "typing" || status === "running" || status === "starting";
}
