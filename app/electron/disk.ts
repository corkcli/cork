// The disk, for VS Code's file service in the window: the repo (and, read
// only, anything an extension looks up outside it, the way VS Code reads),
// and the person's own VS Code files (settings.json, keybindings.json,
// snippets, installed extensions and their state) under the app's folder.
// Writes stay inside the repo or that folder.
import * as fs from "node:fs";
import * as path from "node:path";

import type { DiskChange, DiskResult, DiskStat } from "../shared/api";

export type Scheme = "file" | "vscode-userdata";

const inside = (root: string, full: string) => {
  const back = path.relative(root, full);
  return back === "" || (!back.startsWith("..") && !path.isAbsolute(back));
};

export class Disk {
  constructor(
    private readonly userData: string,
    private readonly repoRoot: () => string | null,
  ) {
    fs.mkdirSync(path.join(userData, "User"), { recursive: true });
  }

  private resolve(scheme: Scheme, p: string, write: boolean): string {
    if (scheme === "vscode-userdata") {
      const full = path.join(this.userData, path.normalize(p));
      if (!inside(this.userData, full)) throw Object.assign(new Error(`${p} is outside the app's folder`), { code: "EACCES" });
      return full;
    }
    const full = path.resolve(p);
    const root = this.repoRoot();
    if (write && !(root && inside(root, full))) throw Object.assign(new Error(`${p} is outside the repo`), { code: "EACCES" });
    return full;
  }

  async run(scheme: Scheme, op: string, p: string, a?: unknown, b?: unknown): Promise<DiskResult> {
    try {
      return { ok: await this.op(scheme, op, p, a, b) };
    } catch (error) {
      const e = error as NodeJS.ErrnoException;
      return { error: { code: e.code ?? "EUNKNOWN", message: e.message } };
    }
  }

  private async op(scheme: Scheme, op: string, p: string, a?: unknown, b?: unknown): Promise<unknown> {
    switch (op) {
      case "stat": {
        const full = this.resolve(scheme, p, false);
        const link = await fs.promises.lstat(full);
        const stat = link.isSymbolicLink() ? await fs.promises.stat(full) : link;
        const dir = stat.isDirectory();
        return {
          type: link.isSymbolicLink() ? (dir ? "link-dir" : "link-file") : dir ? "dir" : "file",
          ctime: stat.birthtimeMs,
          mtime: stat.mtimeMs,
          size: stat.size,
          readonly: scheme === "file" && !inside(this.repoRoot() ?? "\0", full),
        } satisfies DiskStat;
      }
      case "readdir": {
        const entries = await fs.promises.readdir(this.resolve(scheme, p, false), { withFileTypes: true });
        return entries.map((e) => [e.name, e.isDirectory() ? "dir" : e.isSymbolicLink() ? "link" : "file"]);
      }
      case "read":
        return new Uint8Array(await fs.promises.readFile(this.resolve(scheme, p, false)));
      case "write": {
        const full = this.resolve(scheme, p, true);
        const { create, overwrite } = (b ?? {}) as { create?: boolean; overwrite?: boolean };
        const exists = fs.existsSync(full);
        if (exists && overwrite === false) throw Object.assign(new Error(`${p} exists`), { code: "EEXIST" });
        if (!exists && create === false) throw Object.assign(new Error(`${p} does not exist`), { code: "ENOENT" });
        await fs.promises.mkdir(path.dirname(full), { recursive: true });
        await fs.promises.writeFile(full, a as Uint8Array);
        return null;
      }
      case "mkdir":
        await fs.promises.mkdir(this.resolve(scheme, p, true));
        return null;
      case "delete":
        await fs.promises.rm(this.resolve(scheme, p, true), { recursive: Boolean((a as { recursive?: boolean })?.recursive), force: false });
        return null;
      case "rename": {
        const from = this.resolve(scheme, p, true);
        const to = this.resolve(scheme, a as string, true);
        if (fs.existsSync(to) && !(b as { overwrite?: boolean })?.overwrite) throw Object.assign(new Error(`${a} exists`), { code: "EEXIST" });
        await fs.promises.rename(from, to);
        return null;
      }
      default:
        throw Object.assign(new Error(`unknown disk op ${op}`), { code: "EINVAL" });
    }
  }
}

/** What changed under the repo, as the file service wants it. */
export function changesOf(root: string, rels: string[]): DiskChange[] {
  return rels.map((rel) => {
    const full = path.join(root, rel);
    return { path: full, type: fs.existsSync(full) ? "updated" : "deleted" };
  });
}
