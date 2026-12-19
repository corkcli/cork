// Quick open, the way VS Code's works: ⌘P finds a file, ">" (or ⇧⌘P) runs
// any command (Cork's, the editor's, and every installed extension's), ":"
// goes to a line. People, agents and repos are in it too.
import { useEffect, useMemo, useRef, useState } from "react";
import { ICommandService, StandaloneServices } from "@codingame/monaco-vscode-api";
import { MenuRegistry } from "@codingame/monaco-vscode-api/vscode/vs/platform/actions/common/actions";

import { follow, goHome, openFile, openRepo, openSettings, runPreview, showPreview } from "../actions";
import { groups } from "../layout";
import { DEFAULT_STUDIO, get, set, type Studio, studio, useStore } from "../store";
import { focusedEditor } from "../vscode/editors";
import { iconClasses } from "../vscode/looks";
import { Icon } from "./bits";

type Hit = { key: string; label: string; hint?: string; group: string; icon?: string; file?: string; run: () => void; score: number };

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

/** A view beside the code: shown, or hidden when it already is. */
function codeSide(side: NonNullable<Studio["codeSide"]>): void {
  const st = get().studio;
  studio({ mode: "code", codeSide: st.mode === "code" && st.codeSide === side ? null : side });
}

function corkCommands(): Omit<Hit, "score">[] {
  return [
    { key: "c:new", label: "Cork: New Agent", group: "⌘N", run: () => (set({ selected: null }), studio({ chat: true }), window.setTimeout(() => window.dispatchEvent(new Event("cork:compose")), 20)) },
    { key: "c:between", label: "Cork: Between Agents", group: "", run: () => (set({ selected: "activity", feedSeen: Date.now() }), studio({ chat: true })) },
    { key: "c:home", label: "Cork: New Project…", group: "", run: () => void goHome() },
    { key: "c:run", label: "Cork: Run the App", group: "⌥⌘R", run: () => void runPreview() },
    { key: "c:stop", label: "Cork: Stop the App", group: "", run: () => void window.cork.stopPreview() },
    { key: "c:preview", label: "Cork: Show the Running App", group: "", run: () => showPreview() },
    { key: "c:open", label: "File: Open Repo…", group: "⌘O", run: () => void openRepo() },
    { key: "c:settings", label: "Preferences: Open Settings", group: "⌘,", run: () => openSettings() },
    { key: "c:settings-json", label: "Preferences: Open User Settings (JSON)", group: "", run: () => openFile("vscode-userdata:/User/settings.json") },
    { key: "c:keys-json", label: "Preferences: Open Keyboard Shortcuts (JSON)", group: "", run: () => openFile("vscode-userdata:/User/keybindings.json") },
    { key: "c:theme", label: "Preferences: Color Theme", group: "", run: () => openSettings() },
    { key: "c:mode-preview", label: "View: The App", group: "⌘1", run: () => studio({ mode: "preview" }) },
    { key: "c:mode-code", label: "View: The Code", group: "⌘2", run: () => studio({ mode: "code" }) },
    { key: "c:mode-running", label: "View: What Runs", group: "⌘3", run: () => studio({ mode: "running" }) },
    { key: "c:files", label: "View: Show Files", group: "⇧⌘E", run: () => codeSide("files") },
    { key: "c:search", label: "View: Search the Repo", group: "⇧⌘F", run: () => codeSide("search") },
    { key: "c:ext", label: "View: Extensions", group: "⇧⌘X", run: () => codeSide("extensions") },
    { key: "c:problems", label: "View: Problems", group: "⇧⌘M", run: () => codeSide("problems") },
    { key: "c:left", label: "View: Toggle Sidebar", group: "⌘B", run: () => studio({ sidebar: !get().studio.sidebar }) },
    { key: "c:right", label: "View: Toggle Conversation", group: "⌥⌘B", run: () => studio({ chat: !get().studio.chat }) },
    { key: "c:reset", label: "View: Reset Layout", group: "", run: () => studio(DEFAULT_STUDIO) },
    { key: "c:zoom-in", label: "View: Zoom In", group: "⌘=", run: () => window.cork.zoom(1) },
    { key: "c:zoom-out", label: "View: Zoom Out", group: "⌘−", run: () => window.cork.zoom(-1) },
    { key: "c:zoom-reset", label: "View: Reset Zoom", group: "⌘0", run: () => window.cork.zoom(0) },
  ];
}

/** The focused editor's actions and every command an extension offers. */
function vscodeCommands(): Omit<Hit, "score">[] {
  const out: Omit<Hit, "score">[] = [];
  const seen = new Set<string>();
  const editor = focusedEditor();
  for (const action of editor?.getSupportedActions() ?? []) {
    if (!action.label || seen.has(action.id)) continue;
    seen.add(action.id);
    out.push({ key: `e:${action.id}`, label: action.label, group: "", run: () => void action.run() });
  }
  if (!get().engine) return out;
  const commands = StandaloneServices.get(ICommandService);
  for (const [id, command] of MenuRegistry.getCommands()) {
    if (seen.has(id)) continue;
    const title = typeof command.title === "string" ? command.title : command.title.value;
    const category = command.category ? (typeof command.category === "string" ? command.category : command.category.value) : "";
    if (!title || /^_|workbench\.action\.(chat|openWalkthrough)/.test(id)) continue;
    seen.add(id);
    out.push({ key: `v:${id}`, label: category ? `${category}: ${title}` : title, group: "", run: () => void commands.executeCommand(id) });
  }
  return out;
}

