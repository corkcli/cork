// The repo's live room on Cork's server (`/live/<repo>`): presence, every
// agent's stream and the messages between them, for everyone who has the
// repo open in the app. The server stamps who sent each frame; nothing here
// is stored. Without a Cork account the room is this app alone.
import type { AgentEvent, LiveIn, LiveOut, LiveState, Peer, Presence } from "../shared/types";
import type { Link } from "./cork";

type Listener = (frame: LiveIn) => void;
type StateListener = (state: { state: LiveState; you?: Peer }) => void;

const FLUSH_MS = 40;

export class LiveRoom {
  private socket: WebSocket | null = null;
  private status: LiveState = "off";
  private you: Peer | undefined;
  private queue: LiveOut[] = [];
  private presence: Presence | null = null;
  private presenceDirty = false;
  private timer: NodeJS.Timeout | null = null;
  private retry: NodeJS.Timeout | null = null;
  private backoff = 1000;
  private closed = false;
  /** the last of each, sent again after a reconnect so the room is current */
  private lastHello: LiveOut | null = null;
  private lastAgents: LiveOut | null = null;

  constructor(
    private link: Link | null,
    private onFrame: Listener,
    private onState: StateListener,
  ) {}

  state(): { state: LiveState; you?: Peer } {
    return { state: this.status, you: this.you };
  }

  private setState(state: LiveState): void {
    this.status = state;
    this.onState({ state, you: this.you });
  }

  start(hello: LiveOut): void {
    this.lastHello = hello;
    if (!this.link || !this.link.repoId) {
      this.setState("local");
      return;
    }
    this.connect();
  }

  /** A new name or colour: said to the room now, and on every reconnect. */
  hello(frame: LiveOut): void {
    this.lastHello = frame;
    if (this.socket?.readyState === WebSocket.OPEN) this.socket.send(JSON.stringify(frame));
  }

  private connect(): void {
    if (this.closed || !this.link) return;
    this.setState("connecting");
    const base = this.link.server.replace(/^http/, "ws");
    const url = `${base}/live/${this.link.repoId}?workspace=${encodeURIComponent(this.link.workspace)}&token=${encodeURIComponent(this.link.token)}`;
    let socket: WebSocket;
    try {
      socket = new WebSocket(url);
    } catch {
      this.later();
      return;
    }
    this.socket = socket;
    socket.onopen = () => {
      this.backoff = 1000;
      if (this.lastHello) socket.send(JSON.stringify(this.lastHello));
      if (this.lastAgents) socket.send(JSON.stringify(this.lastAgents));
      if (this.presence) socket.send(JSON.stringify({ t: "presence", presence: this.presence }));
    };
    socket.onmessage = (message) => {
      let frame: LiveIn;
      try {
        frame = JSON.parse(String(message.data)) as LiveIn;
      } catch {
        return;
      }
      if (frame.t === "welcome") {
        this.you = frame.you;
        this.setState("live");
      }
      this.onFrame(frame);
    };
    socket.onclose = (event) => {
      if (this.socket !== socket) return;
      this.socket = null;
      // refused (4401/4403), or a server without the room yet: this app
      // alone, trying again now and then in case it was a deploy. A room
      // that was live and dropped is reconnecting.
      const refused = event.code >= 4400 && event.code < 4500;
      this.setState(refused || this.status !== "live" ? "local" : "connecting");
      this.later();
    };
    socket.onerror = () => {
      /* onclose follows */
    };
  }

  private later(): void {
    if (this.closed || this.retry) return;
    const wait = Math.min(this.backoff, 60_000);
    this.backoff = Math.min(this.backoff * 2, 60_000);
    this.retry = setTimeout(() => {
      this.retry = null;
      this.connect();
    }, wait);
  }

  setPresence(presence: Presence): void {
    this.presence = presence;
    this.presenceDirty = true;
    this.schedule();
  }

  agents(frame: Extract<LiveOut, { t: "agents" }>): void {
    this.lastAgents = frame;
    this.push(frame);
  }

  agent(event: AgentEvent): void {
    // a copy: the session goes on changing its own objects (an item's text
    // grows) before this queue is sent
    event = structuredClone(event);
    // a run of text deltas to one item goes out as one frame
    const last = this.queue[this.queue.length - 1];
    if (
      event.type === "append" &&
      last?.t === "agent" &&
      last.event.type === "append" &&
      last.event.agentId === event.agentId &&
      last.event.itemId === event.itemId
    ) {
      last.event = { ...last.event, text: last.event.text + event.text };
      return;
    }
    if (event.type === "typing") {
      // only the newest state of an edit being typed matters
      const at = this.queue.findIndex((f) => f.t === "agent" && f.event.type === "typing" && f.event.agentId === event.agentId);
      if (at >= 0) this.queue.splice(at, 1);
    }
    this.push({ t: "agent", event });
  }

  message(to: string, text: string, fromAgent?: string): void {
    this.push({ t: "message", to, text, fromAgent });
  }

  private push(frame: LiveOut): void {
    this.queue.push(frame);
    this.schedule();
  }

  private schedule(): void {
    if (this.timer) return;
    this.timer = setTimeout(() => this.flush(), FLUSH_MS);
  }

  private flush(): void {
    this.timer = null;
    const socket = this.socket;
    const frames = this.queue;
    this.queue = [];
    if (this.presence && this.presenceDirty) frames.push({ t: "presence", presence: this.presence });
    if (!socket || socket.readyState !== WebSocket.OPEN) return;
    this.presenceDirty = false;
    for (const frame of frames) socket.send(JSON.stringify(frame));
  }

  close(): void {
    this.closed = true;
    if (this.retry) clearTimeout(this.retry);
    if (this.timer) clearTimeout(this.timer);
    this.socket?.close();
    this.socket = null;
  }
}
