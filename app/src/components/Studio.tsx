// The studio: a project as a conversation. On the left, everyone in it (your
// agents, your teammates and theirs, and the thread where the agents talk to
// each other); in the middle, the conversation you are in; on the right, the
// stage: the app running, its code when you want it, and what is running.
import { useEffect, useMemo, useRef } from "react";

import { follow, goHome, openRepo, openSettings, runPreview } from "../actions";
import { beginResize } from "../dnd";
import { agentColor, busy, get, set, studio, type Studio as StudioShape, useMe, useStore } from "../store";
import { ActivityFeed, feedOf } from "./Activity";
import { Composer, Start, Timeline } from "./Agents";
import { AgentFace, Face, Icon, ProviderLabel } from "./bits";
import { EditorArea } from "./EditorArea";
import { Explorer } from "./Explorer";
import { ExtensionsView } from "./Extensions";
import { PreviewView } from "./Preview";
import { RunningView } from "./Running";
import { SettingsTab } from "./SettingsTab";
import { ProblemsView, SearchView } from "./Views";

const MODES: { id: StudioShape["mode"]; label: string; icon: string }[] = [
  { id: "preview", label: "Preview", icon: "eye" },
  { id: "code", label: "Code", icon: "code" },
  { id: "running", label: "Running", icon: "output" },
];

function TitleBar() {
  const repo = useStore((s) => s.repo);
  const mode = useStore((s) => s.studio.mode);
  const sidebar = useStore((s) => s.studio.sidebar);
  const live = useStore((s) => s.live);
  const peers = useStore((s) => s.peers);
  const following = useStore((s) => s.following);
  const preview = useStore((s) => s.preview);
  const running = useStore((s) => Object.values(s.services.states).filter((x) => x.status === "running" || x.status === "starting").length);
  const self = useMe();
  const up = preview.state === "running" || preview.state === "starting";
  return (
    <header className="s-titlebar">
      <div className="s-title-left">
        <button className={`glass-icon${sidebar ? " on" : ""}`} title="Sidebar (⌘B)" onPointerDown={(e) => e.button === 0 && studio({ sidebar: !sidebar })}>
          <Icon name="dock-left" size={15} />
        </button>
        <button className="s-project" onPointerDown={(e) => e.button === 0 && window.dispatchEvent(new CustomEvent("cork:palette", { detail: "repos" }))} title="Switch project">
          <span className="s-project-mark">{repo?.name?.[0]?.toUpperCase() ?? "C"}</span>
          <span className="s-project-name">{repo?.name ?? "Cork"}</span>
          {repo?.branch && <span className="s-branch">{repo.branch}</span>}
          <Icon name="chevron" size={10} style={{ transform: "rotate(90deg)", opacity: 0.6 }} />
        </button>
      </div>
      <div className="s-modes" role="tablist">
        {MODES.map((m) => (
          <button key={m.id} role="tab" aria-selected={mode === m.id} className={mode === m.id ? "on" : ""} onPointerDown={(e) => e.button === 0 && studio({ mode: m.id })}>
            <Icon name={m.icon} size={13} />
            {m.label}
            {m.id === "running" && running > 0 && <span className="s-count">{running}</span>}
          </button>
        ))}
      </div>
      <div className="s-title-right">
        <span className={`s-live ${live.state}`} title={live.state === "live" ? "Everyone with this project open sees you and your agents, live." : "Sign in to Cork to work with your team live."}>
          <span className="dot" />
          {live.state === "live" ? "Live" : live.state === "connecting" ? "Connecting" : "Just you"}
        </span>
        <div className="faces">
          <Face name={self.name} color={self.color} title={`${self.name} (you)`} small />
          {Object.entries(peers).map(([conn, peer]) => (
            <button key={conn} className="face-btn" onPointerDown={(e) => e.button === 0 && follow(following === conn ? null : conn)} title={`${peer.name}: follow`}>
              <Face name={peer.name} color={peer.color} following={following === conn} small />
            </button>
          ))}
        </div>
        <button className={`s-run${up ? " up" : ""}`} onPointerDown={(e) => e.button === 0 && (up ? void window.cork.stopPreview() : void runPreview())} disabled={!repo}>
          <Icon name={up ? "stop" : "play"} size={10} />
          {up ? "Stop" : "Run"}
        </button>
        <button className="glass-icon" title="Settings (⌘,)" onPointerDown={(e) => e.button === 0 && openSettings()}>
          <Icon name="gear" size={15} />
        </button>
      </div>
    </header>
  );
}

