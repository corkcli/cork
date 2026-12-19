// The repo open in this window: its files (git's list, so ignored files stay
// out), reads and writes kept inside the repo, and changes on disk, which is
// how an agent's edit reaches the editor and the preview.
import * as fs from "node:fs";
import * as path from "node:path";

import type { FileEntry, RepoInfo } from "../shared/types";
import { run } from "./env";

const SKIP = new Set(["node_modules", ".git", "dist", "build", "target", ".next", "out", ".turbo", ".cache", "release", "dist-electron"]);

/** `github.com/owner/name` from a remote URL, as the hooks name a repo. */
export function repoIdOf(url: string): string {
  return url
    .trim()
    .replace(/^[a-z+]+:\/\//, "")
    .replace(/^[^@/]+@/, "")
    .replace(/^([^/:]+):/, "$1/")
    .replace(/\.git$/, "")
    .replace(/\/+$/, "");
}

export async function describe(dir: string): Promise<RepoInfo | null> {
  if (!fs.existsSync(dir) || !fs.statSync(dir).isDirectory()) return null;
  const top = await run("git", ["-C", dir, "rev-parse", "--show-toplevel"], { timeoutMs: 5000 });
  const root = top.code === 0 ? top.stdout.trim() : dir;
  const origin = await run("git", ["-C", root, "remote", "get-url", "origin"], { timeoutMs: 5000 });
  const branch = await run("git", ["-C", root, "branch", "--show-current"], { timeoutMs: 5000 });
  return {
    root,
    name: path.basename(root),
    repoId: origin.code === 0 ? repoIdOf(origin.stdout) : "",
    branch: branch.stdout.trim() || "",
  };
}

/** Inside the repo or nothing: an agent's or a peer's path never leaves it. */
export function resolveInside(root: string, rel: string): string {
  const full = path.resolve(root, rel);
  const back = path.relative(root, full);
  if (back.startsWith("..") || path.isAbsolute(back)) throw new Error(`${rel} is outside the repo`);
  return full;
}

export function relative(root: string, file: string): string {
  return path.relative(root, path.resolve(root, file)).split(path.sep).join("/");
}

function walk(root: string, dir: string, out: FileEntry[], limit: number): void {
  if (out.length >= limit) return;
  let names: fs.Dirent[];
  try {
    names = fs.readdirSync(path.join(root, dir), { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of names) {
    if (out.length >= limit) return;
    if (SKIP.has(entry.name) || entry.name.startsWith(".DS_")) continue;
    const rel = dir ? `${dir}/${entry.name}` : entry.name;
    if (entry.isDirectory()) walk(root, rel, out, limit);
    else out.push({ path: rel, dir: false });
  }
}

/** Every file: git's tracked and untracked-but-not-ignored, else a walk. */
export async function listFiles(root: string, limit = 50_000): Promise<FileEntry[]> {
  const git = await run("git", ["-C", root, "ls-files", "-z", "--cached", "--others", "--exclude-standard"], { timeoutMs: 15_000 });
  if (git.code === 0) {
    const seen = new Set<string>();
    const out: FileEntry[] = [];
    for (const rel of git.stdout.split("\0")) {
      if (!rel || seen.has(rel)) continue;
      seen.add(rel);
      if (fs.existsSync(path.join(root, rel))) out.push({ path: rel, dir: false });
      if (out.length >= limit) break;
    }
    return out.sort((a, b) => a.path.localeCompare(b.path));
  }
  const out: FileEntry[] = [];
  walk(root, "", out, limit);
  return out.sort((a, b) => a.path.localeCompare(b.path));
}

export function readText(root: string, rel: string): string {
  const full = resolveInside(root, rel);
  const stat = fs.statSync(full);
  if (stat.size > 5 * 1024 * 1024) throw new Error(`${rel} is ${Math.round(stat.size / 1024 / 1024)} MB, too big to open`);
  return fs.readFileSync(full, "utf8");
}

export function writeText(root: string, rel: string, text: string): void {
  const full = resolveInside(root, rel);
  fs.mkdirSync(path.dirname(full), { recursive: true });
  fs.writeFileSync(full, text);
}

/** Changed paths on disk, a burst at a time. */
export function watch(root: string, onChange: (paths: string[]) => void): () => void {
  let pending = new Set<string>();
  let timer: NodeJS.Timeout | null = null;
  let watcher: fs.FSWatcher | null = null;
  try {
    watcher = fs.watch(root, { recursive: true }, (_event, name) => {
      if (!name) return;
      const rel = String(name).split(path.sep).join("/");
      if (rel.split("/").some((part) => SKIP.has(part))) return;
      pending.add(rel);
      if (!timer)
        timer = setTimeout(() => {
          const batch = [...pending];
          pending = new Set();
          timer = null;
          onChange(batch);
        }, 60);
    });
  } catch {
    /* a platform without recursive watching: edits still show when files are reopened */
  }
  return () => {
    watcher?.close();
    if (timer) clearTimeout(timer);
  };
}

export type SearchFlags = { caseSensitive: boolean; word: boolean; regex: boolean };

/** Find in files: git's grep over tracked and untracked-but-not-ignored
 * files, the first 2000 lines that match. */
export async function search(root: string, query: string, flags: SearchFlags): Promise<Array<{ path: string; line: number; text: string }>> {
  if (!query) return [];
  const args = ["-C", root, "grep", "-n", "-I", "--untracked", "--no-color", "--full-name"];
  if (!flags.caseSensitive) args.push("-i");
  if (flags.word) args.push("-w");
  args.push(flags.regex ? "-E" : "-F", "-e", query, "--", ".");
  const result = await run("git", args, { timeoutMs: 10_000 });
  const out: Array<{ path: string; line: number; text: string }> = [];
  for (const row of result.stdout.split("\n")) {
    const m = /^(.*?):(\d+):(.*)$/.exec(row);
    if (!m) continue;
    out.push({ path: m[1], line: Number(m[2]), text: m[3].slice(0, 400) });
    if (out.length >= 2000) break;
  }
  return out;
}