export function Palette() {
  const files = useStore((s) => s.files);
  const peers = useStore((s) => s.peers);
  const agents = useStore((s) => s.agents);
  const recent = useStore((s) => s.recent);
  const root = useStore((s) => s.repo?.root ?? "");
  const start = useStore((s) => s.paletteText);
  useStore((s) => s.icons);
  const [query, setQuery] = useState(start);
  const [index, setIndex] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    input.current?.focus();
    input.current?.setSelectionRange(start.length, start.length);
  }, [start]);

  const close = () => set({ palette: false });
  const mode = query.startsWith(">") ? "commands" : query.startsWith(":") ? "line" : query.startsWith("repos") && start === "repos" ? "repos" : "files";

  const commands = useMemo(() => (mode === "commands" ? [...corkCommands(), ...vscodeCommands()] : []), [mode]);

  const hits = useMemo(() => {
    const all: Hit[] = [];
    if (mode === "line") {
      const [line, column] = query.slice(1).split(/[:,]/).map(Number);
      const editor = focusedEditor();
      if (editor && line > 0)
        all.push({
          key: "line",
          label: `Go to line ${line}${column ? `, column ${column}` : ""}`,
          group: "",
          icon: "chevron",
          score: 1,
          run: () => {
            editor.setPosition({ lineNumber: line, column: column || 1 });
            editor.revealLineInCenter(line);
            editor.focus();
          },
        });
      return all;
    }
    if (mode === "commands") {
      const q = query.slice(1).trim();
      for (const c of commands) {
        const s = score(q, c.label);
        if (s > 0) all.push({ ...c, score: s });
      }
      return all.sort((a, b) => b.score - a.score || a.label.localeCompare(b.label)).slice(0, 150);
    }
    const q = mode === "repos" ? "" : query.trim();
    for (const dir of recent)
      if (dir !== get().repo?.root) {
        const s = score(q, dir);
        if (s > 0) all.push({ key: `r:${dir}`, label: dir.split(/[\\/]/).pop() ?? dir, hint: dir, group: "Repo", icon: "folder", run: () => void openRepo(dir), score: s - (mode === "repos" ? 0 : 400) });
      }
    if (mode === "repos") {
      all.push({ key: "r:open", label: "Open another repo…", group: "", icon: "folder", run: () => void openRepo(), score: -1 });
      return all;
    }
    for (const [conn, peer] of Object.entries(peers)) {
      const s = score(q, `follow ${peer.name}`);
      if (s > 0 && q) all.push({ key: `p:${conn}`, label: `Follow ${peer.name}`, group: "Person", icon: "eye", run: () => follow(conn), score: s });
    }
    for (const view of Object.values(agents)) {
      const s = score(q, `${view.info.name} ${view.info.task}`);
      if (s > 0 && q) all.push({ key: `a:${view.info.id}`, label: view.info.name, hint: view.info.task, group: view.remote ? "Teammate's agent" : "Your agent", icon: "spark", run: () => set({ selected: view.info.id }), score: s });
    }
    if (q) {
      const fileHits: Hit[] = [];
      for (const f of files) {
        const s = score(q, f.path);
        if (s > 0) fileHits.push({ key: `f:${f.path}`, label: f.path.split("/").pop() ?? f.path, hint: f.path, group: "", file: f.path, run: () => openFile(f.path), score: s });
      }
      fileHits.sort((a, b) => b.score - a.score);
      all.push(...fileHits.slice(0, 80));
    } else {
      // recently open, most recent first
      const open = groups(get().editors.root).flatMap((g) => g.tabs);
      for (const t of open.reverse()) if (t.kind === "file") all.push({ key: `f:${t.path}`, label: t.path.split("/").pop() ?? t.path, hint: t.path, group: "open", file: t.path, run: () => openFile(t.path), score: 1 });
    }
    return all.sort((a, b) => b.score - a.score).slice(0, 100);
  }, [query, mode, commands, files, peers, agents, recent]);

  useEffect(() => setIndex(0), [query]);
  useEffect(() => {
    list.current?.querySelector(".item.on")?.scrollIntoView({ block: "nearest" });
  }, [index]);

  return (
    <div className="scrim clear" onPointerDown={close}>
      <div className="palette" onPointerDown={(e) => e.stopPropagation()}>
        <input
          ref={input}
          value={query}
          placeholder={mode === "repos" ? "Switch repo" : "Search files by name. Type > for commands, : for a line"}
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
        <div className="list show-file-icons" ref={list}>
          {hits.map((hit, i) => (
            <div
              key={hit.key}
              className={`item${i === index ? " on" : ""}`}
              onPointerMove={() => i !== index && setIndex(i)}
              onPointerDown={(e) => {
                if (e.button !== 0) return;
                close();
                hit.run();
              }}
            >
              {hit.file ? <span className={`ficon ${iconClasses(root, hit.file, false)}`} /> : hit.icon ? <Icon name={hit.icon} size={13} style={{ color: "var(--text-3)" }} /> : null}
              <span className="item-label">{hit.label}</span>
              {hit.hint && <span className="hint">{hit.hint}</span>}
              {hit.group && <span className="group">{hit.group}</span>}
            </div>
          ))}
          {!hits.length && <div className="item muted">{mode === "line" ? "Type a line number." : "Nothing matches."}</div>}
        </div>
      </div>
    </div>
  );
}
