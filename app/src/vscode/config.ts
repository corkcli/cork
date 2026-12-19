// settings.json, through VS Code's configuration service: what the window
// reads (the editor's options follow it on their own) and what Settings writes.
import { IConfigurationService, StandaloneServices } from "@codingame/monaco-vscode-api";
import { ConfigurationTarget } from "@codingame/monaco-vscode-api/vscode/vs/platform/configuration/common/configuration";
import type * as monaco from "monaco-editor";

const service = () => StandaloneServices.get(IConfigurationService);

export function read<T>(key: string, resource?: monaco.Uri): T | undefined {
  return service().getValue<T>(key, resource ? { resource } : {});
}

export async function write(key: string, value: unknown): Promise<void> {
  await service().updateValue(key, value, ConfigurationTarget.USER);
}

/** Calls back when any setting under one of `prefixes` changes. */
export function onChange(prefixes: string[], callback: () => void): () => void {
  const listener = service().onDidChangeConfiguration((e) => {
    if (prefixes.some((p) => e.affectsConfiguration(p))) callback();
  });
  return () => listener.dispose();
}
