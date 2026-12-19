// Cork's app: one window, one repo at a time. The window draws; everything
// that touches the disk, the network, Cork or a model happens here.
import { app, BrowserWindow, dialog, ipcMain, Menu, nativeTheme, net, protocol, screen, shell } from "electron";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

import type { AgentEvent, CreateProject, LiveIn, LiveOut, Peer, Person, Presence, PreviewTarget, ProviderId, RepoInfo, Settings, StartAgent } from "../shared/types";
import { Agents } from "./agents/manager";
import { listModels } from "./agents/api";
import { claudeCode } from "./agents/claude-code";
import { accountUser, codeSharing, corkLogin, corkStatus, installCork, type Link, linkFor, teammates } from "./cork";
import { shellEnv } from "./env";
import { LiveRoom } from "./live";
import { Services } from "./services";
import * as store from "./settings";
import { available, create, projectsHome, TEMPLATES } from "./templates";
import { changesOf, Disk } from "./disk";
import { describe, listFiles, readText, resolveInside, search, type SearchFlags, watch, writeText } from "./workspace";

const DEV_URL = process.env.VITE_DEV_SERVER_URL;
const DIST = path.join(__dirname, "..", "dist");

// a second person on one computer (and the tests): their own settings and keys
if (process.env.CORK_APP_USER_DATA) app.setPath("userData", process.env.CORK_APP_USER_DATA);

protocol.registerSchemesAsPrivileged([{ scheme: "cork-app", privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: true, stream: true, codeCache: true } }]);

let win: BrowserWindow | null = null;

