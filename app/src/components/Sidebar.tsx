import { memo, useMemo, useState } from "react";

import { shortName, type FileEntry } from "../../shared/types";
import { follow, openFile } from "../actions";
import { agentColor, type AgentView, busy, get, set, type State, useMe, useStore } from "../store";
import { AgentFace, Face, Icon } from "./bits";

export function Sidebar() {
  return (
    <aside className="left">
      <People />
      <Files />
    </aside>
  );
}

function doing(view: AgentView): string {
  const where = view.typing?.file ?? view.info.file;
  switch (view.info.status) {
    case "typing":
      return where ? `writing ${where.split("/").pop()}` : "writing";
    case "running":
      return where ? `working in ${where.split("/").pop()}` : "running a tool";
    case "thinking":
    case "starting":
      return "thinking";
    case "error":
      return "needs you";
    default:
      return view.info.task || "idle";
  }
}

function AgentRow({ view, color }: { view: AgentView; color: string }) {
  const selected = useStore((s) => s.selected);
  return (
    <div className={`agent-row${selected === view.info.id ? " on" : ""}`} onClick={() => set({ selected: view.info.id })}>
      <AgentFace agent={view.info} color={color} small />
      <div className="who">
        <div className="name">{view.info.name}</div>
        <div className="doing">{doing(view)}</div>
      </div>
      {busy(view.info.status) && view.info.file && (
        <button
          className="btn ghost icon"
          title={`Open ${view.info.file}`}
          onClick={(e) => {
            e.stopPropagation();
            openFile(view.info.file!);
          }}
        >
          <Icon name="code" size={12} />
        </button>
      )}
    </div>
  );
}

function People() {
  const agents = useStore((s) => s.agents);
  const peers = useStore((s) => s.peers);
  const teammates = useStore((s) => s.teammates);
  const following = useStore((s) => s.following);
  const self = useMe();
  const settings = useStore((s) => s.settings);
  const state = get();

  const mine = Object.values(agents).filter((a) => !a.remote);
  const inApp = new Set(Object.values(peers).map((p) => p.peer.email.toLowerCase()));
  const elsewhere = teammates.filter((t) => t.online && !inApp.has(t.user.toLowerCase()));

  return (
    <>
      <div className="section-head">
        People
        <span className="spacer" />
        <span className="tag">{1 + Object.keys(peers).length}</span>
      </div>
      <div className="people">
        <div className="person">
          <Face name={self.name} color={self.color} small />
          <div className="who">
            <div className="name">{self.name} (you)</div>
          </div>
        </div>
        {mine.map((view) => (
          <AgentRow key={view.info.id} view={view} color={settings?.color ?? view.info.owner.color} />
        ))}
        {Object.entries(peers).map(([conn, peer]) => {
          const theirs = Object.values(agents).filter((a) => a.remote === conn);
          const where = peer.presence?.view === "code" ? peer.presence.file?.split("/").pop() : peer.presence?.route;
          return (
            <div key={conn}>
              <div className={`person${following === conn ? " on" : ""}`} onClick={() => follow(following === conn ? null : conn)} title="Follow">
                <Face name={peer.name} color={peer.color} small following={following === conn} />
                <div className="who">
                  <div className="name">{peer.name}</div>
                  <div className="doing">{where ? `on ${where}` : "here"}</div>
                </div>
                <Icon name="eye" size={12} style={{ color: "var(--text-3)" }} />
              </div>
              {theirs.map((view) => (
                <AgentRow key={view.info.id} view={view} color={agentColor(view, state)} />
              ))}
            </div>
          );
        })}
        {elsewhere.length > 0 && (
          <>
            <div className="section-head" style={{ paddingLeft: 8, height: 26 }}>
              In a terminal or IDE
            </div>
            {elsewhere.map((t, i) => (
              <div key={`${t.user}-${t.agent}-${i}`} className="person" title={`${t.user}${t.model ? ` · ${t.model}` : ""}`}>
                <Face name={shortName(t.user)} color={colorOf(t.user)} small status="running" />
                <div className="who">
                  <div className="name">
                    {shortName(t.user)}
                    <span className="muted"> · {t.agent ?? "agent"}</span>
                  </div>
                  <div className="doing">{[t.doing, t.path?.split("/").pop()].filter(Boolean).join(" ") || "working"}</div>
                </div>
              </div>
            ))}
          </>
        )}
      </div>
    </>
  );
}

function colorOf(uid: string): string {
  const s = get();
  const peer = Object.values(s.peers).find((p) => p.peer.email === uid);
  if (peer) return peer.color;
  let hash = 0;
  for (const ch of uid) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
  return ["#7C5CFF", "#FF5C8A", "#18A0FB", "#14AE5C", "#FF8A00", "#E2B203", "#00B8D9", "#F24822"][hash % 8];
}

type Node = { name: string; path: string; dir: boolean; children: Node[] };

