// The room, as MCP tools for a Claude Code agent the app started: Claude
// Code runs this over stdio (`--mcp-config`), and each tool call goes to the
// app over a local socket, where the agent manager answers it. Run by
// Electron's own binary as plain Node (ELECTRON_RUN_AS_NODE).
import * as net from "node:net";

const SOCKET = process.env.CORK_APP_SOCKET ?? "";
const AGENT = process.env.CORK_APP_AGENT ?? "";

const TOOLS = [
  {
    name: "team_agents",
    description: "Who else is working in this repo right now: the people, their agents (in the Cork app or anywhere Cork runs), and what each is doing.",
    inputSchema: { type: "object", properties: {} },
  },
  {
    name: "message_agent",
    description: "Send a message to another agent by name, or to 'everyone'. It arrives in their session as a new turn; use it to agree who does what or to hand work over.",
    inputSchema: {
      type: "object",
      properties: { to: { type: "string", description: "An agent's name, or 'everyone'" }, text: { type: "string" } },
      required: ["to", "text"],
    },
  },
];

let app: net.Socket | null = null;
let appBuffer = "";
let nextCall = 1;
const waiting = new Map<number, (text: string) => void>();

function connect(): net.Socket {
  if (app && !app.destroyed) return app;
  const socket = net.createConnection(SOCKET);
  socket.setEncoding("utf8");
  socket.on("data", (chunk: string) => {
    appBuffer += chunk;
    let at: number;
    while ((at = appBuffer.indexOf("\n")) >= 0) {
      const line = appBuffer.slice(0, at);
      appBuffer = appBuffer.slice(at + 1);
      try {
        const answer = JSON.parse(line) as { id: number; text: string };
        waiting.get(answer.id)?.(answer.text);
        waiting.delete(answer.id);
      } catch {
        /* not ours */
      }
    }
  });
  socket.on("error", () => {
    for (const resolve of waiting.values()) resolve("The Cork app is not reachable right now.");
    waiting.clear();
    app = null;
  });
  app = socket;
  return socket;
}

function ask(tool: string, args: Record<string, unknown>): Promise<string> {
  return new Promise((resolve) => {
    const id = nextCall++;
    waiting.set(id, resolve);
    connect().write(JSON.stringify({ id, agent: AGENT, tool, args }) + "\n");
    setTimeout(() => {
      if (waiting.delete(id)) resolve("The Cork app did not answer in time.");
    }, 30_000);
  });
}

function reply(id: unknown, result: unknown): void {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\n");
}

function fail(id: unknown, code: number, message: string): void {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, error: { code, message } }) + "\n");
}

async function handle(message: { id?: unknown; method?: string; params?: Record<string, any> }): Promise<void> {
  const { id, method, params } = message;
  if (id === undefined) return; // a notification
  switch (method) {
    case "initialize":
      return reply(id, {
        protocolVersion: params?.protocolVersion ?? "2025-06-18",
        capabilities: { tools: {} },
        serverInfo: { name: "cork-app", version: "0.1.0" },
      });
    case "ping":
      return reply(id, {});
    case "tools/list":
      return reply(id, { tools: TOOLS });
    case "tools/call": {
      const text = await ask(String(params?.name ?? ""), (params?.arguments ?? {}) as Record<string, unknown>);
      return reply(id, { content: [{ type: "text", text }] });
    }
    default:
      return fail(id, -32601, `Method not found: ${method}`);
  }
}

let input = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk: string) => {
  input += chunk;
  let at: number;
  while ((at = input.indexOf("\n")) >= 0) {
    const line = input.slice(0, at).trim();
    input = input.slice(at + 1);
    if (!line) continue;
    try {
      void handle(JSON.parse(line));
    } catch {
      /* not JSON-RPC */
    }
  }
});
process.stdin.on("end", () => process.exit(0));
