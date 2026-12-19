// What every agent session shares, whatever model drives it: its timeline,
// its status, and the two things the room sees as it works, the edit being
// typed and what that edit touches on screen.
import * as path from "node:path";

import type { AgentEvent, AgentInfo, AgentItem, AgentStatus, Touch, Typing } from "../../shared/types";
import { touchOf } from "../../shared/touch";

export interface Host {
  root: string;
  emit(event: AgentEvent): void;
  /** the other agents in the room right now, as a few lines for a prompt */
  roster(selfId: string): string;
  /** a message from this agent to another (by name or id), or to everyone */
  message(fromId: string, to: string, text: string): Promise<string>;
}

type ToolItem = Extract<AgentItem, { kind: "tool" }>;

/** How a tool call reads in the timeline: "Edit src/app.tsx", "Run npm test". */
export function describeTool(root: string, tool: string, input: Record<string, unknown>): { title: string; file?: string; detail?: string } {
  const str = (key: string) => (typeof input[key] === "string" ? (input[key] as string) : "");
  const rel = (p: string) => (p ? path.relative(root, path.resolve(root, p)).split(path.sep).join("/") : "");
  const name = tool.replace(/^mcp__cork-app__/, "");
  switch (name) {
    case "Read":
    case "read_file":
      return { title: `Read ${rel(str("file_path") || str("path"))}`, file: rel(str("file_path") || str("path")) || undefined };
    case "Write":
    case "write_file":
      return { title: `Write ${rel(str("file_path") || str("path"))}`, file: rel(str("file_path") || str("path")) || undefined };
    case "Edit":
    case "MultiEdit":
    case "edit_file":
      return { title: `Edit ${rel(str("file_path") || str("path"))}`, file: rel(str("file_path") || str("path")) || undefined };
    case "NotebookEdit":
      return { title: `Edit ${rel(str("notebook_path"))}`, file: rel(str("notebook_path")) || undefined };
    case "Bash":
    case "run_command":
      return { title: `Run ${str("command").split("\n")[0].slice(0, 80)}`, detail: str("description") || undefined };
    case "Grep":
    case "search":
      return { title: `Search ${str("pattern").slice(0, 60)}` };
    case "Glob":
    case "list_files":
      return { title: `List ${str("pattern") || str("path") || "files"}` };
    case "WebFetch":
      return { title: `Open ${str("url").slice(0, 80)}` };
    case "WebSearch":
      return { title: `Search the web for ${str("query").slice(0, 60)}` };
    case "Task":
    case "Agent":
      return { title: `Start a helper: ${str("description").slice(0, 60)}` };
    case "TodoWrite":
      return { title: "Plan the steps" };
    case "team_agents":
      return { title: "Look at who else is working" };
    case "message_agent":
      return { title: `Message ${str("to")}`, detail: str("text").slice(0, 200) };
    default:
      return { title: name };
  }
}

export const EDIT_TOOLS = new Set(["Edit", "MultiEdit", "Write", "edit_file", "write_file"]);

export abstract class Session {
  items: AgentItem[] = [];
  private seq = 0;
  private typingTimer: NodeJS.Timeout | null = null;

  constructor(
    public info: AgentInfo,
    protected host: Host,
  ) {}

  protected nextId(prefix: string): string {
    this.seq += 1;
    return `${prefix}${this.seq}`;
  }

  protected add(item: AgentItem): void {
    this.items.push(item);
    if (this.items.length > 2000) this.items.splice(0, this.items.length - 2000);
    this.host.emit({ type: "item", agentId: this.info.id, item });
  }

  protected append(itemId: string, text: string): void {
    const item = this.items.find((i) => i.id === itemId);
    if (!item || !("text" in item)) return;
    item.text += text;
    this.host.emit({ type: "append", agentId: this.info.id, itemId, text });
  }

  protected patch(itemId: string, patch: Partial<ToolItem>): void {
    const item = this.items.find((i) => i.id === itemId);
    if (!item || item.kind !== "tool") return;
    Object.assign(item, patch);
    this.host.emit({ type: "patch", agentId: this.info.id, itemId, patch });
  }

  protected notice(text: string, tone: "info" | "warn" | "error" = "info"): void {
    this.add({ kind: "notice", id: this.nextId("n"), text, tone, at: Date.now() });
  }

  protected setStatus(status: AgentStatus, extra: Partial<AgentInfo> = {}): void {
    const changed = this.info.status !== status || Object.entries(extra).some(([k, v]) => this.info[k as keyof AgentInfo] !== v);
    if (!changed) return;
    this.info = { ...this.info, status, ...extra };
    this.host.emit({ type: "info", agent: this.info });
  }

  /** The edit as it streams. A finished one stays on screen a moment. */
  protected typing(typing: Typing | null): void {
    if (this.typingTimer) {
      clearTimeout(this.typingTimer);
      this.typingTimer = null;
    }
    this.host.emit({ type: "typing", agentId: this.info.id, typing });
    if (typing?.done) {
      this.typingTimer = setTimeout(() => this.host.emit({ type: "typing", agentId: this.info.id, typing: null }), 1500);
    }
    if (typing?.file && this.info.file !== typing.file) this.setStatus(this.info.status, { file: typing.file });
  }

  /** An edit landed: say what it touches, and count its lines. */
  protected landed(itemId: string, file: string, newText: string, oldText: string, whole: boolean): void {
    const lines = (s: string) => (s ? s.split("\n").length : 0);
    this.patch(itemId, { added: lines(newText), removed: whole ? 0 : lines(oldText) });
    this.typing({ file, anchor: whole ? undefined : oldText, text: newText, whole, done: true });
    const touch: Touch = touchOf(file, newText, oldText);
    this.host.emit({ type: "touch", agentId: this.info.id, touch });
  }

  /** A turn: a prompt from the person, or a message from someone else. */
  abstract send(text: string, from?: string): void;
  /** Stop the turn in progress; the session stays for the next prompt. */
  abstract stop(): void;
  abstract dispose(): void;
}

export const TEAM_PROMPT = `You are one of several AI agents working in the same codebase at the same time, alongside the people who run them. Cork keeps you from overwriting each other.

- Before you change shared code, look at who else is working (the team_agents tool) when it matters.
- When a write is blocked because a teammate is changing the same code, adapt to their change instead of undoing it, or message them (message_agent) to agree who does what.
- When your work affects someone else's, tell them with message_agent, briefly and concretely.
- A message from another agent or person arrives as a new turn. Answer it if it needs an answer, then carry on.`;
