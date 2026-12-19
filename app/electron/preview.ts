// Launching the app being built: find its dev command (package.json scripts,
// at the root or a folder or two down), install its packages the first time,
// run it, and watch its output for the address it serves on.
import { type ChildProcess, spawn } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";

import type { PreviewState, PreviewTarget } from "../shared/types";
import { shellEnv } from "./env";

const SCRIPTS = ["dev", "start", "serve", "preview"];

function manager(dir: string, root: string): string {
  for (const at of [dir, root]) {
    if (fs.existsSync(path.join(at, "pnpm-lock.yaml"))) return "pnpm";
    if (fs.existsSync(path.join(at, "yarn.lock"))) return "yarn";
    if (fs.existsSync(path.join(at, "bun.lockb")) || fs.existsSync(path.join(at, "bun.lock"))) return "bun";
  }
  return "npm";
}

export function targets(root: string): PreviewTarget[] {
  const found: PreviewTarget[] = [];
  const look = (rel: string, depth: number) => {
    const dir = path.join(root, rel);
    const pkg = path.join(dir, "package.json");
    if (fs.existsSync(pkg)) {
      try {
        const scripts = (JSON.parse(fs.readFileSync(pkg, "utf8")) as { scripts?: Record<string, string> }).scripts ?? {};
        const script = SCRIPTS.find((name) => scripts[name]);
        if (script) {
          const pm = manager(dir, root);
          found.push({ dir: rel || ".", command: `${pm} run ${script}`, label: rel || path.basename(root) });
        }
      } catch {
        /* a package.json that does not parse: skip it */
      }
    }
    if (depth === 0) return;
    let entries: fs.Dirent[] = [];
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      if (!entry.isDirectory() || entry.name.startsWith(".") || entry.name === "node_modules") continue;
      look(rel ? `${rel}/${entry.name}` : entry.name, depth - 1);
    }
  };
  look("", 2);
  return found;
}

const ADDRESS = /https?:\/\/(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\]):(\d{2,5})(\/[^\s'"]*)?/;
// eslint-disable-next-line no-control-regex
const ANSI = /\x1b\[[0-9;?]*[A-Za-z]/g;

export class Preview {
  private child: ChildProcess | null = null;
  private current: PreviewState;

  constructor(
    private root: string,
    private emit: (state: PreviewState) => void,
  ) {
    this.current = { state: "idle", targets: targets(root) };
  }

  state(): PreviewState {
    if (this.current.state === "idle") this.current = { state: "idle", targets: targets(this.root) };
    return this.current;
  }

  private set(state: PreviewState): void {
    this.current = state;
    this.emit(state);
  }

  async start(target?: PreviewTarget): Promise<void> {
    this.stop();
    const pick = target ?? targets(this.root)[0];
    if (!pick) {
      this.set({ state: "idle", targets: [] });
      return;
    }
    const cwd = path.join(this.root, pick.dir);
    let log = "";
    const append = (text: string) => {
      log = (log + text.replace(ANSI, "")).slice(-20_000);
    };
    this.set({ state: "starting", target: pick, log });
    const needsInstall = !fs.existsSync(path.join(cwd, "node_modules")) && !fs.existsSync(path.join(this.root, "node_modules"));
    const command = needsInstall ? `${pick.command.split(" ")[0]} install && ${pick.command}` : pick.command;
    const env = { ...shellEnv(), BROWSER: "none", FORCE_COLOR: "0", NO_COLOR: "1" };
    const child = spawn(command, { cwd, env, shell: true, detached: process.platform !== "win32", windowsHide: true });
    this.child = child;
    let url = "";
    const onData = (chunk: Buffer) => {
      append(chunk.toString("utf8"));
      if (!url) {
        const match = log.match(ADDRESS);
        if (match) {
          url = `http://localhost:${match[1]}${match[2] ?? "/"}`;
          this.set({ state: "running", target: pick, url, log });
          return;
        }
      }
      if (url) this.current = { state: "running", target: pick, url, log };
      else this.set({ state: "starting", target: pick, log });
    };
    child.stdout?.on("data", onData);
    child.stderr?.on("data", onData);
    child.on("exit", (code) => {
      if (this.child !== child) return;
      this.child = null;
      append(`\n[exited${code === null ? "" : ` with ${code}`}]\n`);
      this.set({ state: "failed", target: pick, log });
    });
  }

  stop(): void {
    const child = this.child;
    this.child = null;
    if (child?.pid) {
      try {
        if (process.platform === "win32") spawn("taskkill", ["/pid", String(child.pid), "/T", "/F"], { windowsHide: true });
        else process.kill(-child.pid, "SIGTERM");
      } catch {
        child.kill();
      }
    }
    this.current = { state: "idle", targets: targets(this.root) };
    this.emit(this.current);
  }
}