/** The open repo and everything that lives with it. */
type Open = {
  repo: RepoInfo;
  link: Link | null;
  services: Services;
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
  open.services.stopAll();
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
  const services = new Services(repo.root, (snapshot, preview) => {
    send("services", snapshot);
    send("preview:state", preview);
  });
  const unwatch = watch(repo.root, (paths) => {
    send("files:changed", paths);
    send("disk:changed", changesOf(repo.root, paths));
  });
  open = { repo, link, services, agents, live, unwatch, poll: null };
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

let disk: Disk | null = null;

/** The window's zoom, kept: -1 smaller, 1 bigger, 0 back to 100%. */
function zoom(step: -1 | 0 | 1): void {
  if (!win) return;
  const level = step === 0 ? 0 : Math.max(-3, Math.min(5, Math.round((win.webContents.getZoomLevel() + step * 0.5) * 2) / 2));
  win.webContents.setZoomLevel(level);
  const settings = store.update({ zoom: level });
  send("settings", settings);
}

function handlers(): void {
  disk = new Disk(path.join(app.getPath("userData"), "vscode"), () => open?.repo.root ?? null);
  ipcMain.handle("disk", (_e, scheme, op: string, p: string, a?: unknown, b?: unknown) => disk!.run(scheme, op, p, a, b));
  const inRepo = (rel: string) => resolveInside(requireOpen().repo.root, rel);
  const attempt = async (fn: () => Promise<unknown> | unknown) => {
    try {
      await fn();
      return true;
    } catch {
      return false;
    }
  };
  ipcMain.handle("files:create", (_e, rel: string) =>
    attempt(() => {
      const full = inRepo(rel);
      if (fs.existsSync(full)) throw new Error("exists");
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, "");
    }),
  );
  ipcMain.handle("files:mkdir", (_e, rel: string) => attempt(() => fs.mkdirSync(inRepo(rel), { recursive: true })));
  ipcMain.handle("files:rename", (_e, from: string, to: string) =>
    attempt(() => {
      const target = inRepo(to);
      if (fs.existsSync(target)) throw new Error("exists");
      fs.mkdirSync(path.dirname(target), { recursive: true });
      fs.renameSync(inRepo(from), target);
    }),
  );
  ipcMain.handle("files:trash", (_e, rel: string) => attempt(() => shell.trashItem(inRepo(rel))));
  ipcMain.on("files:reveal", (_e, rel: string) => {
    try {
      shell.showItemInFolder(rel.startsWith("/") ? rel : inRepo(rel));
    } catch {
      /* outside the repo */
    }
  });
  ipcMain.handle("files:search", (_e, query: string, flags: SearchFlags) => search(requireOpen().repo.root, query, flags));
  ipcMain.on("zoom", (_e, step: -1 | 0 | 1) => zoom(step));
  ipcMain.on("theme:changed", (_e, dark: boolean, titleBar: string) => {
    nativeTheme.themeSource = dark ? "dark" : "light";
    if (!win) return;
    if (!glassy() && /^#[0-9a-f]{6}/i.test(titleBar)) win.setBackgroundColor(titleBar.slice(0, 7));
    if (process.platform !== "darwin") win.setTitleBarOverlay({ color: "#00000000", symbolColor: dark ? "#EDEDED" : "#1A1A1A", height: 46 });
  });

  ipcMain.handle("repo:open", async () => {
    const pick = await dialog.showOpenDialog(win!, { properties: ["openDirectory", "createDirectory"], title: "Open a repo" });
    if (pick.canceled || !pick.filePaths[0]) return null;
    return openRepo(pick.filePaths[0]);
  });
  ipcMain.handle("repo:openAt", (_e, dir: string) => openRepo(dir));
  ipcMain.handle("repo:recent", () => store.recent());
  ipcMain.handle("repo:current", () => open?.repo ?? null);
  ipcMain.handle("repo:close", () => close());
  ipcMain.handle("files:list", () => listFiles(requireOpen().repo.root));
  ipcMain.handle("files:read", (_e, rel: string) => readText(requireOpen().repo.root, rel));
  ipcMain.handle("files:write", (_e, rel: string, text: string) => writeText(requireOpen().repo.root, rel, text));

  ipcMain.handle("cork:status", () => corkStatus(open?.repo ?? null));
  ipcMain.handle("cork:codeSharing", async () => {
    const link = linkFor(open?.repo ?? null);
    return link?.workspace ? codeSharing(link) : null;
  });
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
    if (patch.glass !== undefined && win) applyGlass(win);
    if ((patch.name || patch.color) && open) open.live.hello({ t: "hello", name: next.name, color: next.color, client: `cork-app/${app.getVersion()}` });
    return next;
  });
  ipcMain.handle("settings:key", (_e, provider: ProviderId, key: string | null) => store.setKey(provider, key));

  ipcMain.handle("preview:get", () => open?.services.previewState() ?? { state: "idle", targets: [] });
  ipcMain.handle("preview:start", (_e, target?: PreviewTarget) => requireOpen().services.startPreview(target));
  ipcMain.handle("preview:stop", () => open?.services.stopPreview());
  ipcMain.handle("services:get", () => open?.services.snapshot() ?? { services: [], states: {}, preview: null });
  ipcMain.handle("services:start", (_e, id: string) => requireOpen().services.start(id));
  ipcMain.handle("services:stop", (_e, id: string) => requireOpen().services.stop(id));
  ipcMain.handle("services:refresh", () => requireOpen().services.refresh());

  ipcMain.handle("templates:list", async () => ({ templates: TEMPLATES, available: await available(), home: projectsHome() }));
  ipcMain.handle("project:create", async (_e, request: CreateProject) => {
    const dir = await create(request, (text) => send("project:progress", text));
    const repo = await openRepo(dir);
    if (!repo || !open) return null;
    open.services.startPreview();
    // the person's words: the first agent's first task
    if (request.prompt?.trim()) {
      const settings = store.settings();
      const provider = settings.defaultProvider;
      try {
        open.agents.start({ provider, model: settings.defaultModel[provider] || "default", access: settings.access, prompt: request.prompt.trim() });
      } catch {
        /* no model set up yet: the prompt waits in the window's composer */
      }
    }
    return repo;
  });

  ipcMain.handle("live:get", () => (open ? { ...open.live.state(), peers: [...room.peers.values()], frames: room.frames } : { state: "off" }));
  ipcMain.on("presence:set", (_e, presence: Presence) => open?.live.setPresence(presence));
  ipcMain.on("open:external", (_e, url: string) => {
    if (/^https?:\/\//.test(url)) void shell.openExternal(url);
  });
}

