// The person's settings, and their API keys, encrypted with the OS keychain
// (safeStorage). Keys are read only here, in the main process: the window
// learns which providers have one, never the key.
import { app, safeStorage } from "electron";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

import { colorFor, type ProviderId, type Settings, shortName } from "../shared/types";
import { accountUser } from "./cork";

const file = () => path.join(app.getPath("userData"), "settings.json");
const keysFile = () => path.join(app.getPath("userData"), "keys.bin");

function defaults(): Settings {
  // the Cork account's name where this computer has one, else the login's
  const user = accountUser() ?? os.userInfo().username;
  return {
    name: shortName(user),
    color: colorFor(user),
    theme: "system",
    defaultProvider: "claude-code",
    defaultModel: { "claude-code": "default", openai: "", openrouter: "", gemini: "" },
    access: "edits",
    keys: {},
  };
}

let current: Settings | null = null;

export function settings(): Settings {
  if (current) return current;
  let saved: Partial<Settings> = {};
  try {
    saved = JSON.parse(fs.readFileSync(file(), "utf8")) as Partial<Settings>;
  } catch {
    /* first run */
  }
  const base = defaults();
  current = { ...base, ...saved, defaultModel: { ...base.defaultModel, ...(saved.defaultModel ?? {}) }, keys: {} };
  const keys = readKeys();
  for (const provider of Object.keys(keys) as ProviderId[]) current.keys[provider] = true;
  return current;
}

export function update(patch: Partial<Settings>): Settings {
  const next = { ...settings(), ...patch, keys: settings().keys };
  current = next;
  const { keys: _keys, ...saved } = next;
  fs.mkdirSync(path.dirname(file()), { recursive: true });
  fs.writeFileSync(file(), JSON.stringify(saved, null, 2));
  return next;
}

function readKeys(): Partial<Record<ProviderId, string>> {
  try {
    const raw = fs.readFileSync(keysFile());
    const text = safeStorage.isEncryptionAvailable() ? safeStorage.decryptString(raw) : raw.toString("utf8");
    return JSON.parse(text) as Partial<Record<ProviderId, string>>;
  } catch {
    return {};
  }
}

export function key(provider: ProviderId): string | undefined {
  return readKeys()[provider];
}

export function setKey(provider: ProviderId, value: string | null): Settings {
  const keys = readKeys();
  if (value && value.trim()) keys[provider] = value.trim();
  else delete keys[provider];
  const text = JSON.stringify(keys);
  fs.mkdirSync(path.dirname(keysFile()), { recursive: true });
  fs.writeFileSync(keysFile(), safeStorage.isEncryptionAvailable() ? safeStorage.encryptString(text) : Buffer.from(text), { mode: 0o600 });
  const next = settings();
  next.keys = {};
  for (const name of Object.keys(keys) as ProviderId[]) next.keys[name] = true;
  return next;
}

const recentFile = () => path.join(app.getPath("userData"), "recent.json");

export function recent(): string[] {
  try {
    return (JSON.parse(fs.readFileSync(recentFile(), "utf8")) as string[]).filter((dir) => fs.existsSync(dir));
  } catch {
    return [];
  }
}

export function remember(dir: string): void {
  const list = [dir, ...recent().filter((d) => d !== dir)].slice(0, 8);
  fs.mkdirSync(path.dirname(recentFile()), { recursive: true });
  fs.writeFileSync(recentFile(), JSON.stringify(list));
}