function buildTree(files: FileEntry[]): Node {
  const root: Node = { name: "", path: "", dir: true, children: [] };
  const dirs = new Map<string, Node>([["", root]]);
  for (const file of files) {
    const parts = file.path.split("/");
    let parent = root;
    for (let i = 0; i < parts.length - 1; i += 1) {
      const path = parts.slice(0, i + 1).join("/");
      let dir = dirs.get(path);
      if (!dir) {
        dir = { name: parts[i], path, dir: true, children: [] };
        dirs.set(path, dir);
        parent.children.push(dir);
      }
      parent = dir;
    }
    parent.children.push({ name: parts[parts.length - 1], path: file.path, dir: false, children: [] });
  }
  const sort = (node: Node) => {
    node.children.sort((a, b) => (a.dir === b.dir ? a.name.localeCompare(b.name) : a.dir ? -1 : 1));
    node.children.forEach(sort);
  };
  sort(root);
  return root;
}

/** Who is in each file now: agents working there and people looking at it. */
function marksOf(s: State): Map<string, Array<{ color: string; live: boolean }>> {
  const marks = new Map<string, Array<{ color: string; live: boolean }>>();
  const add = (file: string | undefined, color: string, live: boolean) => {
    if (!file) return;
    const parts = file.split("/");
    for (let i = 1; i <= parts.length; i += 1) {
      const key = parts.slice(0, i).join("/");
      const list = marks.get(key) ?? [];
      if (!list.some((m) => m.color === color)) list.push({ color, live });
      marks.set(key, list);
    }
  };
  for (const view of Object.values(s.agents)) if (busy(view.info.status)) add(view.typing?.file ?? view.info.file, agentColor(view, s), view.info.status === "typing");
  for (const peer of Object.values(s.peers)) if (peer.presence?.view === "code") add(peer.presence.file, peer.color, false);
  return marks;
}

function Files() {
  const files = useStore((s) => s.files);
  const active = useStore((s) => s.active);
  const agents = useStore((s) => s.agents);
  const peers = useStore((s) => s.peers);
  const [filter, setFilter] = useState("");
  const [open, setOpen] = useState<Set<string>>(() => new Set());
  const tree = useMemo(() => buildTree(files), [files]);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const marks = useMemo(() => marksOf(get()), [agents, peers]);

  const hits = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return null;
    return files
      .filter((f) => f.path.toLowerCase().includes(q))
      .sort((a, b) => a.path.length - b.path.length)
      .slice(0, 300);
  }, [files, filter]);

  const toggle = (path: string) => {
    const next = new Set(open);
    if (next.has(path)) next.delete(path);
    else next.add(path);
    setOpen(next);
  };

  return (
    <>
      <div className="section-head">
        Files
        <span className="spacer" />
        <span className="tag">{files.length.toLocaleString()}</span>
      </div>
      <input className="filter" placeholder="Find a file" value={filter} onChange={(e) => setFilter(e.target.value)} spellCheck={false} />
      <div className="tree">
        {hits
          ? hits.map((f) => <Row key={f.path} node={{ name: f.path, path: f.path, dir: false, children: [] }} depth={0} active={active === f.path} marks={marks.get(f.path)} onOpen={() => openFile(f.path)} />)
          : tree.children.map((node) => <Branch key={node.path} node={node} depth={0} open={open} toggle={toggle} active={active} marks={marks} />)}
      </div>
    </>
  );
}

function Branch({ node, depth, open, toggle, active, marks }: { node: Node; depth: number; open: Set<string>; toggle: (p: string) => void; active: string | null; marks: Map<string, Array<{ color: string; live: boolean }>> }) {
  const isOpen = open.has(node.path);
  return (
    <>
      <Row node={node} depth={depth} open={isOpen} active={active === node.path} marks={marks.get(node.path)} onOpen={() => (node.dir ? toggle(node.path) : openFile(node.path))} />
      {node.dir && isOpen && node.children.map((child) => <Branch key={child.path} node={child} depth={depth + 1} open={open} toggle={toggle} active={active} marks={marks} />)}
    </>
  );
}

const Row = memo(function Row({ node, depth, open, active, marks, onOpen }: { node: Node; depth: number; open?: boolean; active: boolean; marks?: Array<{ color: string; live: boolean }>; onOpen: () => void }) {
  return (
    <div className={`tree-row${active ? " on" : ""}`} style={{ paddingLeft: 8 + depth * 12 }} onClick={onOpen} title={node.path}>
      {node.dir ? <Icon name="chevron" size={12} style={{ color: "var(--text-3)", transform: open ? "rotate(90deg)" : undefined, transition: "transform 120ms" }} /> : <span style={{ width: 12 }} />}
      <span className="label">{node.name}</span>
      {marks && (
        <span className="marks">
          {marks.slice(0, 4).map((m, i) => (
            <span key={i} className={`mark${m.live ? " live" : ""}`} style={{ ["--c" as string]: m.color }} />
          ))}
        </span>
      )}
    </div>
  );
});
