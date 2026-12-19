// The smaller views: People (who is here, with their agents, and teammates
// working elsewhere), Search across the repo, Problems from every language
// and extension, and the running app's output.
import { Fragment, useEffect, useRef, useState } from "react";
import { getService, IMarkerService } from "@codingame/monaco-vscode-api";
import { MarkerSeverity, type IMarker } from "@codingame/monaco-vscode-api/vscode/vs/platform/markers/common/markers";

import { shortName } from "../../shared/types";
import { follow, runPreview } from "../actions";
import { openTab } from "../layout";
import { agentColor, type AgentView, busy, get, set, useMe, useStore } from "../store";
import { openAt, pathOf } from "../vscode/editors";
import { iconClasses } from "../vscode/looks";
import { AgentFace, Face, Icon } from "./bits";

/* ---------------------------------------------------------------- people */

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
    <div
      className={`person agent-row${selected === view.info.id ? " on" : ""}`}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        set({ selected: view.info.id });
        openTab({ id: `agent:${view.info.id}`, kind: "agent", agentId: view.info.id });
      }}
    >
      <AgentFace agent={view.info} color={color} small />
      <div className="who">
        <div className="name">{view.info.name}</div>
        <div className="doing">{doing(view)}</div>
      </div>
      {busy(view.info.status) && <span className="spin small" />}
    </div>
  );
}

function colorOf(uid: string): string {
  const peer = Object.values(get().peers).find((p) => p.peer.email === uid);
  if (peer) return peer.color;
  let hash = 0;
  for (const ch of uid) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
  return ["#7C5CFF", "#FF5C8A", "#18A0FB", "#14AE5C", "#FF8A00", "#E2B203", "#00B8D9", "#F24822"][hash % 8];
}

