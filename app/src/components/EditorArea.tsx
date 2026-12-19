// The middle: editor groups, split any way, each with its own tabs. A tab
// is selected on press and dragged by moving: to reorder, into another
// group, or to a group's edge to split it. Files, the running app, agents
// and settings are all tabs.
import { Fragment, memo, useEffect, useRef } from "react";

import { showPreview } from "../actions";
import { beginDrag, beginResize } from "../dnd";
import { activateTab, closeOthers, closeTab, focusGroup, type Group, type Node, pinTab, resizeSplit, splitWith, type Tab } from "../layout";
import { agentColor, get, showMenu, useStore } from "../store";
import { releaseClosed, save } from "../vscode/editors";
import { iconClasses } from "../vscode/looks";
import { AgentTab } from "./Agents";
import { AgentFace, Icon } from "./bits";
import { CodeEditor } from "./CodeEditor";
import { ExtensionPage } from "./Extensions";
import { PreviewView } from "./Preview";
import { SettingsTab } from "./SettingsTab";

export function EditorArea() {
  const root = useStore((s) => s.editors.root);
  const editors = useStore((s) => s.editors);
  useEffect(() => releaseClosed(), [editors]);
  return (
    <div className="editor-area">
      <NodeView node={root} />
    </div>
  );
}

const NodeView = memo(function NodeView({ node }: { node: Node }) {
  const box = useRef<HTMLDivElement>(null);
  if (node.kind === "group") return <GroupView group={node.group} />;
  const row = node.dir === "row";
  return (
    <div ref={box} className={`split ${row ? "row" : "column"}`}>
      {node.children.map((child, i) => (
        <Fragment key={child.kind === "group" ? child.group.id : child.id}>
          {i > 0 && (
            <div
              className={`sash ${row ? "x" : "y"}`}
              onPointerDown={(e) => {
                const total = row ? box.current!.clientWidth : box.current!.clientHeight;
                const start = node.sizes.slice();
                beginResize(e, row ? "x" : "y", (delta) => {
                  const d = delta / total;
                  const a = Math.max(0.08, Math.min(start[i - 1] + start[i] - 0.08, start[i - 1] + d));
                  const sizes = start.slice();
                  sizes[i] = start[i - 1] + start[i] - a;
                  sizes[i - 1] = a;
                  resizeSplit(node.id, sizes);
                });
              }}
              onDoubleClick={() => resizeSplit(node.id, node.sizes.map(() => 1 / node.sizes.length))}
            />
          )}
          <div className="split-cell" style={{ flex: `${node.sizes[i] ?? 1} 1 0` }}>
            <NodeView node={child} />
          </div>
        </Fragment>
      ))}
    </div>
  );
});

function tabLabel(tab: Tab, s = get()): string {
  switch (tab.kind) {
    case "file":
      return tab.path.split("/").pop() ?? tab.path;
    case "preview":
      return s.preview.state === "running" || s.preview.state === "starting" ? s.preview.target.label : "Preview";
    case "settings":
      return "Settings";
    case "agent":
      return s.agents[tab.agentId]?.info.name ?? "Agent";
    case "extension":
      return tab.extensionId.split(".").pop() ?? "Extension";
  }
}

function TabIcon({ tab }: { tab: Tab }) {
  const root = useStore((s) => s.repo?.root ?? "");
  useStore((s) => s.icons);
  const agent = useStore((s) => (tab.kind === "agent" ? s.agents[tab.agentId] : undefined));
  if (tab.kind === "file") return <span className={`ficon show-file-icons ${iconClasses(root, tab.path, false)}`} />;
  if (tab.kind === "agent" && agent) return <AgentFace agent={agent.info} color={agentColor(agent, get())} small />;
  return <Icon name={tab.kind === "preview" ? "play" : tab.kind === "settings" ? "gear" : "spark"} size={12} style={{ color: tab.kind === "preview" ? "var(--brand)" : "var(--text-2)" }} />;
}

