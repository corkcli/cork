// Every agent in this window, and the room they share with everyone else's:
// starting and stopping them, their events out to the window and the live
// room, and messages between agents, whichever app (or terminal) runs them.
// Claude Code agents reach the room through a small MCP server
// (mcp-bridge.ts) that talks to this process over a local socket.
import { randomUUID } from "node:crypto";
import * as fs from "node:fs";
import * as net from "node:net";
import * as os from "node:os";
import * as path from "node:path";

import type { AgentEvent, AgentInfo, LiveIn, Peer, Person, StartAgent, Teammate } from "../../shared/types";
import { colorFor, shortName } from "../../shared/types";
import { corkBinary } from "../cork";
import { run } from "../env";
import { ApiSession } from "./api";
import { ClaudeCodeSession } from "./claude-code";
import type { Host, Session } from "./session";

const NAMES = ["Ada", "Grace", "Linus", "Alan", "Ken", "Barbara", "Margaret", "Dennis", "Edsger", "Donald", "Radia", "Frances", "Guido", "Hedy", "Niklaus", "Sophie"];

/** Someone else's app in the room, as they last said. */
type Remote = { peer: Peer; name: string; color: string; agents: AgentInfo[] };

export class Agents {
  private sessions = new Map<string, Session>();
  private remotes = new Map<string, Remote>();
  private teammates: Teammate[] = [];
  private server: net.Server | null = null;
  readonly socketPath: string;

  constructor(
    private root: string,
    private me: () => Person,
    private toWindow: (event: AgentEvent) => void,
    private toRoom: {
      agent(event: AgentEvent): void;
      agents(agents: AgentInfo[]): void;
      message(to: string, text: string, fromAgent?: string): void;
    },
    private bridgeScript: string,
  ) {
    this.socketPath =
      process.platform === "win32" ? `\\\\.\\pipe\\cork-app-${process.pid}-${randomUUID().slice(0, 8)}` : path.join(os.tmpdir(), `cork-app-${process.pid}-${randomUUID().slice(0, 8)}.sock`);
    this.listen();
  }

  private host(): Host {
    return {
      root: this.root,
      emit: (event) => this.emit(event),
      roster: (selfId) => this.roster(selfId),
      message: (fromId, to, text) => this.fromAgent(fromId, to, text),
    };
  }

  private emit(event: AgentEvent): void {
    this.toWindow(event);
    this.toRoom.agent(event);
    if (event.type === "info") this.toRoom.agents(this.list());
  }

  list(): AgentInfo[] {
    return [...this.sessions.values()].map((s) => s.info);
  }

  snapshot(): Array<{ info: AgentInfo; items: Session["items"] }> {
    return [...this.sessions.values()].map((s) => ({ info: s.info, items: s.items }));
  }

  start(request: StartAgent): AgentInfo {
    const used = new Set([...this.list(), ...[...this.remotes.values()].flatMap((r) => r.agents)].map((a) => a.name));
    const name = request.name?.trim() || NAMES.find((n) => !used.has(n)) || `Agent ${this.sessions.size + 1}`;
    const info: AgentInfo = {
      id: randomUUID(),
      name,
      provider: request.provider,
      model: request.model || "default",
      access: request.access,
      status: "starting",
      task: request.prompt.replace(/\s+/g, " ").slice(0, 90),
      owner: this.me(),
      startedAt: Date.now(),
    };
    const session =
      request.provider === "claude-code"
        ? new ClaudeCodeSession(info, this.host(), { script: this.bridgeScript, socket: this.socketPath })
        : new ApiSession(info, this.host());
    this.sessions.set(info.id, session);
    this.emit({ type: "info", agent: info });
    session.send(request.prompt);
    return info;
  }

  send(id: string, text: string): void {
    this.sessions.get(id)?.send(text);
  }

  stop(id: string): void {
    this.sessions.get(id)?.stop();
  }

  remove(id: string): void {
    const session = this.sessions.get(id);
    if (!session) return;
    session.dispose();
    this.sessions.delete(id);
    this.emit({ type: "removed", agentId: id });
    this.toRoom.agents(this.list());
  }

  setTeammates(rows: Teammate[]): void {
    this.teammates = rows;
  }

  /** What the room says, for routing and for each agent's sense of the team. */
  onRoom(frame: LiveIn): void {
    if (frame.t === "welcome") {
      this.remotes.clear();
      for (const entry of frame.peers) {
        const hello = entry.hello?.t === "hello" ? entry.hello : undefined;
        const agents = entry.agents?.t === "agents" ? entry.agents.agents : [];
        this.remotes.set(entry.peer.conn, { peer: entry.peer, name: hello?.name ?? shortName(entry.peer.name || entry.peer.email), color: hello?.color ?? colorFor(entry.peer.uid), agents });
      }
      return;
    }
    if (frame.t === "left") {
      this.remotes.delete(frame.from.conn);
      return;
    }
    const remote = this.remotes.get(frame.from.conn) ?? {
      peer: frame.from,
      name: shortName(frame.from.name || frame.from.email),
      color: colorFor(frame.from.uid),
      agents: [],
    };
    this.remotes.set(frame.from.conn, remote);
    if (frame.t === "hello") {
      remote.name = frame.name;
      remote.color = frame.color;
    } else if (frame.t === "agents") remote.agents = frame.agents;
    else if (frame.t === "agent" && frame.event.type === "info") {
      const at = remote.agents.findIndex((a) => a.id === (frame.event as { agent: AgentInfo }).agent.id);
      if (at >= 0) remote.agents[at] = frame.event.agent;
      else remote.agents.push(frame.event.agent);
    } else if (frame.t === "message") {
      const session = this.sessions.get(frame.to);
      const sender = frame.fromAgent ? `${frame.fromAgent} (${remote.name}'s agent)` : remote.name;
      if (session) session.send(frame.text, sender);
      else if (frame.to === "everyone") for (const s of this.sessions.values()) s.send(frame.text, sender);
    }
  }