export function PeopleView() {
  const agents = useStore((s) => s.agents);
  const peers = useStore((s) => s.peers);
  const teammates = useStore((s) => s.teammates);
  const following = useStore((s) => s.following);
  const settings = useStore((s) => s.settings);
  const live = useStore((s) => s.live.state);
  const self = useMe();
  const state = get();
  const mine = Object.values(agents).filter((a) => !a.remote);
  const inApp = new Set(Object.values(peers).map((p) => p.peer.email.toLowerCase()));
  const elsewhere = teammates.filter((t) => t.online && !inApp.has(t.user.toLowerCase()));

  return (
    <div className="people-view">
      <div className="person">
        <Face name={self.name} color={self.color} small />
        <div className="who">
          <div className="name">{self.name} (you)</div>
          <div className="doing">{live === "live" ? "live" : "just you"}</div>
        </div>
      </div>
      {mine.map((view) => (
        <AgentRow key={view.info.id} view={view} color={settings?.color ?? view.info.owner.color} />
      ))}
      {Object.entries(peers).map(([conn, peer]) => {
        const theirs = Object.values(agents).filter((a) => a.remote === conn);
        const where = peer.presence?.view === "code" ? peer.presence.file?.split("/").pop() : peer.presence?.route;
        return (
          <Fragment key={conn}>
            <div className={`person${following === conn ? " on" : ""}`} onPointerDown={(e) => e.button === 0 && follow(following === conn ? null : conn)} title="Follow: see what they see">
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
          </Fragment>
        );
      })}
      {elsewhere.length > 0 && (
        <>
          <div className="list-head">In a terminal or another editor</div>
          {elsewhere.map((t, i) => (
            <div key={`${t.user}-${t.agent}-${i}`} className="person" title={`${t.user}${t.model ? ` · ${t.model}` : ""}`} onPointerDown={(e) => e.button === 0 && t.path && openTab({ id: `file:${t.path}`, kind: "file", path: t.path, preview: true })}>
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
      {live !== "live" && <p className="muted pad">Signed in to Cork, everyone with this repo open shows up here with their agents, and you can follow them.</p>}
    </div>
  );
}

/* ---------------------------------------------------------------- search */

type Hit = { path: string; line: number; text: string };

export function SearchView() {
  const [query, setQuery] = useState("");
  const [flags, setFlags] = useState({ caseSensitive: false, word: false, regex: false });
  const [hits, setHits] = useState<Hit[] | null>(null);
  const [busyNow, setBusy] = useState(false);
  const root = useStore((s) => s.repo?.root ?? "");
  const input = useRef<HTMLInputElement>(null);
  useStore((s) => s.icons);

  useEffect(() => {
    const focus = () => input.current?.focus();
    window.addEventListener("cork:focus-search", focus);
    return () => window.removeEventListener("cork:focus-search", focus);
  }, []);

  useEffect(() => {
    const text = query;
    if (!text.trim()) {
      setHits(null);
      return;
    }
    setBusy(true);
    const timer = window.setTimeout(() => {
      void window.cork.search(text, flags).then(
        (rows) => {
          setHits(rows);
          setBusy(false);
        },
        () => setBusy(false),
      );
    }, 180);
    return () => window.clearTimeout(timer);
  }, [query, flags]);

  const byFile = new Map<string, Hit[]>();
  for (const h of hits ?? []) byFile.set(h.path, [...(byFile.get(h.path) ?? []), h]);

  return (
    <div className="search-view">
      <div className="view-search">
        <Icon name="search" size={13} />
        <input ref={input} placeholder="Search the repo" value={query} onChange={(e) => setQuery(e.target.value)} spellCheck={false} />
        {busyNow && <span className="spin small" />}
        <button className={`flag${flags.caseSensitive ? " on" : ""}`} title="Match case" onClick={() => setFlags((f) => ({ ...f, caseSensitive: !f.caseSensitive }))}>
          Aa
        </button>
        <button className={`flag${flags.word ? " on" : ""}`} title="Whole word" onClick={() => setFlags((f) => ({ ...f, word: !f.word }))}>
          ab
        </button>
        <button className={`flag${flags.regex ? " on" : ""}`} title="Regular expression" onClick={() => setFlags((f) => ({ ...f, regex: !f.regex }))}>
          .*
        </button>
      </div>
      {hits && (
        <div className="muted pad-x">
          {hits.length >= 2000 ? "2000+" : hits.length} results in {byFile.size} files
        </div>
      )}
      <div className="search-results show-file-icons">
        {[...byFile.entries()].map(([path, rows]) => (
          <div key={path}>
            <div className="hit-file" onPointerDown={(e) => e.button === 0 && void openAt(path, rows[0].line)}>
              <span className={`ficon ${iconClasses(root, path, false)}`} />
              <span>{path.split("/").pop()}</span>
              <span className="muted">{path.split("/").slice(0, -1).join("/")}</span>
              <span className="tag">{rows.length}</span>
            </div>
            {rows.slice(0, 50).map((h) => (
              <div key={`${h.line}`} className="hit" onPointerDown={(e) => e.button === 0 && void openAt(path, h.line)}>
                <span className="hit-line">{h.line}</span>
                <Highlight text={h.text} query={query} flags={flags} />
              </div>
            ))}
          </div>
        ))}
      </div>
    </div>
  );
}

function Highlight({ text, query, flags }: { text: string; query: string; flags: { caseSensitive: boolean; word: boolean; regex: boolean } }) {
  const trimmed = text.trimStart();
  let re: RegExp | null = null;
  try {
    const source = flags.regex ? query : query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    re = new RegExp(flags.word ? `\\b${source}\\b` : source, flags.caseSensitive ? "" : "i");
  } catch {
    re = null;
  }
  const m = re ? re.exec(trimmed) : null;
  if (!m) return <span className="hit-text">{trimmed.slice(0, 200)}</span>;
  const start = Math.max(0, m.index - 40);
  return (
    <span className="hit-text">
      {start > 0 && "…"}
      {trimmed.slice(start, m.index)}
      <mark>{m[0]}</mark>
      {trimmed.slice(m.index + m[0].length, m.index + m[0].length + 160)}
    </span>
  );
}

/* ---------------------------------------------------------------- problems */

export function useProblems(): void {
  const engine = useStore((s) => s.engine);
  useEffect(() => {
    if (!engine) return;
    let off: { dispose(): void } | null = null;
    void getService(IMarkerService).then((markers) => {
      const count = () => {
        const stats = markers.getStatistics();
        set({ problems: { errors: stats.errors, warnings: stats.warnings } });
      };
      count();
      off = markers.onMarkerChanged(count);
    });
    return () => off?.dispose();
  }, [engine]);
}

export function ProblemsView() {
  const engine = useStore((s) => s.engine);
  const total = useStore((s) => s.problems.errors + s.problems.warnings);
  const root = useStore((s) => s.repo?.root ?? "");
  const [rows, setRows] = useState<IMarker[]>([]);
  useStore((s) => s.icons);
  useEffect(() => {
    if (!engine) return;
    void getService(IMarkerService).then((markers) => setRows(markers.read({ severities: MarkerSeverity.Error | MarkerSeverity.Warning | MarkerSeverity.Info }).slice(0, 2000)));
  }, [engine, total]);
  const byFile = new Map<string, IMarker[]>();
  for (const m of rows) {
    const path = pathOf(m.resource as never);
    byFile.set(path, [...(byFile.get(path) ?? []), m]);
  }
  if (!rows.length) return <div className="muted pad">No problems in the open files.</div>;
  return (
    <div className="problems show-file-icons">
      {[...byFile.entries()].map(([path, list]) => (
        <div key={path}>
          <div className="hit-file">
            <span className={`ficon ${iconClasses(root, path, false)}`} />
            <span>{path.split("/").pop()}</span>
            <span className="muted">{path.split("/").slice(0, -1).join("/")}</span>
            <span className="tag">{list.length}</span>
          </div>
          {list.map((m, i) => (
            <div key={i} className="hit" onPointerDown={(e) => e.button === 0 && void openAt(path, m.startLineNumber, m.startColumn)}>
              <Icon name={m.severity === MarkerSeverity.Error ? "problems" : "alert"} size={12} style={{ color: m.severity === MarkerSeverity.Error ? "var(--bad)" : "var(--warn)" }} />
              <span className="hit-text">{m.message}</span>
              <span className="muted">
                {m.source ? `${m.source} ` : ""}[{m.startLineNumber}, {m.startColumn}]
              </span>
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}

/* ---------------------------------------------------------------- the running app */

export function OutputView() {
  const preview = useStore((s) => s.preview);
  const box = useRef<HTMLPreElement>(null);
  const log = preview.state === "idle" ? "" : preview.log;
  useEffect(() => {
    const el = box.current;
    if (el && el.scrollHeight - el.scrollTop - el.clientHeight < 80) el.scrollTop = el.scrollHeight;
  }, [log]);
  if (preview.state === "idle")
    return (
      <div className="muted pad">
        Nothing running.{" "}
        <button className="link" onClick={() => void runPreview()}>
          Run the app
        </button>
      </div>
    );
  return (
    <pre ref={box} className="output">
      <span className="output-head">
        {preview.target.label} · {preview.state}
      </span>
      {"\n"}
      {log}
    </pre>
  );
}
