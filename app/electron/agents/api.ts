// An agent on an API key: OpenAI, OpenRouter or Gemini, all spoken to
// through the OpenAI-compatible chat completions endpoint each offers, with
// the app running the tool loop and Cork's protocol (tools.ts). It writes a
// Claude Code-shaped transcript, so Cork attributes its model and time the
// way it does for any other agent.
import { randomUUID } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";

import { app } from "electron";

import { partialStrings } from "../../shared/partial";
import type { AgentInfo, ProviderId } from "../../shared/types";
import { hook } from "../cork";
import { key } from "../settings";
import { describeTool, EDIT_TOOLS, type Host, Session, TEAM_PROMPT } from "./session";
import { runTool, TOOL_DEFS } from "./tools";

type ApiProvider = Exclude<ProviderId, "claude-code">;

const ENDPOINTS: Record<ApiProvider, { base: string; headers?: Record<string, string>; usage: boolean }> = {
  // OPENAI_BASE_URL, as OpenAI's own SDKs read it: a proxy, a gateway, a local server
  openai: { base: (process.env.OPENAI_BASE_URL || "https://api.openai.com/v1").replace(/\/+$/, ""), usage: true },
  openrouter: { base: "https://openrouter.ai/api/v1", headers: { "HTTP-Referer": "https://corkcli.com", "X-Title": "Cork" }, usage: true },
  gemini: { base: "https://generativelanguage.googleapis.com/v1beta/openai", usage: false },
};