function tabMenu(e: React.MouseEvent, group: Group, tab: Tab) {
  showMenu(e, [
    { label: "Close", hint: "⌘W", run: () => closeTab(group.id, tab.id) },
    { label: "Close Others", run: () => closeOthers(group.id, tab.id), disabled: group.tabs.length < 2 },
    "-",
    { label: "Split Right", hint: "⌘\\", run: () => splitWith(tab, group.id, "right") },
    { label: "Split Down", run: () => splitWith(tab, group.id, "bottom") },
    ...(tab.kind === "file"
      ? ([
          "-",
          { label: "Keep Open", run: () => pinTab(tab.id), disabled: !tab.preview },
          { label: "Copy Path", run: () => navigator.clipboard.writeText(tab.path) },
          { label: "Reveal in Finder", run: () => window.cork.reveal(tab.path) },
        ] as const)
      : []),
  ]);
}

function TabView({ group, tab, active }: { group: Group; tab: Tab; active: boolean }) {
  const dirty = useStore((s) => (tab.kind === "file" ? Boolean(s.dirty[tab.path]) : false));
  const label = useStore((s) => tabLabel(tab, s));
  const preview = tab.kind === "file" && tab.preview;
  const running = useStore((s) => tab.kind === "preview" && s.preview.state === "running");
  return (
    <div
      data-tab={tab.id}
      className={`tab${active ? " on" : ""}${preview ? " transient" : ""}${dirty ? " dirty" : ""}`}
      title={tab.kind === "file" ? tab.path : label}
      onPointerDown={(e) => {
        if (e.button === 1) return;
        if (e.button !== 0) return;
        activateTab(group.id, tab.id);
        beginDrag(e, { kind: "tab", tab, from: group.id, label });
      }}
      onAuxClick={(e) => e.button === 1 && closeTab(group.id, tab.id)}
      onDoubleClick={() => pinTab(tab.id)}
      onContextMenu={(e) => tabMenu(e, group, tab)}
    >
      <TabIcon tab={tab} />
      <span className="tab-name">{label}</span>
      {running && <span className="live-dot" />}
      <span
        className="tab-x"
        onPointerDown={(e) => e.stopPropagation()}
        onClick={(e) => {
          e.stopPropagation();
          closeTab(group.id, tab.id);
        }}
      >
        <span className="dot" />
        <Icon name="x" size={10} />
      </span>
    </div>
  );
}

function Breadcrumbs({ path }: { path: string }) {
  const root = useStore((s) => s.repo?.root ?? "");
  useStore((s) => s.icons);
  const parts = path.split("/");
  return (
    <div className="crumbs">
      {parts.map((part, i) => (
        <Fragment key={i}>
          {i > 0 && <Icon name="chevron" size={10} style={{ opacity: 0.5 }} />}
          <span className="crumb">
            {i === parts.length - 1 && <span className={`ficon show-file-icons ${iconClasses(root, path, false)}`} />}
            {part}
          </span>
        </Fragment>
      ))}
    </div>
  );
}

