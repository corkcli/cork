// `window.cork`: the window's only way out, one named call per thing it may do.
import { contextBridge, ipcRenderer, type IpcRendererEvent } from "electron";

import type { CorkApi } from "../shared/api";

function on<T>(channel: string) {
  return (cb: (value: T) => void) => {
    const listener = (_event: IpcRendererEvent, value: T) => cb(value);
    ipcRenderer.on(channel, listener);
    return () => ipcRenderer.removeListener(channel, listener);
  };
}

const api: CorkApi = {
  platform: process.platform,

  openRepo: () => ipcRenderer.invoke("repo:open"),
  openRepoAt: (dir) => ipcRenderer.invoke("repo:openAt", dir),
  recentRepos: () => ipcRenderer.invoke("repo:recent"),
  currentRepo: () => ipcRenderer.invoke("repo:current"),
  closeRepo: () => ipcRenderer.invoke("repo:close"),
  listFiles: () => ipcRenderer.invoke("files:list"),
  readFile: (path) => ipcRenderer.invoke("files:read", path),
  writeFile: (path, text) => ipcRenderer.invoke("files:write", path, text),
  onFilesChanged: on("files:changed"),
  disk: (scheme, op, path, a, b) => ipcRenderer.invoke("disk", scheme, op, path, a, b),
  onDiskChanged: on("disk:changed"),
  createFile: (path) => ipcRenderer.invoke("files:create", path),
  mkdir: (path) => ipcRenderer.invoke("files:mkdir", path),
  rename: (from, to) => ipcRenderer.invoke("files:rename", from, to),
  trash: (path) => ipcRenderer.invoke("files:trash", path),
  reveal: (path) => ipcRenderer.send("files:reveal", path),
  search: (query, flags) => ipcRenderer.invoke("files:search", query, flags),
  onSettings: on("settings"),

  corkStatus: () => ipcRenderer.invoke("cork:status"),
  codeSharing: () => ipcRenderer.invoke("cork:codeSharing"),
  installCork: () => ipcRenderer.invoke("cork:install"),
  corkLogin: () => ipcRenderer.invoke("cork:login"),
  onTeammates: on("teammates"),

  claudeCode: () => ipcRenderer.invoke("claude:info"),
  listModels: (provider) => ipcRenderer.invoke("models:list", provider),
  startAgent: (request) => ipcRenderer.invoke("agent:start", request),
  sendToAgent: (id, text) => ipcRenderer.invoke("agent:send", id, text),
  stopAgent: (id) => ipcRenderer.invoke("agent:stop", id),
  removeAgent: (id) => ipcRenderer.invoke("agent:remove", id),
  agents: () => ipcRenderer.invoke("agent:list"),
  messageAgent: (to, text) => ipcRenderer.invoke("agent:message", to, text),
  onAgentEvent: on("agent:event"),

  settings: () => ipcRenderer.invoke("settings:get"),
  setSettings: (patch) => ipcRenderer.invoke("settings:set", patch),
  setKey: (provider, key) => ipcRenderer.invoke("settings:key", provider, key),

  preview: () => ipcRenderer.invoke("preview:get"),
  startPreview: (target) => ipcRenderer.invoke("preview:start", target),
  stopPreview: () => ipcRenderer.invoke("preview:stop"),
  onPreview: on("preview:state"),

  services: () => ipcRenderer.invoke("services:get"),
  startService: (id) => ipcRenderer.invoke("services:start", id),
  stopService: (id) => ipcRenderer.invoke("services:stop", id),
  refreshServices: () => ipcRenderer.invoke("services:refresh"),
  onServices: on("services"),

  templates: () => ipcRenderer.invoke("templates:list"),
  createProject: (request) => ipcRenderer.invoke("project:create", request),
  onProjectProgress: on("project:progress"),

  live: () => ipcRenderer.invoke("live:get"),
  onLive: on("live:frame"),
  onLiveState: on("live:state"),
  setPresence: (presence) => ipcRenderer.send("presence:set", presence),

  openExternal: (url) => ipcRenderer.send("open:external", url),
  onMenu: on("menu"),
  zoom: (step) => ipcRenderer.send("zoom", step),
  themeChanged: (dark, titleBar) => ipcRenderer.send("theme:changed", dark, titleBar),
};

contextBridge.exposeInMainWorld("cork", api);
