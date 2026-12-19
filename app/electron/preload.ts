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
  listFiles: () => ipcRenderer.invoke("files:list"),
  readFile: (path) => ipcRenderer.invoke("files:read", path),
  writeFile: (path, text) => ipcRenderer.invoke("files:write", path, text),
  onFilesChanged: on("files:changed"),

  corkStatus: () => ipcRenderer.invoke("cork:status"),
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

  live: () => ipcRenderer.invoke("live:get"),
  onLive: on("live:frame"),
  onLiveState: on("live:state"),
  setPresence: (presence) => ipcRenderer.send("presence:set", presence),

  openExternal: (url) => ipcRenderer.send("open:external", url),
  onMenu: on("menu"),
};

contextBridge.exposeInMainWorld("cork", api);