function menu(): void {
  const cmd = (command: string) => () => send("menu", command);
  const template: Electron.MenuItemConstructorOptions[] = [
    ...(process.platform === "darwin"
      ? [
          {
            role: "appMenu" as const,
            submenu: [
              { role: "about" as const },
              { type: "separator" as const },
              { label: "Settings…", accelerator: "CmdOrCtrl+,", click: cmd("settings") },
              { type: "separator" as const },
              { role: "services" as const },
              { type: "separator" as const },
              { role: "hide" as const },
              { role: "hideOthers" as const },
              { role: "unhide" as const },
              { type: "separator" as const },
              { role: "quit" as const },
            ],
          },
        ]
      : []),
    {
      label: "File",
      submenu: [
        { label: "New Agent", accelerator: "CmdOrCtrl+N", click: cmd("new-agent") },
        { label: "New File", accelerator: "CmdOrCtrl+Alt+N", click: cmd("new-file") },
        { label: "Open Repo…", accelerator: "CmdOrCtrl+O", click: cmd("open-repo") },
        { type: "separator" },
        { label: "Save", accelerator: "CmdOrCtrl+S", click: cmd("save") },
        { label: "Close Tab", accelerator: "CmdOrCtrl+W", click: cmd("close-tab") },
        ...(process.platform === "darwin" ? [] : [{ type: "separator" as const }, { label: "Settings…", accelerator: "CmdOrCtrl+,", click: cmd("settings") }]),
        { type: "separator" },
        process.platform === "darwin" ? { role: "close" } : { role: "quit" },
      ],
    },
    { role: "editMenu" },
    {
      label: "View",
      submenu: [
        { label: "Go to File…", accelerator: "CmdOrCtrl+P", click: cmd("palette-files") },
        { label: "Command Palette…", accelerator: "CmdOrCtrl+Shift+P", click: cmd("palette-commands") },
        { type: "separator" },
        { label: "Preview", accelerator: "CmdOrCtrl+1", click: cmd("mode:preview") },
        { label: "Code", accelerator: "CmdOrCtrl+2", click: cmd("mode:code") },
        { label: "Running", accelerator: "CmdOrCtrl+3", click: cmd("mode:running") },
        { type: "separator" },
        { label: "Sidebar", accelerator: "CmdOrCtrl+B", click: cmd("dock:left") },
        { label: "Conversation", accelerator: "CmdOrCtrl+Alt+B", click: cmd("dock:right") },
        { type: "separator" },
        { label: "Files", accelerator: "CmdOrCtrl+Shift+E", click: cmd("view:files") },
        { label: "Search", accelerator: "CmdOrCtrl+Shift+F", click: cmd("view:search") },
        { label: "Problems", accelerator: "CmdOrCtrl+Shift+M", click: cmd("view:problems") },
        { label: "Extensions", accelerator: "CmdOrCtrl+Shift+X", click: cmd("view:extensions") },
        { label: "Split Editor", accelerator: "CmdOrCtrl+\\", click: cmd("split") },
        { type: "separator" },
        { label: "Run the App", accelerator: "CmdOrCtrl+Alt+R", click: cmd("run") },
        { type: "separator" },
        { label: "Actual Size", accelerator: "CmdOrCtrl+0", click: () => zoom(0) },
        { label: "Zoom In", accelerator: "CmdOrCtrl+=", click: () => zoom(1) },
        { label: "Zoom In", accelerator: "CmdOrCtrl+Plus", click: () => zoom(1), visible: false, acceleratorWorksWhenHidden: true },
        { label: "Zoom Out", accelerator: "CmdOrCtrl+-", click: () => zoom(-1) },
        { type: "separator" },
        { role: "togglefullscreen" },
        ...(DEV_URL ? [{ role: "toggleDevTools" as const }, { role: "reload" as const }] : []),
      ],
    },
    { role: "windowMenu" },
  ];
  Menu.setApplicationMenu(Menu.buildFromTemplate(template));
}

