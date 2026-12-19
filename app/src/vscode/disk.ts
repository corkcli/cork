// The disk, as VS Code's file service sees it: every read and write goes to
// the main process, which keeps writes inside the repo and the app's folder.
import { Emitter, Event } from "@codingame/monaco-vscode-api/vscode/vs/base/common/event";
import type { IDisposable } from "@codingame/monaco-vscode-api/vscode/vs/base/common/lifecycle";
import { URI } from "@codingame/monaco-vscode-api/vscode/vs/base/common/uri";
import {
  FileChangeType,
  FilePermission,
  FileSystemProviderCapabilities,
  FileSystemProviderError,
  FileSystemProviderErrorCode,
  FileType,
  type IFileChange,
  type IFileDeleteOptions,
  type IFileOverwriteOptions,
  type IFileSystemProviderWithFileReadWriteCapability,
  type IFileWriteOptions,
  type IStat,
} from "@codingame/monaco-vscode-files-service-override";

import type { DiskStat } from "../../shared/api";

const CODES: Record<string, FileSystemProviderErrorCode> = {
  ENOENT: FileSystemProviderErrorCode.FileNotFound,
  EEXIST: FileSystemProviderErrorCode.FileExists,
  EISDIR: FileSystemProviderErrorCode.FileIsADirectory,
  ENOTDIR: FileSystemProviderErrorCode.FileNotADirectory,
  EACCES: FileSystemProviderErrorCode.NoPermissions,
  EPERM: FileSystemProviderErrorCode.NoPermissions,
};

const TYPES: Record<DiskStat["type"], FileType> = {
  file: FileType.File,
  dir: FileType.Directory,
  "link-file": FileType.File | FileType.SymbolicLink,
  "link-dir": FileType.Directory | FileType.SymbolicLink,
};

export class DiskProvider implements IFileSystemProviderWithFileReadWriteCapability {
  readonly capabilities = FileSystemProviderCapabilities.FileReadWrite | (window.cork.platform === "linux" ? FileSystemProviderCapabilities.PathCaseSensitive : 0);
  readonly onDidChangeCapabilities = Event.None;
  private readonly changes = new Emitter<readonly IFileChange[]>();
  readonly onDidChangeFile = this.changes.event;

  constructor(private readonly scheme: "file" | "vscode-userdata") {
    if (scheme === "file")
      window.cork.onDiskChanged((changes) =>
        this.changes.fire(
          changes.map((c) => ({ resource: URI.file(c.path), type: c.type === "deleted" ? FileChangeType.DELETED : c.type === "added" ? FileChangeType.ADDED : FileChangeType.UPDATED })),
        ),
      );
  }

  private path(resource: URI): string {
    return this.scheme === "file" ? resource.fsPath : resource.path;
  }

  private async call<T>(op: string, resource: URI, a?: unknown, b?: unknown): Promise<T> {
    const result = await window.cork.disk(this.scheme, op, this.path(resource), a, b);
    if ("ok" in result) return result.ok as T;
    throw FileSystemProviderError.create(result.error.message, CODES[result.error.code] ?? FileSystemProviderErrorCode.Unknown);
  }

  async stat(resource: URI): Promise<IStat> {
    const s = await this.call<DiskStat>("stat", resource);
    return { type: TYPES[s.type], ctime: s.ctime, mtime: s.mtime, size: s.size, permissions: s.readonly ? FilePermission.Readonly : undefined };
  }

  async readdir(resource: URI): Promise<[string, FileType][]> {
    const rows = await this.call<[string, "file" | "dir" | "link"][]>("readdir", resource);
    return rows.map(([name, type]) => [name, type === "dir" ? FileType.Directory : type === "link" ? FileType.SymbolicLink : FileType.File]);
  }

  readFile(resource: URI): Promise<Uint8Array> {
    return this.call<Uint8Array>("read", resource);
  }

  async writeFile(resource: URI, content: Uint8Array, opts: IFileWriteOptions): Promise<void> {
    await this.call("write", resource, content, { create: opts.create, overwrite: opts.overwrite });
  }

  async mkdir(resource: URI): Promise<void> {
    await this.call("mkdir", resource);
  }

  async delete(resource: URI, opts: IFileDeleteOptions): Promise<void> {
    await this.call("delete", resource, { recursive: opts.recursive });
  }

  async rename(from: URI, to: URI, opts: IFileOverwriteOptions): Promise<void> {
    await this.call("rename", from, this.path(to), { overwrite: opts.overwrite });
  }

  /** The repo is watched as a whole in the main process. */
  watch(): IDisposable {
    return { dispose: () => {} };
  }
}
