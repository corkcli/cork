// An agent driven by the person's own Claude Code, headless: their Claude
// sign-in and limits, Anthropic's own sign-in flow, and Cork's hooks run by
// Claude Code itself. The app reads Claude Code's stream (every token and
// every tool call's input as it is written) and writes turns to its stdin.
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import * as path from "node:path";

import { partialStrings } from "../../shared/partial";
import type { AgentInfo } from "../../shared/types";
import { claudeHasCorkHooks, claudeHookSettings, corkBinary } from "../cork";
import { run, shellEnv, which } from "../env";
import { describeTool, EDIT_TOOLS, type Host, Session, TEAM_PROMPT } from "./session";

type Json = Record<string, any>;

export async function claudeCode(): Promise<{ path?: string; version?: string }> {
  const found = which("claude");
  if (!found) return {};
  const answer = await run(found, ["--version"], { timeoutMs: 8000 });
  return { path: found, version: answer.stdout.trim().split(" ")[0] || undefined };
}

type Block = { itemId: string; kind: "text" | "thinking" | "tool"; tool?: string; json: string; named?: boolean };

export class ClaudeCodeSession extends Session {
  private child: ChildProcessWithoutNullStreams | null = null;
  private sessionId = "";
  private buffer = "";
  private stderr = "";
  private blocks = new Map<string, Block>();
  private streamed = new Set<string>();
  private messageId = "";
  private tools = new Map<string, { tool: string; input: Json; file?: string }>();
  private busy = false;

  constructor(
    info: AgentInfo,
    host: Host,
    private bridge: { script: string; socket: string },
  ) {
    super(info, host);
  }