/** Whether the OS blurs the desktop behind the window: macOS vibrancy and
 * Windows 11 acrylic, when the person keeps glass on. */
function glassy(): boolean {
  return store.settings().glass !== false && (process.platform === "darwin" || process.platform === "win32");
}

function applyGlass(w: BrowserWindow): void {
  const on = glassy();
  if (process.platform === "darwin") w.setVibrancy(on ? "under-window" : null);
  else if (process.platform === "win32") w.setBackgroundMaterial(on ? "acrylic" : "none");
  w.setBackgroundColor(on ? "#00000000" : store.settings().theme === "light" ? "#F4F4F6" : "#08080B");
}

function createWindow(): void {
  const mac = process.platform === "darwin";
  const glass = glassy();
  // 80% of the screen it opens on, centred
  const area = screen.getDisplayNearestPoint(screen.getCursorScreenPoint()).workArea;
  const width = Math.max(1024, Math.round(area.width * 0.8));
  const height = Math.max(680, Math.round(area.height * 0.8));
  win = new BrowserWindow({
    width,
    height,
    x: Math.round(area.x + (area.width - width) / 2),
    y: Math.round(area.y + (area.height - height) / 2),
    minWidth: 900,
    minHeight: 600,
    show: false,
    title: "Cork",
    backgroundColor: glass ? "#00000000" : store.settings().theme === "light" ? "#F4F4F6" : "#08080B",
    vibrancy: mac && glass ? "under-window" : undefined,
    visualEffectState: mac ? "active" : undefined,
    backgroundMaterial: process.platform === "win32" && glass ? "acrylic" : undefined,
    titleBarStyle: mac ? "hiddenInset" : "hidden",
    // centred on the 46px title bar
    trafficLightPosition: mac ? { x: 16, y: 16 } : undefined,
    titleBarOverlay: mac ? undefined : { color: "#00000000", symbolColor: nativeTheme.shouldUseDarkColors ? "#EDEDED" : "#1A1A1A", height: 46 },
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
  // the zoom the person left it at
  win.webContents.on("did-finish-load", () => win?.webContents.setZoomLevel(store.settings().zoom ?? 0));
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

// VS Code's machinery needs WebAssembly (TextMate's regexes), workers and an
// iframe for the extension host, and Open VSX for extensions; the page is
// cross-origin isolated so the TypeScript server can share memory.
const CSP = [
  "default-src 'self'",
  "script-src 'self' 'wasm-unsafe-eval' blob:",
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' data: blob: https:",
  "font-src 'self' data: https:",
  "worker-src 'self' blob:",
  "frame-src 'self' blob:",
  "connect-src 'self' data: blob: https:",
].join("; ");

app.whenReady().then(() => {
  shellEnv();
  nativeTheme.themeSource = store.settings().theme;
  if (process.env.CORK_APP_SIZE) {
    // tests: a fixed size
    const [w, h] = process.env.CORK_APP_SIZE.split("x").map(Number);
    app.once("browser-window-created", (_e, w2) => w2.setSize(w, h));
  }
  protocol.handle("cork-app", async (request) => {
    const url = new URL(request.url);
    const file = path.normalize(path.join(DIST, decodeURIComponent(url.pathname)));
    if (!file.startsWith(DIST)) return new Response("not found", { status: 404 });
    const response = await net.fetch(pathToFileURL(file).toString());
    const headers = new Headers(response.headers);
    // the window's page; the extension host's iframe brings its own policy
    if (url.pathname === "/index.html") headers.set("Content-Security-Policy", CSP);
    headers.set("Cross-Origin-Opener-Policy", "same-origin");
    headers.set("Cross-Origin-Embedder-Policy", "credentialless");
    headers.set("Cross-Origin-Resource-Policy", "cross-origin");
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
