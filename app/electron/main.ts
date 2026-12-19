// Cork's app: one window, one repo at a time. The window draws; everything
// that touches the disk, the network, Cork or a model happens here.
import { app, BrowserWindow, dialog, ipcMain, Menu, nativeTheme, net, protocol, shell } from "electron";
import * as os from "node:os";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

import type { AgentEvent, LiveIn, LiveOut, Peer, Person, Presence, PreviewTarget, ProviderId, RepoInfo, Settings, StartAgent } from "../shared/types";
import { Agents } from "./agents/manager";
import { listModels } from "./agents/api";
import { claudeCode } from "./agents/claude-code";
import { accountUser, corkLogin, corkStatus, installCork, type Link, linkFor, teammates } from "./cork";
import { shellEnv } from "./env";
import { LiveRoom } from "./live";
import { Preview } from "./preview";
import * as store from "./settings";
import { describe, listFiles, readText, watch, writeText } from "./workspace";

const DEV_URL = process.env.VITE_DEV_SERVER_URL;
const DIST = path.join(__dirname, "..", "dist");

// a second person on one computer (and the tests): their own settings and keys
if (process.env.CORK_APP_USER_DATA) app.setPath("userData", process.env.CORK_APP_USER_DATA);

protocol.registerSchemesAsPrivileged([{ scheme: "cork-app", privileges: { standard: true, secure: true, supportFetchAPI: true, codeCache: true } }]);

let win: BrowserWindow | null = null;

/** The open repo and everything that lives with it. */
type Open = {
  repo: RepoInfo;
  link: Link | null;
  preview: Preview;
  agents: Agents;
  live: LiveRoom;
  unwatch: () => void;
  poll: NodeJS.Timeout | null;
};
let open: Open | null = null;

/** The room as it stands, for a window that (re)loads after the welcome:
 * everyone's last hello, presence and agents, and the agents' events since. */
type Seen = { peer: Peer; hello?: LiveOut; presence?: LiveOut; agents?: LiveOut };
const room = { peers: new Map<string, Seen>(), frames: [] as LiveIn[] };

function remember(frame: LiveIn): void {
  if (frame.t === "welcome") {
    room.peers.clear();
    room.frames = [];
    for (const entry of frame.peers) room.peers.set(entry.peer.conn, { ...entry });
    return;
  }
  if (frame.t === "left") {
    room.peers.delete(frame.from.conn);
    room.frames = room.frames.filter((f) => !("from" in f) || f.from.conn !== frame.from.conn);
    return;
  }
  const seen = room.peers.get(frame.from.conn) ?? { peer: frame.from };
  if (frame.t === "hello") seen.hello = frame;
  else if (frame.t === "presence") seen.presence = frame;
  else if (frame.t === "agents") seen.agents = frame;
  else if (frame.t === "agent") {
    room.frames.push(frame);
    if (room.frames.length > 4000) room.frames.splice(0, room.frames.length - 4000);
  }
  room.peers.set(frame.from.conn, seen);
}

function send(channel: string, ...args: unknown[]): void {
  if (win && !win.isDestroyed()) win.webContents.send(channel, ...args);
}

function me(): Person {
  const settings = store.settings();
  const email = accountUser();
  return { uid: email ?? `${os.userInfo().username}@${os.hostname()}`, name: settings.name, color: settings.color, email: email ?? undefined };
}

function close(): void {
  if (!open) return;
  open.preview.stop();
  open.agents.dispose();
  open.live.close();
  open.unwatch();
  if (open.poll) clearInterval(open.poll);
  open = null;
}

async function openRepo(dir: string): Promise<RepoInfo | null> {
  const repo = await describe(dir);
  if (!repo) return null;
  close();
  room.peers.clear();
  room.frames = [];
  store.remember(repo.root);
  const link = linkFor(repo);
  const live = new LiveRoom(
    link,
    (frame) => {
      remember(frame);
      open?.agents.onRoom(frame);
      send("live:frame", frame);
    },
    (state) => send("live:state", state),
  );
  const agents = new Agents(
    repo.root,
    me,
    (event: AgentEvent) => send("agent:event", event),
    {
      agent: (event) => live.agent(event),
      agents: (list) => live.agents({ t: "agents", agents: list }),
      message: (to, text, fromAgent) => live.message(to, text, fromAgent),
    },
    path.join(__dirname, "mcp-bridge.js"),
  );
  const preview = new Preview(repo.root, (state) => send("preview:state", state));
  const unwatch = watch(repo.root, (paths) => send("files:changed", paths));
  open = { repo, link, preview, agents, live, unwatch, poll: null };
  const settings = store.settings();
  const hello: LiveOut = { t: "hello", name: settings.name, color: settings.color, client: `cork-app/${app.getVersion()}` };
  live.start(hello);
  if (link && repo.repoId) {
    const refresh = async () => {
      try {
        const rows = await teammates(link);
        open?.agents.setTeammates(rows);
        send("teammates", rows);
      } catch {
        /* the next poll tries again */
      }
    };
    void refresh();
    open.poll = setInterval(refresh, 4000);
  }
  return repo;
}