/** The models a key can use, newest names first where the provider says. */
export async function listModels(provider: ApiProvider): Promise<string[]> {
  const secret = key(provider);
  if (!secret) return [];
  const endpoint = ENDPOINTS[provider];
  const response = await fetch(`${endpoint.base}/models`, {
    headers: { Authorization: `Bearer ${secret}`, ...(endpoint.headers ?? {}) },
    signal: AbortSignal.timeout(10_000),
  });
  if (!response.ok) throw new Error(`${provider} answered ${response.status}`);
  const body = (await response.json()) as { data?: Array<{ id: string; created?: number }> };
  const ids = (body.data ?? [])
    .sort((a, b) => (b.created ?? 0) - (a.created ?? 0))
    .map((m) => m.id.replace(/^models\//, ""));
  // OpenAI's own list mixes in audio, image and embedding models; another
  // endpoint behind OPENAI_BASE_URL names its models its own way
  if (provider === "openai" && endpoint.base === "https://api.openai.com/v1")
    return ids.filter((id) => /^(gpt|o\d|chatgpt)/.test(id) && !/audio|realtime|tts|transcribe|image|search/.test(id));
  if (provider === "gemini") return ids.filter((id) => /gemini/.test(id) && !/embedding|image|tts|audio/.test(id));
  return ids;
}

type Message = Record<string, any>;
type Call = { id: string; name: string; args: string; itemId: string; named?: boolean };

export class ApiSession extends Session {
  private messages: Message[] = [];
  private queue: Array<{ text: string; from?: string }> = [];
  private running = false;
  private abort: AbortController | null = null;
  private sessionId = randomUUID();
  private transcript: string;
  private started = false;

  constructor(info: AgentInfo, host: Host) {
    super(info, host);
    const dir = path.join(app.getPath("userData"), "transcripts");
    fs.mkdirSync(dir, { recursive: true });
    this.transcript = path.join(dir, `${this.sessionId}.jsonl`);
    this.messages.push({ role: "system", content: this.systemPrompt() });
  }

  private systemPrompt(): string {
    const notes: string[] = [];
    for (const name of ["AGENTS.md", "CLAUDE.md"]) {
      try {
        notes.push(`# ${name}\n${fs.readFileSync(path.join(this.host.root, name), "utf8").slice(0, 20_000)}`);
      } catch {
        /* not in this repo */
      }
    }
    return [
      `You are ${this.info.name}, a coding agent working in the repo at ${this.host.root}. Use the tools to read and change files; paths are relative to the repo root. Keep changes small and focused, and say briefly what you did when you finish.`,
      TEAM_PROMPT,
      notes.join("\n\n"),
    ]
      .filter(Boolean)
      .join("\n\n");
  }

  private hookBase() {
    return { session_id: this.sessionId, transcript_path: this.transcript, cwd: this.host.root, permission_mode: this.info.access === "full" ? "bypassPermissions" : "acceptEdits" };
  }

  private log(entry: Message): void {
    fs.appendFile(this.transcript, JSON.stringify({ ...entry, sessionId: this.sessionId, cwd: this.host.root, timestamp: new Date().toISOString() }) + "\n", () => {});
  }

  send(text: string, from?: string): void {
    this.queue.push({ text, from });
    if (!this.running) void this.loop();
  }

  stop(): void {
    this.queue = [];
    this.abort?.abort();
  }

  dispose(): void {
    this.stop();
    void hook("report", { ...this.hookBase(), hook_event_name: "SessionEnd", reason: "other" });
  }

  private async loop(): Promise<void> {
    this.running = true;
    if (!this.started) {
      this.started = true;
      await hook("report", { ...this.hookBase(), hook_event_name: "SessionStart", source: "startup", model: this.info.model });
    }
    while (this.queue.length) {
      const { text, from } = this.queue.shift()!;
      this.add({ kind: "user", id: this.nextId("u"), text, from, at: Date.now() });
      const prompt = from ? `Message from ${from}:\n${text}` : text;
      this.log({ type: "user", message: { role: "user", content: prompt } });
      const brief = await hook("report", { ...this.hookBase(), hook_event_name: "UserPromptSubmit", prompt });
      const roster = this.host.roster(this.info.id);
      this.messages.push({
        role: "user",
        content: [prompt, brief.context ? `<cork>\n${brief.context}\n</cork>` : "", roster ? `<team>\n${roster}\n</team>` : ""].filter(Boolean).join("\n\n"),
      });
      try {
        await this.turn();
      } catch (error) {
        if ((error as Error).name === "AbortError") this.notice("Stopped.");
        else {
          this.notice(error instanceof Error ? error.message : String(error), "error");
          this.setStatus("error");
        }
      }
      await hook("report", { ...this.hookBase(), hook_event_name: "Stop", stop_hook_active: false });
    }
    this.running = false;
    if (this.info.status !== "error") this.setStatus("idle", { file: undefined });
  }

  private async turn(): Promise<void> {
    for (let step = 0; step < 80; step += 1) {
      this.setStatus("thinking");
      const { content, calls } = await this.complete();
      this.messages.push({
        role: "assistant",
        content: content || null,
        ...(calls.length ? { tool_calls: calls.map((c) => ({ id: c.id, type: "function", function: { name: c.name, arguments: c.args || "{}" } })) } : {}),
      });
      if (!calls.length) return;
      for (const call of calls) {
        let args: Record<string, any> = {};
        try {
          args = JSON.parse(call.args || "{}");
        } catch {
          args = partialStrings(call.args);
        }
        const shown = describeTool(this.host.root, call.name, args);
        this.patch(call.itemId, { title: shown.title, file: shown.file, detail: shown.detail });
        this.setStatus("running", shown.file ? { file: shown.file } : {});
        const outcome = await runTool(
          {
            root: this.host.root,
            access: this.info.access,
            sessionId: this.sessionId,
            transcript: this.transcript,
            team: () => this.host.roster(this.info.id),
            message: (to, text) => this.host.message(this.info.id, to, text),
          },
          call.name,
          args,
        );
        this.patch(call.itemId, { state: outcome.state, result: outcome.output.slice(0, 4000) });
        if (outcome.edit) this.landed(call.itemId, outcome.edit.file, outcome.edit.newText, outcome.edit.oldText, outcome.edit.whole);
        else if (EDIT_TOOLS.has(call.name)) this.typing(null);
        this.messages.push({ role: "tool", tool_call_id: call.id, content: outcome.output });
      }
      // a message that came in while the tools ran joins this turn
      while (this.queue.length && this.queue[0].from) {
        const { text, from } = this.queue.shift()!;
        this.add({ kind: "user", id: this.nextId("u"), text, from, at: Date.now() });
        this.messages.push({ role: "user", content: `Message from ${from}:\n${text}` });
      }
    }
    this.notice("Stopped after 80 steps. Send another message to keep going.", "warn");
  }

  /** One streamed completion: text as it comes, tool calls as they are written. */
  private async complete(): Promise<{ content: string; calls: Call[] }> {
    const provider = this.info.provider as ApiProvider;
    const endpoint = ENDPOINTS[provider];
    const secret = key(provider);
    if (!secret) throw new Error(`Add your ${provider} key in Settings first.`);
    this.abort = new AbortController();
    const response = await fetch(`${endpoint.base}/chat/completions`, {
      method: "POST",
      signal: this.abort.signal,
      headers: { "Content-Type": "application/json", Authorization: `Bearer ${secret}`, ...(endpoint.headers ?? {}) },
      body: JSON.stringify({
        model: this.info.model,
        messages: this.messages,
        tools: TOOL_DEFS,
        stream: true,
        ...(endpoint.usage ? { stream_options: { include_usage: true } } : {}),
      }),
    });
    if (!response.ok || !response.body) {
      const said = await response.text().catch(() => "");
      let reason = said.slice(0, 600);
      try {
        const parsed = JSON.parse(said);
        reason = parsed.error?.message ?? parsed[0]?.error?.message ?? reason;
      } catch {
        /* plain text */
      }
      throw new Error(`${this.info.model} (${provider}) answered ${response.status}: ${reason}`);
    }

    let content = "";
    let textId = "";
    let thinkingId = "";
    const calls: Call[] = [];
    let usage: Record<string, number> | null = null;
    const decoder = new TextDecoder();
    let buffer = "";
    const reader = response.body.getReader();
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      let at: number;
      while ((at = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0, at).trim();
        buffer = buffer.slice(at + 1);
        if (!line.startsWith("data:")) continue;
        const data = line.slice(5).trim();
        if (data === "[DONE]") continue;
        let chunk: any;
        try {
          chunk = JSON.parse(data);
        } catch {
          continue;
        }
        if (chunk.usage) usage = chunk.usage;
        const delta = chunk.choices?.[0]?.delta;
        if (!delta) continue;
        const reasoning = delta.reasoning ?? delta.reasoning_content;
        if (typeof reasoning === "string" && reasoning) {
          if (!thinkingId) {
            thinkingId = this.nextId("k");
            this.add({ kind: "thinking", id: thinkingId, text: "", at: Date.now() });
          }
          this.append(thinkingId, reasoning);
        }
        if (typeof delta.content === "string" && delta.content) {
          if (!textId) {
            textId = this.nextId("t");
            this.add({ kind: "text", id: textId, text: "", at: Date.now() });
            this.setStatus("typing");
          }
          content += delta.content;
          this.append(textId, delta.content);
        }
        for (const [position, part] of ((delta.tool_calls ?? []) as any[]).entries()) {
          const index = typeof part.index === "number" ? part.index : position;
          let call = calls[index];
          if (!call) {
            const name = part.function?.name ?? "";
            call = { id: part.id || `call_${randomUUID().slice(0, 8)}`, name, args: "", itemId: this.nextId("x") };
            calls[index] = call;
            this.add({ kind: "tool", id: call.itemId, tool: name, title: describeTool(this.host.root, name, {}).title, state: "running", at: Date.now() });
          }
          if (part.function?.name && !call.name) call.name = part.function.name;
          if (part.function?.arguments) {
            call.args += part.function.arguments;
            this.editSoFar(call);
          }
        }
      }
    }
    this.abort = null;
    const tokens = usage ? (usage.prompt_tokens ?? 0) + (usage.completion_tokens ?? 0) : 0;
    this.log({
      type: "assistant",
      message: {
        id: `msg_${randomUUID()}`,
        model: this.info.model,
        role: "assistant",
        content: content ? [{ type: "text", text: content }] : [],
        usage: usage ? { input_tokens: usage.prompt_tokens ?? 0, output_tokens: usage.completion_tokens ?? 0 } : {},
      },
    });
    if (tokens) this.setStatus(this.info.status, { tokens: (this.info.tokens ?? 0) + tokens });
    return { content, calls: calls.filter(Boolean) };
  }

  private editSoFar(call: Call): void {
    if (call.name !== "edit_file" && call.name !== "write_file") return;
    const input = partialStrings(call.args);
    // the path is whole once the model has gone on to the next field
    if (!input.path || (input.old_string === undefined && input.new_string === undefined && input.content === undefined)) return;
    const file = path.relative(this.host.root, path.resolve(this.host.root, input.path)).split(path.sep).join("/");
    const whole = call.name === "write_file";
    if (!call.named) {
      // the row says which file as soon as the model has named it
      call.named = true;
      this.patch(call.itemId, { title: describeTool(this.host.root, call.name, { path: input.path }).title, file });
    }
    this.setStatus("typing", { file });
    this.typing({ file, anchor: whole ? undefined : input.old_string, text: (whole ? input.content : input.new_string) ?? "", whole });
  }
}