function statusLine(view: { info: { status: string; file?: string; task: string } }): string {
  const where = view.info.file?.split("/").pop();
  switch (view.info.status) {
    case "typing":
      return where ? `writing ${where}…` : "writing…";
    case "running":
      return where ? `working in ${where}` : "running a tool";
    case "thinking":
    case "starting":
      return "thinking…";
    case "error":
      return "needs you";
    default:
      return view.info.task || "idle";
  }
}

function Sidebar() {
  const agents = useStore((s) => s.agents);
  const peers = useStore((s) => s.peers);
  const teammates = useStore((s) => s.teammates);
  const selected = useStore((s) => s.selected);
  const following = useStore((s) => s.following);
  const recent = useStore((s) => s.recent);
  const repo = useStore((s) => s.repo);
  const seen = useStore((s) => s.feedSeen);
  const self = useMe();
  const s = get();
  const unread = useMemo(() => feedOf(agents, get()).filter((e) => e.at > seen && e.who !== "You").length, [agents, seen]);
  const mine = Object.values(agents).filter((a) => !a.remote);
  const theirs = Object.values(agents).filter((a) => a.remote);
  const inApp = new Set(Object.values(peers).map((p) => p.peer.email.toLowerCase()));
  const elsewhere = teammates.filter((t) => t.online && !inApp.has(t.user.toLowerCase()));

  const agentRow = (view: (typeof mine)[number]) => (
    <button key={view.info.id} className={`s-row${selected === view.info.id ? " on" : ""}`} onPointerDown={(e) => e.button === 0 && set({ selected: view.info.id })}>
      <AgentFace agent={view.info} color={agentColor(view, s)} small />
      <span className="s-row-text">
        <span className="s-row-name">
          {view.info.name}
          {view.remote && <span className="s-row-owner"> · {peers[view.remote]?.name ?? view.info.owner.name}</span>}
        </span>
        <span className={`s-row-sub${busy(view.info.status) ? " live" : ""}`}>{statusLine(view)}</span>
      </span>
      {busy(view.info.status) && <span className="s-typing"><i /><i /><i /></span>}
    </button>
  );

  return (
    <aside className="s-sidebar glass">
      <button className="s-search" onPointerDown={(e) => e.button === 0 && window.dispatchEvent(new CustomEvent("cork:palette", { detail: "" }))}>
        <Icon name="search" size={12} />
        Search or run a command
        <kbd>⌘P</kbd>
      </button>
      <div className="s-scroll">
        <button className={`s-row${selected === "activity" ? " on" : ""}`} onPointerDown={(e) => e.button === 0 && set({ selected: "activity", feedSeen: Date.now() })}>
          <span className="s-glyph activity">
            <Icon name="message" size={13} />
          </span>
          <span className="s-row-text">
            <span className="s-row-name">Between agents</span>
            <span className="s-row-sub">messages, catches, finished work</span>
          </span>
          {unread > 0 && selected !== "activity" && <span className="s-badge">{unread}</span>}
        </button>

        <div className="s-head">
          Agents
          <span className="spacer" />
          <button className="s-add" title="New agent (⌘N)" onPointerDown={(e) => e.button === 0 && (set({ selected: null }), window.setTimeout(() => window.dispatchEvent(new Event("cork:compose")), 20))}>
            <Icon name="plus" size={12} />
          </button>
        </div>
        {mine.map(agentRow)}
        <button className={`s-row new${selected === null ? " on" : ""}`} onPointerDown={(e) => e.button === 0 && (set({ selected: null }), window.setTimeout(() => window.dispatchEvent(new Event("cork:compose")), 20))}>
          <span className="s-glyph">
            <Icon name="spark" size={12} />
          </span>
          <span className="s-row-text">
            <span className="s-row-name">New agent</span>
          </span>
        </button>
        {theirs.length > 0 && <div className="s-head">Teammates' agents</div>}
        {theirs.map(agentRow)}

        <div className="s-head">People</div>
        <div className="s-row static">
          <Face name={self.name} color={self.color} small />
          <span className="s-row-text">
            <span className="s-row-name">{self.name} (you)</span>
          </span>
        </div>
        {Object.entries(peers).map(([conn, peer]) => (
          <button key={conn} className={`s-row${following === conn ? " on" : ""}`} onPointerDown={(e) => e.button === 0 && follow(following === conn ? null : conn)} title="Follow: see what they see">
            <Face name={peer.name} color={peer.color} small following={following === conn} />
            <span className="s-row-text">
              <span className="s-row-name">{peer.name}</span>
              <span className="s-row-sub">{peer.presence?.view === "code" ? `in ${peer.presence.file?.split("/").pop() ?? "the code"}` : "watching the app"}</span>
            </span>
            <Icon name="eye" size={12} style={{ opacity: 0.5 }} />
          </button>
        ))}
        {elsewhere.map((t, i) => (
          <div key={`${t.user}-${i}`} className="s-row static" title={`${t.user} · ${t.agent ?? "agent"} in a terminal or editor`}>
            <Face name={t.user.split("@")[0]} color="#6f6f7a" small status="running" />
            <span className="s-row-text">
              <span className="s-row-name">
                {t.user.split("@")[0]} <span className="s-row-owner">· {t.agent ?? "agent"}</span>
              </span>
              <span className="s-row-sub">{[t.doing, t.path?.split("/").pop()].filter(Boolean).join(" ") || "working"}</span>
            </span>
          </div>
        ))}

        <div className="s-head">
          Projects
          <span className="spacer" />
          <button className="s-add" title="New project" onPointerDown={(e) => e.button === 0 && void goHome()}>
            <Icon name="plus" size={12} />
          </button>
        </div>
        {recent.slice(0, 8).map((dir) => (
          <button key={dir} className={`s-row project${dir === repo?.root ? " on" : ""}`} onPointerDown={(e) => e.button === 0 && dir !== repo?.root && void openRepo(dir)}>
            <span className="s-project-mark small">{(dir.split(/[\\/]/).pop() ?? "?")[0].toUpperCase()}</span>
            <span className="s-row-text">
              <span className="s-row-name">{dir.split(/[\\/]/).pop()}</span>
            </span>
            {dir === repo?.root && <span className="s-dot-live" />}
          </button>
        ))}
      </div>
    </aside>
  );
}

function Conversation() {
  const selected = useStore((s) => s.selected);
  const view = useStore((s) => (s.selected && s.selected !== "activity" ? s.agents[s.selected] : undefined));
  const peers = useStore((s) => s.peers);
  const width = useStore((s) => s.studio.chatWidth);
  const color = view ? agentColor(view, get()) : undefined;
  const owner = view?.remote ? (peers[view.remote]?.name ?? view.info.owner.name) : null;
  return (
    <section className="s-chat glass" style={{ width }}>
      <div className="s-chat-head">
        {selected === "activity" ? (
          <>
            <span className="s-glyph activity big">
              <Icon name="message" size={15} />
            </span>
            <div className="s-chat-title">
              <div>Between agents</div>
              <div className="sub">Every message, catch and finish, as it happens</div>
            </div>
          </>
        ) : view ? (
          <>
            <AgentFace agent={view.info} color={color!} />
            <div className="s-chat-title">
              <div>
                {view.info.name}
                {owner && <span className="muted"> · {owner}'s</span>}
              </div>
              <div className={`sub${busy(view.info.status) ? " live" : ""}`}>
                {statusLine(view)} · <ProviderLabel provider={view.info.provider} model={view.info.model} />
              </div>
            </div>
            <span className="spacer" />
            {!view.remote && busy(view.info.status) && (
              <button className="pill-btn" onPointerDown={(e) => e.button === 0 && void window.cork.stopAgent(view.info.id)}>
                <Icon name="stop" size={9} /> Stop
              </button>
            )}
            {!view.remote && !busy(view.info.status) && (
              <button
                className="glass-icon"
                title="Close this agent"
                onPointerDown={(e) => {
                  if (e.button !== 0) return;
                  void window.cork.removeAgent(view.info.id);
                  set({ selected: null });
                }}
              >
                <Icon name="trash" size={13} />
              </button>
            )}
          </>
        ) : (
          <>
            <span className="s-glyph big">
              <Icon name="spark" size={15} />
            </span>
            <div className="s-chat-title">
              <div>New agent</div>
              <div className="sub">It works with every other agent here, through Cork</div>
            </div>
          </>
        )}
      </div>
      <div className="s-chat-body">{selected === "activity" ? <ActivityFeed /> : view ? <Timeline view={view} /> : <Start />}</div>
      {selected !== "activity" && <Composer view={view} />}
      <div
        className="s-resize"
        onPointerDown={(e) => {
          const start = get().studio.chatWidth;
          beginResize(e, "x", (d) => studio({ chatWidth: Math.round(Math.max(300, Math.min(window.innerWidth * 0.5, start + d))) }));
        }}
      />
    </section>
  );
}

const SIDE_VIEWS: { id: NonNullable<StudioShape["codeSide"]>; icon: string; title: string }[] = [
  { id: "files", icon: "files", title: "Files" },
  { id: "search", icon: "search", title: "Search" },
  { id: "problems", icon: "problems", title: "Problems" },
  { id: "extensions", icon: "extensions", title: "Extensions" },
];

function CodeView() {
  const side = useStore((s) => s.studio.codeSide);
  const width = useStore((s) => s.studio.codeSideWidth);
  const problems = useStore((s) => s.problems.errors + s.problems.warnings);
  const last = useRef<NonNullable<StudioShape["codeSide"]>>(side ?? "files");
  if (side) last.current = side;
  return (
    <div className="s-code">
      <div className="s-code-rail">
        {SIDE_VIEWS.map((v) => (
          <button key={v.id} className={`glass-icon${side === v.id ? " on" : ""}`} title={v.title} onPointerDown={(e) => e.button === 0 && studio({ codeSide: side === v.id ? null : v.id })}>
            <Icon name={v.icon} size={16} />
            {v.id === "problems" && problems > 0 && <span className="s-mini-badge">{problems}</span>}
          </button>
        ))}
      </div>
      {side && (
        <div className="s-code-side" style={{ width }}>
          {SIDE_VIEWS.map((v) => (
            <div key={v.id} className="s-code-pane" style={{ display: v.id === side ? "flex" : "none" }}>
              {v.id === "files" ? <Explorer /> : v.id === "search" ? <SearchView /> : v.id === "problems" ? <ProblemsView /> : <ExtensionsView />}
            </div>
          ))}
          <div
            className="s-resize"
            onPointerDown={(e) => {
              const start = get().studio.codeSideWidth;
              beginResize(e, "x", (d) => studio({ codeSideWidth: Math.round(Math.max(180, Math.min(520, start + d))) }));
            }}
          />
        </div>
      )}
      <div className="s-code-editors">
        <EditorArea />
      </div>
    </div>
  );
}

function Stage() {
  const mode = useStore((s) => s.studio.mode);
  const followed = useStore((s) => (s.following ? s.peers[s.following] : undefined));
  // the code view stays mounted once opened, so its editors keep their place
  const codeSeen = useStore((s) => s.codeSeen || s.studio.mode === "code");
  useEffect(() => {
    if (mode === "code" && !get().codeSeen) set({ codeSeen: true });
  }, [mode]);
  return (
    <main className={`s-stage glass${followed ? " following" : ""}`} style={followed ? { ["--c" as string]: followed.color } : undefined}>
      {followed && (
        <div className="follow-banner" onPointerDown={() => follow(null)}>
          Following {followed.name}
          <span style={{ opacity: 0.8 }}>· Esc to stop</span>
        </div>
      )}
      <div className="s-pane" style={{ display: mode === "preview" ? "flex" : "none" }}>
        <PreviewView />
      </div>
      {codeSeen && (
        <div className="s-pane" style={{ display: mode === "code" ? "flex" : "none" }}>
          <CodeView />
        </div>
      )}
      {mode === "running" && (
        <div className="s-pane scroll">
          <RunningView />
        </div>
      )}
    </main>
  );
}

function SettingsSheet() {
  const open = useStore((s) => s.settingsOpen);
  if (!open) return null;
  return (
    <div className="sheet-scrim" onPointerDown={() => set({ settingsOpen: false })}>
      <div className="settings-sheet glass" onPointerDown={(e) => e.stopPropagation()} onKeyDown={(e) => e.key === "Escape" && set({ settingsOpen: false })}>
        <button className="glass-icon sheet-close" title="Close (Esc)" onPointerDown={(e) => e.button === 0 && set({ settingsOpen: false })}>
          <Icon name="x" size={13} />
        </button>
        <SettingsTab />
      </div>
    </div>
  );
}

function Ghost() {
  const drag = useStore((s) => s.drag);
  if (!drag) return null;
  return (
    <div className="drag-ghost" style={{ transform: `translate3d(${drag.x + 12}px, ${drag.y + 10}px, 0)` }}>
      {drag.item.label}
    </div>
  );
}

function ContextMenu() {
  const menu = useStore((s) => s.menu);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!menu) return;
    const close = (e: Event) => {
      if (e instanceof KeyboardEvent && e.key !== "Escape") return;
      if (e.type === "pointerdown" && box.current?.contains(e.target as Node)) return;
      set({ menu: null });
    };
    window.addEventListener("pointerdown", close, true);
    window.addEventListener("keydown", close, true);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("pointerdown", close, true);
      window.removeEventListener("keydown", close, true);
      window.removeEventListener("blur", close);
    };
  }, [menu]);
  useEffect(() => {
    const el = box.current;
    if (!el || !menu) return;
    const r = el.getBoundingClientRect();
    el.style.left = `${Math.min(menu.x, window.innerWidth - r.width - 6)}px`;
    el.style.top = `${Math.min(menu.y, window.innerHeight - r.height - 6)}px`;
  }, [menu]);
  if (!menu) return null;
  return (
    <div ref={box} className="context-menu glass" style={{ left: menu.x, top: menu.y }}>
      {menu.items.map((item, i) =>
        item === "-" ? (
          <div key={i} className="menu-sep" />
        ) : (
          <button
            key={i}
            className={`menu-item${item.danger ? " danger" : ""}`}
            disabled={item.disabled}
            onPointerDown={(e) => {
              if (e.button !== 0 && e.button !== 2) return;
              set({ menu: null });
              item.run();
            }}
          >
            <span>{item.label}</span>
            {item.hint && <kbd>{item.hint}</kbd>}
          </button>
        ),
      )}
    </div>
  );
}

export function Studio() {
  const sidebar = useStore((s) => s.studio.sidebar);
  const chat = useStore((s) => s.studio.chat);
  const following = useStore((s) => s.following);
  const followed = useStore((s) => (s.following ? s.peers[s.following] : undefined));
  useEffect(() => {
    if (following && !followed) set({ following: null });
  }, [following, followed]);
  return (
    <div className="studio">
      <div className="ambient" aria-hidden />
      <TitleBar />
      <div className="s-body">
        {sidebar && <Sidebar />}
        {chat && <Conversation />}
        <Stage />
      </div>
      <SettingsSheet />
      <Ghost />
      <ContextMenu />
    </div>
  );
}