  /** The others, in a few lines an agent can act on. */
  roster(selfId: string): string {
    const lines: string[] = [];
    const say = (a: AgentInfo, owner: string) =>
      `- ${a.name} (${owner}, ${a.provider === "claude-code" ? "Claude" : a.provider} ${a.model}): ${a.status}${a.file ? ` in ${a.file}` : ""}. Task: ${a.task}`;
    for (const s of this.sessions.values()) if (s.info.id !== selfId) lines.push(say(s.info, "same person as you"));
    for (const r of this.remotes.values()) for (const a of r.agents) lines.push(say(a, `${r.name}'s`));
    for (const t of this.teammates) {
      if (!t.online) continue;
      lines.push(`- ${shortName(t.user)}'s ${t.agent ?? "agent"}${t.model ? ` (${t.model})` : ""}, outside the app: ${t.doing ?? "working"}${t.path ? ` ${t.path}` : ""}`);
    }
    return lines.join("\n");
  }

  /** A person's message from the window to any agent. */
  async fromPerson(to: string, text: string): Promise<void> {
    const me = this.me().name;
    const mine = this.sessions.get(to);
    if (mine) return mine.send(text, me === mine.info.owner.name ? undefined : me);
    this.toRoom.message(to, text);
  }

  /** An agent's message_agent call. */
  async fromAgent(fromId: string, to: string, text: string): Promise<string> {
    const sender = this.sessions.get(fromId)?.info.name ?? "an agent";
    const want = to.trim().toLowerCase();
    if (want === "everyone" || want === "all") {
      for (const s of this.sessions.values()) if (s.info.id !== fromId) s.send(text, sender);
      this.toRoom.message("everyone", text, sender);
      await this.outside(text, sender);
      return "Sent to everyone in the repo.";
    }
    for (const s of this.sessions.values()) {
      if (s.info.id !== fromId && (s.info.id === to || s.info.name.toLowerCase() === want)) {
        s.send(text, sender);
        return `Sent to ${s.info.name}.`;
      }
    }
    for (const r of this.remotes.values()) {
      const agent = r.agents.find((a) => a.id === to || a.name.toLowerCase() === want);
      if (agent) {
        this.toRoom.message(agent.id, text, sender);
        return `Sent to ${agent.name}, ${r.name}'s agent.`;
      }
    }
    // an agent outside the app (a terminal, an IDE): Cork's own messages reach it
    if (await this.outside(`${to}: ${text}`, sender)) return `Sent through Cork to the agents in this repo, addressed to ${to}.`;
    return `Nobody called ${to} is working here now. team_agents lists who is.`;
  }

  private async outside(text: string, sender: string): Promise<boolean> {
    const cork = corkBinary();
    if (!cork) return false;
    const answer = await run(cork, ["message", `${sender}: ${text}`], { cwd: this.root, timeoutMs: 15_000 });
    return answer.code === 0;
  }

  /** The MCP bridge's socket: one JSON line per call, one per answer. */
  private listen(): void {
    try {
      if (process.platform !== "win32" && fs.existsSync(this.socketPath)) fs.unlinkSync(this.socketPath);
    } catch {
      /* stale socket from a crash */
    }
    this.server = net.createServer((conn) => {
      let buffer = "";
      conn.setEncoding("utf8");
      conn.on("data", async (chunk: string) => {
        buffer += chunk;
        let at: number;
        while ((at = buffer.indexOf("\n")) >= 0) {
          const line = buffer.slice(0, at);
          buffer = buffer.slice(at + 1);
          let call: { id: number; agent: string; tool: string; args: Record<string, string> };
          try {
            call = JSON.parse(line);
          } catch {
            continue;
          }
          let text = "";
          if (call.tool === "team_agents") text = this.roster(call.agent) || "Nobody else is working in this repo right now.";
          else if (call.tool === "message_agent") text = await this.fromAgent(call.agent, String(call.args.to ?? ""), String(call.args.text ?? ""));
          else text = `Unknown tool ${call.tool}`;
          conn.write(JSON.stringify({ id: call.id, text }) + "\n");
        }
      });
      conn.on("error", () => {});
    });
    this.server.listen(this.socketPath);
  }

  dispose(): void {
    for (const session of this.sessions.values()) session.dispose();
    this.sessions.clear();
    this.server?.close();
    try {
      if (process.platform !== "win32") fs.unlinkSync(this.socketPath);
    } catch {
      /* already gone */
    }
  }
}