  private launch(): ChildProcessWithoutNullStreams | null {
    const claude = which("claude");
    if (!claude) {
      this.notice("Claude Code is not installed on this computer. Install it from claude.com/claude-code, sign in once, then start the agent again.", "error");
      this.setStatus("error");
      return null;
    }
    const args = [
      "-p",
      "--output-format",
      "stream-json",
      "--input-format",
      "stream-json",
      "--verbose",
      "--include-partial-messages",
      "--permission-mode",
      this.info.access === "full" ? "bypassPermissions" : "acceptEdits",
      "--append-system-prompt",
      TEAM_PROMPT,
      "--mcp-config",
      JSON.stringify({
        mcpServers: {
          "cork-app": {
            command: process.execPath,
            args: [this.bridge.script],
            env: { ELECTRON_RUN_AS_NODE: "1", CORK_APP_SOCKET: this.bridge.socket, CORK_APP_AGENT: this.info.id },
          },
        },
      }),
    ];
    if (this.info.model && this.info.model !== "default") args.push("--model", this.info.model);
    if (this.sessionId) args.push("--resume", this.sessionId);
    const cork = corkBinary();
    if (cork && !claudeHasCorkHooks(this.host.root)) args.push("--settings", claudeHookSettings(cork));

    // the person's own sign-in, not an API key that happens to be in the
    // environment, and none of the variables of a Claude Code session this
    // app may itself have been started from
    const env: NodeJS.ProcessEnv = { ...shellEnv(), CORK_MACHINE: "1", CORK_APP: "1" };
    for (const name of Object.keys(env)) {
      if (name === "ANTHROPIC_API_KEY" || name === "CLAUDECODE" || name.startsWith("CLAUDE_CODE_")) delete env[name];
    }
    const child = spawn(claude, args, { cwd: this.host.root, env, windowsHide: true });
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => this.read(chunk));
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", (chunk: string) => (this.stderr = (this.stderr + chunk).slice(-4000)));
    child.on("exit", (code) => {
      if (this.child !== child) return;
      this.child = null;
      if (this.busy) {
        this.busy = false;
        const said = this.stderr.trim();
        const login = /log ?in|api key|unauthor|credential/i.test(said);
        this.notice(
          login
            ? "Claude Code is not signed in. Open a terminal, run `claude`, sign in with your Claude account, then try again."
            : `Claude Code stopped${code === null ? "" : ` (exit ${code})`}${said ? `: ${said.slice(-600)}` : "."}`,
          "error",
        );
        this.setStatus("error");
      }
    });
    child.on("error", (error) => {
      this.notice(`Could not start Claude Code: ${error.message}`, "error");
      this.setStatus("error");
    });
    this.child = child;
    return child;
  }

  send(text: string, from?: string): void {
    const child = this.child ?? this.launch();
    if (!child) return;
    this.add({ kind: "user", id: this.nextId("u"), text, from, at: Date.now() });
    const roster = this.host.roster(this.info.id);
    const body = [from ? `Message from ${from}:\n${text}` : text, roster ? `\n<team>\n${roster}\n</team>` : ""].join("");
    this.busy = true;
    this.setStatus("thinking");
    child.stdin.write(JSON.stringify({ type: "user", message: { role: "user", content: [{ type: "text", text: body }] } }) + "\n");
  }

  stop(): void {
    const child = this.child;
    if (!child || !this.busy) return;
    child.stdin.write(JSON.stringify({ type: "control_request", request_id: randomUUID(), request: { subtype: "interrupt" } }) + "\n");
    // a CLI that does not take the interrupt: end it; the next prompt resumes the session
    setTimeout(() => {
      if (this.busy && this.child === child) {
        this.busy = false;
        this.child = null;
        child.kill();
        this.setStatus("idle");
        this.notice("Stopped.");
      }
    }, 3000);
  }

  dispose(): void {
    const child = this.child;
    this.child = null;
    child?.kill();
  }

  private read(chunk: string): void {
    this.buffer += chunk;
    let at: number;
    while ((at = this.buffer.indexOf("\n")) >= 0) {
      const line = this.buffer.slice(0, at).trim();
      this.buffer = this.buffer.slice(at + 1);
      if (!line) continue;
      try {
        this.handle(JSON.parse(line) as Json);
      } catch {
        /* a line that is not JSON: Claude Code's own logging */
      }
    }
  }

  private handle(msg: Json): void {
    switch (msg.type) {
      case "system":
        if (msg.subtype === "init") {
          this.sessionId = msg.session_id ?? this.sessionId;
          if (msg.model) this.setStatus(this.info.status, { model: this.info.model === "default" ? String(msg.model) : this.info.model });
        }
        return;
      case "stream_event":
        return this.streamEvent(msg.event ?? {}, Boolean(msg.parent_tool_use_id));
      case "assistant":
        return this.assistant(msg.message ?? {}, Boolean(msg.parent_tool_use_id));
      case "user":
        return this.toolResults(msg.message ?? {});
      case "result":
        this.busy = false;
        if (msg.session_id) this.sessionId = msg.session_id;
        if (msg.is_error && msg.subtype !== "success") this.notice(String(msg.result || msg.subtype || "The turn ended with an error."), "error");
        this.setStatus("idle", {
          costUsd: typeof msg.total_cost_usd === "number" ? msg.total_cost_usd : this.info.costUsd,
        });
        return;
    }
  }

  private streamEvent(event: Json, nested: boolean): void {
    switch (event.type) {
      case "message_start":
        this.messageId = event.message?.id ?? "";
        if (this.messageId) this.streamed.add(this.messageId);
        this.blocks.clear();
        if (!nested) this.setStatus("thinking");
        return;
      case "content_block_start": {
        const block = event.content_block ?? {};
        const key = `${this.messageId}:${event.index}`;
        if (block.type === "text" && !nested) {
          const id = this.nextId("t");
          this.blocks.set(key, { itemId: id, kind: "text", json: "" });
          this.add({ kind: "text", id, text: block.text ?? "", at: Date.now() });
          this.setStatus("typing");
        } else if (block.type === "thinking" && !nested) {
          const id = this.nextId("k");
          this.blocks.set(key, { itemId: id, kind: "thinking", json: "" });
          this.add({ kind: "thinking", id, text: "", at: Date.now() });
        } else if (block.type === "tool_use") {
          const id = String(block.id ?? this.nextId("x"));
          this.blocks.set(key, { itemId: id, kind: "tool", tool: block.name, json: "" });
          const shown = describeTool(this.host.root, block.name, {});
          this.tools.set(id, { tool: block.name, input: {} });
          this.add({ kind: "tool", id, tool: block.name, title: shown.title, state: "running", at: Date.now() });
          if (EDIT_TOOLS.has(block.name)) this.setStatus("typing");
        }
        return;
      }
      case "content_block_delta": {
        const block = this.blocks.get(`${this.messageId}:${event.index}`);
        if (!block) return;
        const delta = event.delta ?? {};
        if (delta.type === "text_delta" && block.kind === "text") this.append(block.itemId, delta.text ?? "");
        else if (delta.type === "thinking_delta" && block.kind === "thinking") this.append(block.itemId, delta.thinking ?? "");
        else if (delta.type === "input_json_delta" && block.kind === "tool") {
          block.json += delta.partial_json ?? "";
          this.toolInputSoFar(block);
        }
        return;
      }
      case "content_block_stop": {
        const block = this.blocks.get(`${this.messageId}:${event.index}`);
        if (block?.kind === "tool") {
          let input: Json = {};
          try {
            input = JSON.parse(block.json || "{}") as Json;
          } catch {
            input = partialStrings(block.json);
          }
          const shown = describeTool(this.host.root, block.tool ?? "", input);
          this.tools.set(block.itemId, { tool: block.tool ?? "", input, file: shown.file });
          this.patch(block.itemId, { title: shown.title, file: shown.file, detail: shown.detail });
          this.setStatus("running", shown.file ? { file: shown.file } : {});
        }
        return;
      }
    }
  }

  /** An edit as it is written: where it goes and the new text so far. */
  private toolInputSoFar(block: Block): void {
    const tool = block.tool ?? "";
    if (!EDIT_TOOLS.has(tool)) return;
    const input = partialStrings(block.json);
    // the path is whole once the model has gone on to the next field
    if (input.old_string === undefined && input.new_string === undefined && input.content === undefined) return;
    const file = input.file_path ? path.relative(this.host.root, path.resolve(this.host.root, input.file_path)).split(path.sep).join("/") : "";
    if (!file) return;
    const whole = tool === "Write";
    if (!block.named) {
      block.named = true;
      this.patch(block.itemId, { title: describeTool(this.host.root, tool, { file_path: input.file_path }).title, file });
    }
    const text = whole ? (input.content ?? "") : (input.new_string ?? "");
    this.typing({ file, anchor: whole ? undefined : input.old_string, text, whole });
  }

  /** A whole message, for a CLI that did not stream this one in parts. */
  private assistant(message: Json, nested: boolean): void {
    if (message.id && this.streamed.has(message.id)) return;
    for (const block of (message.content ?? []) as Json[]) {
      if (block.type === "text" && !nested && block.text) this.add({ kind: "text", id: this.nextId("t"), text: block.text, at: Date.now() });
      if (block.type === "tool_use") {
        const shown = describeTool(this.host.root, block.name, block.input ?? {});
        this.tools.set(block.id, { tool: block.name, input: block.input ?? {}, file: shown.file });
        this.add({ kind: "tool", id: block.id, tool: block.name, title: shown.title, file: shown.file, detail: shown.detail, state: "running", at: Date.now() });
      }
    }
  }

  private toolResults(message: Json): void {
    const content = Array.isArray(message.content) ? (message.content as Json[]) : [];
    for (const part of content) {
      if (part.type !== "tool_result") continue;
      const id = String(part.tool_use_id ?? "");
      const call = this.tools.get(id);
      if (!call) continue;
      const text = Array.isArray(part.content)
        ? (part.content as Json[]).map((c) => (typeof c.text === "string" ? c.text : "")).join("\n")
        : String(part.content ?? "");
      const blocked = Boolean(part.is_error) && /hook|cork|blocked|teammate|collision/i.test(text);
      this.patch(id, { state: blocked ? "blocked" : part.is_error ? "error" : "done", result: text.slice(0, 4000) });
      if (!part.is_error && EDIT_TOOLS.has(call.tool) && call.file) {
        const whole = call.tool === "Write";
        const newText = whole ? String(call.input.content ?? "") : String(call.input.new_string ?? (call.input.edits?.[0]?.new_string ?? ""));
        const oldText = whole ? "" : String(call.input.old_string ?? (call.input.edits?.[0]?.old_string ?? ""));
        this.landed(id, call.file, newText, oldText, whole);
      }
      this.tools.delete(id);
    }
    if (this.busy) this.setStatus("thinking");
  }
}