function GroupView({ group }: { group: Group }) {
  const focused = useStore((s) => s.editors.focused === group.id);
  const engine = useStore((s) => s.engine);
  const drag = useStore((s) => s.drag);
  const active = group.tabs.find((t) => t.id === group.active) ?? null;
  const files = group.tabs.filter((t): t is Extract<Tab, { kind: "file" }> => t.kind === "file");
  const shownFile = active?.kind === "file" ? active.path : null;
  const lastFile = useRef<string | null>(null);
  if (shownFile) lastFile.current = shownFile;
  if (lastFile.current && !files.some((f) => f.path === lastFile.current)) lastFile.current = files[0]?.path ?? null;
  const hasPreview = group.tabs.some((t) => t.kind === "preview");
  const tabsTarget = drag?.target?.kind === "tabs" && drag.target.group === group.id ? drag.target : null;
  const bodyTarget = drag?.target?.kind === "group" && drag.target.group === group.id ? drag.target : null;
  const strip = useRef<HTMLDivElement>(null);

  // the active tab, kept in view
  useEffect(() => {
    strip.current?.querySelector<HTMLElement>(".tab.on")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [group.active]);

  return (
    <div className={`group${focused ? " focused" : ""}`} onPointerDownCapture={() => focusGroup(group.id)}>
      <div className="tabs-bar">
        <div ref={strip} className="tabs" data-drop="tabs" data-group={group.id}>
          {group.tabs.map((tab) => (
            <TabView key={tab.id} group={group} tab={tab} active={tab.id === group.active} />
          ))}
          {tabsTarget && <div className="insert-mark" style={{ left: tabsTarget.x - (strip.current?.getBoundingClientRect().left ?? 0) + (strip.current?.scrollLeft ?? 0) - 1 }} />}
        </div>
        <div className="group-actions">
          {active?.kind === "file" && (
            <button className="icon-btn" title="Split right (⌘\)" onClick={() => splitWith(active, group.id, "right")}>
              <Icon name="split" size={13} />
            </button>
          )}
          {active && (
            <button className="icon-btn" title="More" onClick={(e) => tabMenu(e, group, active)}>
              <Icon name="more" size={13} />
            </button>
          )}
        </div>
      </div>
      {active?.kind === "file" && <Breadcrumbs path={active.path} />}
      <div className="group-body" data-drop="group" data-group={group.id}>
        {engine && lastFile.current && (
          <div className="pane" style={{ display: active?.kind === "file" ? "block" : "none" }}>
            <CodeEditor groupId={group.id} path={lastFile.current} focused={focused && active?.kind === "file"} />
          </div>
        )}
        {!engine && active?.kind === "file" && <div className="pane loading-editor" />}
        {hasPreview && (
          <div className="pane flex" style={{ display: active?.kind === "preview" ? "flex" : "none" }}>
            <PreviewView />
          </div>
        )}
        {active?.kind === "settings" && (
          <div className="pane scroll">
            <SettingsTab />
          </div>
        )}
        {active?.kind === "agent" && (
          <div className="pane flex">
            <AgentTab agentId={active.agentId} />
          </div>
        )}
        {active?.kind === "extension" && (
          <div className="pane scroll">
            <ExtensionPage id={active.extensionId} />
          </div>
        )}
        {!active && <Watermark />}
        {bodyTarget && <div className={`drop-zone ${bodyTarget.edge}`} />}
      </div>
    </div>
  );
}

function Watermark() {
  const keys = window.cork.platform === "darwin" ? { mod: "⌘", alt: "⌥", shift: "⇧" } : { mod: "Ctrl+", alt: "Alt+", shift: "Shift+" };
  const rows: [string, string, () => void][] = [
    ["Find a file", `${keys.mod}P`, () => window.dispatchEvent(new CustomEvent("cork:palette", { detail: "" }))],
    ["Run a command", `${keys.shift}${keys.mod}P`, () => window.dispatchEvent(new CustomEvent("cork:palette", { detail: ">" }))],
    ["Run the app", `${keys.mod}${keys.alt}R`, () => showPreview()],
    ["New agent", `${keys.mod}N`, () => window.dispatchEvent(new Event("cork:compose"))],
  ];
  return (
    <div className="watermark">
      <svg className="mark" viewBox="0 0 64 64" width="64" height="64" aria-hidden>
        <path d="M22 10h20l4 44H18z" fill="currentColor" />
      </svg>
      <div className="shortcuts">
        {rows.map(([label, key, run]) => (
          <button key={label} className="shortcut" onPointerDown={(e) => e.button === 0 && run()}>
            <span>{label}</span>
            <kbd>{key}</kbd>
          </button>
        ))}
      </div>
    </div>
  );
}

/** ⌘S: the focused group's file. */
export function saveFocused(): void {
  const s = get();
  const all: Group[] = [];
  const walk = (n: Node) => (n.kind === "group" ? all.push(n.group) : n.children.forEach(walk));
  walk(s.editors.root);
  const g = all.find((x) => x.id === s.editors.focused);
  const tab = g?.tabs.find((t) => t.id === g.active);
  if (tab?.kind === "file") {
    pinTab(tab.id);
    void save(tab.path);
  }
}
