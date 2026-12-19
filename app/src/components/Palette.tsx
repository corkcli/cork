// ⌘K: anything in one box. Files, people to follow, agents, commands, repos.
import { useEffect, useMemo, useRef, useState } from "react";

import { follow, openFile, openRepo, runPreview } from "../actions";
import { get, set, useStore } from "../store";
import { Icon } from "./bits";

type Hit = { key: string; label: string; hint?: string; group: string; icon: string; run: () => void; score: number };

/** A subsequence match, scored for runs and for hitting the file name. */
function score(query: string, text: string): number {
  if (!query) return 1;
  const q = query.toLowerCase();
  const t = text.toLowerCase();
  const direct = t.indexOf(q);
  if (direct >= 0) return 1000 - direct + (t.lastIndexOf("/") < direct ? 500 : 0) - t.length * 0.1;
  let at = 0;
  let total = 0;
  let run = 0;
  for (const ch of q) {
    const found = t.indexOf(ch, at);
    if (found < 0) return 0;
    run = found === at ? run + 1 : 0;
    total += 1 + run * 2;
    at = found + 1;
  }
  return total - t.length * 0.05;
}

export function Palette() {
  const files = useStore((s) => s.files);
  const peers = useStore((s) => s.peers);
  const agents = useStore((s) => s.agents);
  const recent = useStore((s) => s.recent);
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.focus(), []);

  const close = () => set({ palette: false });

  const hits = useMemo(() => {
    const q = query.trim();
    const all: Hit[] = [];
    const add = (hit: Omit<Hit, "score">, text = hit.label) => {
      const s = score(q, text);
      if (s > 0) all.push({ ...hit, score: s });
    };
    add({ key: "c:new", label: "New agent", group: "Command", icon: "spark", run: () => (set({ selected: null }), window.dispatchEvent(new Event("cork:compose"))) });
    add({ key: "c:preview", label: "Show the preview", group: "Command", icon: "eye", run: () => set({ view: "preview" }) });
    add({ key: "c:code", label: "Show the code", group: "Command", icon: "code", run: () => set({ view: "code" }) });
    add({ key: "c:run", label: "Run the app", group: "Command", icon: "play", run: () => void runPreview() });
    add({ key: "c:stop", label: "Stop the app", group: "Command", icon: "stop", run: () => void window.cork.stopPreview() });
    add({ key: "c:open", label: "Open another repo…", group: "Command", icon: "folder", run: () => void openRepo() });
    add({ key: "c:settings", label: "Settings", group: "Command", icon: "gear", run: () => set({ settingsOpen: true }) });
    for (const [conn, peer] of Object.entries(peers)) add({ key: `p:${conn}`, label: `Follow ${peer.name}`, group: "Person", icon: "eye", run: () => follow(conn) });
    for (const view of Object.values(agents))
      add({ key: `a:${view.info.id}`, label: view.info.name, hint: view.info.task, group: view.remote ? "Teammate's agent" : "Your agent", icon: "spark", run: () => set({ selected: view.info.id }) }, `${view.info.name} ${view.info.task}`);
    for (const dir of recent) if (dir !== get().repo?.root) add({ key: `r:${dir}`, label: dir.split(/[\\/]/).pop() ?? dir, hint: dir, group: "Repo", icon: "folder", run: () => void openRepo(dir) }, dir);
    if (q) {
      const fileHits: Hit[] = [];
      for (const f of files) {
        const s = score(q, f.path);
        if (s > 0) fileHits.push({ key: `f:${f.path}`, label: f.path.split("/").pop() ?? f.path, hint: f.path, group: "File", icon: "file", run: () => openFile(f.path), score: s });
      }
      fileHits.sort((a, b) => b.score - a.score);
      all.push(...fileHits.slice(0, 60));
    }
    return all.sort((a, b) => b.score - a.score).slice(0, 80);
  }, [query, files, peers, agents, recent]);

  useEffect(() => setIndex(0), [query]);

  return (
    <div className="scrim" onMouseDown={close}>
      <div className="palette" onMouseDown={(e) => e.stopPropagation()}>
        <input
          ref={input}
          value={query}
          placeholder="Files, people, agents, commands…"
          onChange={(e) => setQuery(e.target.value)}
          spellCheck={false}
          onKeyDown={(e) => {
            if (e.key === "Escape") close();
            else if (e.key === "ArrowDown") {
              e.preventDefault();
              setIndex((i) => Math.min(i + 1, hits.length - 1));
            } else if (e.key === "ArrowUp") {
              e.preventDefault();
              setIndex((i) => Math.max(i - 1, 0));
            } else if (e.key === "Enter" && hits[index]) {
              close();
              hits[index].run();
            }
          }}
        />
        <div className="list">
          {hits.map((hit, i) => (
            <div
              key={hit.key}
              className={`item${i === index ? " on" : ""}`}
              onMouseEnter={() => setIndex(i)}
              onClick={() => {
                close();
                hit.run();
              }}
            >
              <Icon name={hit.icon} size={13} style={{ color: "var(--text-3)" }} />
              <span>{hit.label}</span>
              {hit.hint && <span className="hint">{hit.hint}</span>}
              <span className="group">{hit.group}</span>
            </div>
          ))}
          {!hits.length && <div className="item muted">Nothing matches.</div>}
        </div>
      </div>
    </div>
  );
}