function requireOpen(): Open {
  if (!open) throw new Error("Open a repo first.");
  return open;
}

function handlers(): void {
  ipcMain.handle("repo:open", async () => {
    const pick = await dialog.showOpenDialog(win!, { properties: ["openDirectory", "createDirectory"], title: "Open a repo" });
    if (pick.canceled || !pick.filePaths[0]) return null;
    return openRepo(pick.filePaths[0]);
  });
  ipcMain.handle("repo:openAt", (_e, dir: string) => openRepo(dir));
  ipcMain.handle("repo:recent", () => store.recent());
  ipcMain.handle("repo:current", () => open?.repo ?? null);
  ipcMain.handle("files:list", () => listFiles(requireOpen().repo.root));
  ipcMain.handle("files:read", (_e, rel: string) => readText(requireOpen().repo.root, rel));
  ipcMain.handle("files:write", (_e, rel: string, text: string) => writeText(requireOpen().repo.root, rel, text));

  ipcMain.handle("cork:status", () => corkStatus(open?.repo ?? null));
  ipcMain.handle("cork:install", () => installCork());
  ipcMain.handle("cork:login", async () => {
    const result = await corkLogin();
    if (result.ok && open) await openRepo(open.repo.root);
    return result;
  });

  ipcMain.handle("claude:info", () => claudeCode());
  ipcMain.handle("models:list", async (_e, provider: ProviderId) => {
    if (provider === "claude-code") return ["default", "opus", "sonnet", "haiku", "fable"];
    try {
      return await listModels(provider);
    } catch {
      return [];
    }
  });
  ipcMain.handle("agent:start", (_e, request: StartAgent) => requireOpen().agents.start(request));
  ipcMain.handle("agent:send", (_e, id: string, text: string) => requireOpen().agents.send(id, text));
  ipcMain.handle("agent:stop", (_e, id: string) => requireOpen().agents.stop(id));
  ipcMain.handle("agent:remove", (_e, id: string) => requireOpen().agents.remove(id));
  ipcMain.handle("agent:list", () => open?.agents.snapshot() ?? []);
  ipcMain.handle("agent:message", (_e, to: string, text: string) => requireOpen().agents.fromPerson(to, text));

  ipcMain.handle("settings:get", () => store.settings());
  ipcMain.handle("settings:set", (_e, patch: Partial<Settings>) => {
    const next = store.update(patch);
    if (patch.theme) nativeTheme.themeSource = patch.theme;
    if ((patch.name || patch.color) && open) open.live.hello({ t: "hello", name: next.name, color: next.color, client: `cork-app/${app.getVersion()}` });
    return next;
  });
  ipcMain.handle("settings:key", (_e, provider: ProviderId, key: string | null) => store.setKey(provider, key));

  ipcMain.handle("preview:get", () => open?.preview.state() ?? { state: "idle", targets: [] });
  ipcMain.handle("preview:start", (_e, target?: PreviewTarget) => requireOpen().preview.start(target));
  ipcMain.handle("preview:stop", () => open?.preview.stop());

  ipcMain.handle("live:get", () => (open ? { ...open.live.state(), peers: [...room.peers.values()], frames: room.frames } : { state: "off" }));
  ipcMain.on("presence:set", (_e, presence: Presence) => open?.live.setPresence(presence));
  ipcMain.on("open:external", (_e, url: string) => {
    if (/^https?:\/\//.test(url)) void shell.openExternal(url);
  });
}

function menu(): void {
  const cmd = (command: string) => () => send("menu", command);
  const template: Electron.MenuItemConstructorOptions[] = [
    ...(process.platform === "darwin" ? [{ role: "appMenu" as const }] : []),
    {
      label: "File",
      submenu: [
        { label: "Open Repo…", accelerator: "CmdOrCtrl+O", click: cmd("open-repo") },
        { label: "New Agent", accelerator: "CmdOrCtrl+N", click: cmd("new-agent") },
        { label: "Save", accelerator: "CmdOrCtrl+S", click: cmd("save") },
        { type: "separator" },
        { label: "Settings…", accelerator: "CmdOrCtrl+,", click: cmd("settings") },
        { type: "separator" },
        process.platform === "darwin" ? { role: "close" } : { role: "quit" },
      ],
    },
    { role: "editMenu" },
    {
      label: "View",
      submenu: [
        { label: "Preview", accelerator: "CmdOrCtrl+1", click: cmd("view-preview") },
        { label: "Code", accelerator: "CmdOrCtrl+2", click: cmd("view-code") },
        { label: "Command Palette", accelerator: "CmdOrCtrl+K", click: cmd("palette") },
        { label: "Toggle Sidebar", accelerator: "CmdOrCtrl+B", click: cmd("sidebar") },
        { type: "separator" },
        { role: "resetZoom" },
        { role: "zoomIn" },
        { role: "zoomOut" },
        { type: "separator" },
        { role: "togglefullscreen" },
        ...(DEV_URL ? [{ role: "toggleDevTools" as const }, { role: "reload" as const }] : []),
      ],
    },
    { role: "windowMenu" },
  ];
  Menu.setApplicationMenu(Menu.buildFromTemplate(template));
}

function createWindow(): void {
  const mac = process.platform === "darwin";
  win = new BrowserWindow({
    width: 1440,
    height: 900,
    minWidth: 960,
    minHeight: 600,
    show: false,
    title: "Cork",
    backgroundColor: nativeTheme.shouldUseDarkColors ? "#0E0E10" : "#FFFFFF",
    titleBarStyle: mac ? "hiddenInset" : "hidden",
    trafficLightPosition: mac ? { x: 14, y: 13 } : undefined,
    titleBarOverlay: mac ? undefined : { color: "#00000000", symbolColor: nativeTheme.shouldUseDarkColors ? "#EDEDED" : "#1A1A1A", height: 40 },
    webPreferences: {
      preload: path.join(__dirname, "preload.js"),
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      webviewTag: true,
      spellcheck: false,
    },
  });
  win.once("ready-to-show", () => win?.show());
  win.webContents.setWindowOpenHandler(({ url }) => {
    if (/^https?:\/\//.test(url)) void shell.openExternal(url);
    return { action: "deny" };
  });
  // the preview: the app being built, in its own session, with our preload
  // only (pointer sharing and finding what an agent touches) and no Node
  win.webContents.on("will-attach-webview", (_event, prefs, params) => {
    delete (prefs as { preloadURL?: string }).preloadURL;
    prefs.preload = path.join(__dirname, "preview-preload.js");
    prefs.nodeIntegration = false;
    prefs.contextIsolation = true;
    prefs.sandbox = true;
    params.partition = "persist:preview";
  });
  win.webContents.on("did-attach-webview", (_event, contents) => {
    contents.setWindowOpenHandler(({ url }) => {
      if (/^https?:\/\//.test(url)) void shell.openExternal(url);
      return { action: "deny" };
    });
  });
  if (DEV_URL) void win.loadURL(DEV_URL);
  else void win.loadURL("cork-app://app/index.html");
  win.on("closed", () => {
    win = null;
    close();
  });
}

const CSP =
  "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; font-src 'self' data:; worker-src 'self' blob:; connect-src 'self'";

app.whenReady().then(() => {
  shellEnv();
  nativeTheme.themeSource = store.settings().theme;
  protocol.handle("cork-app", async (request) => {
    const url = new URL(request.url);
    const file = path.normalize(path.join(DIST, decodeURIComponent(url.pathname)));
    if (!file.startsWith(DIST)) return new Response("not found", { status: 404 });
    const response = await net.fetch(pathToFileURL(file).toString());
    const headers = new Headers(response.headers);
    if (file.endsWith(".html")) headers.set("Content-Security-Policy", CSP);
    return new Response(response.body, { status: response.status, headers });
  });
  handlers();
  menu();
  createWindow();
  const last = store.recent()[0];
  if (last && process.env.CORK_APP_NO_REOPEN !== "1") void openRepo(last);
  app.on("activate", () => {
    if (!BrowserWindow.getAllWindows().length) createWindow();
  });
});

app.on("window-all-closed", () => {
  close();
  if (process.platform !== "darwin") app.quit();
});

app.on("before-quit", () => close());
