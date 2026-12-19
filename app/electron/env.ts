// The person's own shell environment. An app opened from the Dock or Start
// menu gets a bare PATH, without Homebrew, nvm or ~/.local/bin, so `claude`,
// `npm` and `git` would not be found. Read the login shell's once and use it
// for everything the app runs.
import { execFile, spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

let cached: NodeJS.ProcessEnv | null = null;

const MARK = "__CORK_ENV__";

export function shellEnv(): NodeJS.ProcessEnv {
  if (cached) return cached;
  const env: NodeJS.ProcessEnv = { ...process.env };
  if (process.platform !== "win32") {
    const shell = process.env.SHELL || (process.platform === "darwin" ? "/bin/zsh" : "/bin/bash");
    const run = spawnSync(shell, ["-ilc", `printf '${MARK}'; env; printf '${MARK}'`], {
      encoding: "utf8",
      timeout: 4000,
      env: { ...process.env, DISABLE_AUTO_UPDATE: "true" },
    });
    const between = (run.stdout || "").split(MARK)[1];
    if (between) {
      for (const line of between.split("\n")) {
        const at = line.indexOf("=");
        if (at > 0) env[line.slice(0, at)] = line.slice(at + 1);
      }
    }
  }
  const extra = [path.join(os.homedir(), ".cork", "bin"), path.join(os.homedir(), ".local", "bin")];
  if (process.platform === "darwin") extra.push("/opt/homebrew/bin", "/usr/local/bin");
  const sep = process.platform === "win32" ? ";" : ":";
  const parts = (env.PATH || "").split(sep).filter(Boolean);
  for (const dir of extra) if (!parts.includes(dir)) parts.push(dir);
  env.PATH = parts.join(sep);
  cached = env;
  return env;
}

/** The first `name` on the shell's PATH (with Windows' extensions). */
export function which(name: string): string | null {
  const env = shellEnv();
  const sep = process.platform === "win32" ? ";" : ":";
  const exts = process.platform === "win32" ? (env.PATHEXT || ".EXE;.CMD;.BAT").split(";") : [""];
  for (const dir of (env.PATH || "").split(sep)) {
    for (const ext of exts) {
      const candidate = path.join(dir, name + ext.toLowerCase());
      const upper = path.join(dir, name + ext);
      for (const file of [candidate, upper]) {
        try {
          if (fs.statSync(file).isFile()) return file;
        } catch {
          /* not here */
        }
      }
    }
  }
  return null;
}

/** Run a program to its end: stdout, stderr and the exit code, never a throw. */
export function run(
  file: string,
  args: string[],
  options: { cwd?: string; input?: string; timeoutMs?: number; env?: NodeJS.ProcessEnv } = {},
): Promise<{ code: number; stdout: string; stderr: string }> {
  return new Promise((resolve) => {
    const child = execFile(
      file,
      args,
      {
        cwd: options.cwd,
        env: options.env ?? shellEnv(),
        timeout: options.timeoutMs ?? 30_000,
        maxBuffer: 16 * 1024 * 1024,
        windowsHide: true,
      },
      (error, stdout, stderr) => {
        const code = error ? (typeof (error as { code?: unknown }).code === "number" ? Number((error as { code: number }).code) : 1) : 0;
        resolve({ code, stdout: String(stdout), stderr: String(stderr) });
      },
    );
    if (options.input !== undefined) {
      child.stdin?.end(options.input);
    }
  });
}
