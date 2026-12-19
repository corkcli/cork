// The full IDE view: VS Code's editor, with everyone in it. A teammate's
// line carries their name; an agent's edit is typed out in place as the
// model writes it, over the text it replaces, and flashes when it lands.
import { useEffect, useRef, useState } from "react";
import type * as Monaco from "monaco-editor";

import { closeTab, openFile, presenceChanged } from "../actions";
import { agentColor, get, set, useStore } from "../store";
import { Icon } from "./bits";

type MonacoNs = typeof Monaco;

export function CodeView() {
  const tabs = useStore((s) => s.tabs);
  const active = useStore((s) => s.active);
  const dirty = useStore((s) => s.dirty);
  const selected = useStore((s) => s.selected);
  const agents = useStore((s) => s.agents);
  const following = useStore((s) => s.following);
  const peers = useStore((s) => s.peers);

  // watch the agent you are looking at: its file opens as it starts writing
  const watched = selected ? agents[selected]?.typing?.file : undefined;
  useEffect(() => {
    if (watched && !following) openFile(watched, false);
  }, [watched, following]);

  // following someone into a file
  const theirFile = following ? peers[following]?.presence?.file : undefined;
  useEffect(() => {
    if (theirFile) openFile(theirFile, false);
  }, [theirFile]);

  return (
    <>
      <div className="tabs">
        {tabs.map((path) => (
          <div key={path} className={`tab${path === active ? " on" : ""}`} onClick={() => set({ active: path })} title={path}>
            {path.split("/").pop()}
            {dirty[path] ? (
              <span className="dirty" />
            ) : (
              <span
                className="x"
                onClick={(e) => {
                  e.stopPropagation();
                  closeTab(path);
                }}
              >
                <Icon name="x" size={10} />
              </span>
            )}
          </div>
        ))}
      </div>
      <div className="editor-host">
        {tabs.length ? (
          <Editor />
        ) : (
          <div className="stage" style={{ alignItems: "center", background: "var(--bg)" }}>
            <div className="empty">
              <Icon name="code" size={22} style={{ color: "var(--text-3)" }} />
              <h2>No file open</h2>
              <p>Pick one on the left, or press ⌘K. When an agent starts writing, its file opens here.</p>
            </div>
          </div>
        )}
      </div>
    </>
  );
}

/** One replace from the common prefix to the common suffix: the cursor and
 * scroll stay put when an agent's edit reaches an open file. */
function applyText(m: MonacoNs, model: Monaco.editor.ITextModel, text: string): void {
  const old = model.getValue();
  if (old === text) return;
  let start = 0;
  while (start < old.length && start < text.length && old[start] === text[start]) start += 1;
  let endOld = old.length;
  let endNew = text.length;
  while (endOld > start && endNew > start && old[endOld - 1] === text[endNew - 1]) {
    endOld -= 1;
    endNew -= 1;
  }
  const range = m.Range.fromPositions(model.getPositionAt(start), model.getPositionAt(endOld));
  model.pushEditOperations([], [{ range, text: text.slice(start, endNew) }], () => null);
}

const colorKey = (color: string) => color.replace(/[^a-zA-Z0-9]/g, "");
const styled = new Set<string>();
function colorClasses(color: string): string {
  const key = colorKey(color);
  if (!styled.has(key)) {
    styled.add(key);
    let sheet = document.getElementById("cork-colors") as HTMLStyleElement | null;
    if (!sheet) {
      sheet = document.createElement("style");
      sheet.id = "cork-colors";
      document.head.appendChild(sheet);
    }
    sheet.textContent += `
.monaco-editor .pl-${key} { box-shadow: inset 2px 0 0 ${color}; background: color-mix(in srgb, ${color} 6%, transparent); }
.monaco-editor .pn-${key} { background: ${color}; color: #fff; border-radius: 4px; padding: 0 5px; margin-left: 14px; font: 600 10.5px var(--font); }
.monaco-editor .ar-${key} { background: color-mix(in srgb, ${color} 14%, transparent); text-decoration: line-through; text-decoration-color: color-mix(in srgb, ${color} 70%, transparent); }
.monaco-editor .al-${key} { background: color-mix(in srgb, ${color} 22%, transparent); }
`;
  }
  return key;
}

function resolvedDark(theme: string | undefined): boolean {
  if (theme === "dark") return true;
  if (theme === "light") return false;
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

function Editor() {
  const host = useRef<HTMLDivElement>(null);
  const [m, setM] = useState<MonacoNs | null>(null);
  const editor = useRef<Monaco.editor.IStandaloneCodeEditor | null>(null);
  const models = useRef(new Map<string, Monaco.editor.ITextModel>());
  const views = useRef(new Map<string, Monaco.editor.ICodeEditorViewState | null>());
  const applying = useRef(false);
  const decorations = useRef<Monaco.editor.IEditorDecorationsCollection | null>(null);
  const landed = useRef<Monaco.editor.IEditorDecorationsCollection | null>(null);
  const zones = useRef(new Map<string, { id: string; node: HTMLDivElement; lines: number; after: number }>());
  const [modelPath, setModelPath] = useState<string | null>(null);

  const repo = useStore((s) => s.repo);
  const active = useStore((s) => s.active);
  const changed = useStore((s) => s.changed);
  const peers = useStore((s) => s.peers);
  const agents = useStore((s) => s.agents);
  const following = useStore((s) => s.following);
  const theme = useStore((s) => s.settings?.theme);

  useEffect(() => {
    let alive = true;
    void import("../lib/monaco").then((mod) => alive && setM(mod.monaco));
    return () => {
      alive = false;
    };
  }, []);

  // the editor itself
  useEffect(() => {
    if (!m || !host.current) return;
    const ed = m.editor.create(host.current, {
      model: null,
      theme: resolvedDark(get().settings?.theme) ? "cork-dark" : "cork-light",
      fontFamily: '"SF Mono", "JetBrains Mono", ui-monospace, Menlo, Consolas, monospace',
      fontSize: 12.5,
      lineHeight: 20,
      fontLigatures: true,
      minimap: { enabled: false },
      scrollBeyondLastLine: false,
      smoothScrolling: true,
      cursorSmoothCaretAnimation: "on",
      cursorBlinking: "smooth",
      renderLineHighlight: "line",
      padding: { top: 10, bottom: 10 },
      automaticLayout: true,
      stickyScroll: { enabled: true },
      bracketPairColorization: { enabled: true },
      scrollbar: { verticalScrollbarSize: 10, horizontalScrollbarSize: 10, useShadows: false },
      overviewRulerBorder: false,
      hideCursorInOverviewRuler: true,
    });
    editor.current = ed;
    decorations.current = ed.createDecorationsCollection();
    landed.current = ed.createDecorationsCollection();
    const cursor = ed.onDidChangeCursorPosition((e) => presenceChanged({ line: e.position.lineNumber }));
    const save = () => void saveActive();
    window.addEventListener("cork:save", save);
    return () => {
      cursor.dispose();
      window.removeEventListener("cork:save", save);
      for (const model of models.current.values()) model.dispose();
      models.current.clear();
      ed.dispose();
      editor.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [m]);

  useEffect(() => {
    if (!m) return;
    const apply = () => m.editor.setTheme(resolvedDark(theme) ? "cork-dark" : "cork-light");
    apply();
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [m, theme]);

  async function modelFor(path: string): Promise<Monaco.editor.ITextModel | null> {
    if (!m || !repo) return null;
    const existing = models.current.get(path);
    if (existing) return existing;
    let text = "";
    try {
      text = await window.cork.readFile(path);
    } catch (error) {
      text = `// ${error instanceof Error ? error.message : "Could not open this file."}`;
    }
    const uri = m.Uri.file(`${repo.root}/${path}`);
    const model = m.editor.getModel(uri) ?? m.editor.createModel(text, undefined, uri);
    model.onDidChangeContent(() => {
      if (applying.current) return;
      const s = get();
      if (!s.dirty[path]) set({ dirty: { ...s.dirty, [path]: true } });
    });
    models.current.set(path, model);
    return model;
  }

  async function saveActive(): Promise<void> {
    const path = get().active;
    const model = path ? models.current.get(path) : undefined;
    if (!path || !model) return;
    await window.cork.writeFile(path, model.getValue());
    const s = get();
    set({ dirty: { ...s.dirty, [path]: false } });
  }

  // switching files
  useEffect(() => {
    const ed = editor.current;
    if (!m || !ed || !active) return;
    let alive = true;
    void modelFor(active).then((model) => {
      if (!alive || !model) return;
      if (modelPath) views.current.set(modelPath, ed.saveViewState());
      ed.setModel(model);
      const view = views.current.get(active);
      if (view) ed.restoreViewState(view);
      setModelPath(active);
    });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [m, active, editor.current]);

  // edits on disk (an agent's, a teammate's pull, another editor's)
  const seen = useRef(new Map<string, number>());
  useEffect(() => {
    if (!m) return;
    for (const [path, model] of models.current) {
      const at = changed[path];
      if (!at || at <= (seen.current.get(path) ?? 0) || get().dirty[path]) continue;
      seen.current.set(path, at);
      void window.cork.readFile(path).then((text) => {
        applying.current = true;
        try {
          applyText(m, model, text);
        } finally {
          applying.current = false;
        }
        flashLanded(path);
      }, () => {});
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [changed, m]);

  /** The text an agent just wrote, lit in its colour for a moment. */
  function flashLanded(path: string): void {
    const ed = editor.current;
    const model = models.current.get(path);
    if (!m || !ed || !model || ed.getModel() !== model) return;
    const s = get();
    const ranges: Monaco.editor.IModelDeltaDecoration[] = [];
    for (const view of Object.values(s.agents)) {
      const typing = view.typing;
      if (!typing?.done || typing.file !== path || !typing.text.trim()) continue;
      const match = model.findMatches(typing.text, false, false, true, null, false)[0];
      if (match) ranges.push({ range: match.range, options: { className: `al-${colorClasses(agentColor(view, s))}`, isWholeLine: false } });
    }
    if (!ranges.length) return;
    landed.current?.set(ranges);
    window.setTimeout(() => landed.current?.clear(), 1400);
  }

  // who is here: teammates' lines, and the text each agent is replacing
  useEffect(() => {
    const ed = editor.current;
    const model = modelPath ? models.current.get(modelPath) : undefined;
    if (!m || !ed || !model || !modelPath) return;
    const s = get();
    const decos: Monaco.editor.IModelDeltaDecoration[] = [];
    for (const peer of Object.values(peers)) {
      const p = peer.presence;
      if (p?.view !== "code" || p.file !== modelPath || !p.line || p.line > model.getLineCount()) continue;
      const key = colorClasses(peer.color);
      const end = model.getLineMaxColumn(p.line);
      decos.push({ range: new m.Range(p.line, 1, p.line, 1), options: { isWholeLine: true, className: `pl-${key}` } });
      decos.push({ range: new m.Range(p.line, end, p.line, end), options: { after: { content: peer.name, inlineClassName: `pn-${key}` } } });
    }
    const wantZones = new Map<string, { after: number; text: string; color: string; name: string }>();
    for (const [id, view] of Object.entries(agents)) {
      const typing = view.typing;
      if (!typing || typing.done || typing.file !== modelPath) continue;
      const color = agentColor(view, s);
      const key = colorClasses(color);
      let after = 0;
      if (typing.anchor && !typing.whole) {
        const match = model.findMatches(typing.anchor, false, false, true, null, false)[0];
        if (match) {
          decos.push({ range: match.range, options: { className: `ar-${key}` } });
          after = match.range.endLineNumber;
        }
      }
      wantZones.set(id, { after, text: typing.text, color, name: view.info.name });
    }
    decorations.current?.set(decos);

    ed.changeViewZones((acc) => {
      for (const [id, zone] of zones.current) {
        const want = wantZones.get(id);
        const lines = want ? Math.min(want.text.split("\n").length, 30) : 0;
        if (!want || want.after !== zone.after || lines !== zone.lines) {
          acc.removeZone(zone.id);
          zones.current.delete(id);
        }
      }
      for (const [id, want] of wantZones) {
        const shown = want.text.split("\n").slice(-30).join("\n");
        const lines = Math.min(want.text.split("\n").length, 30);
        let zone = zones.current.get(id);
        if (!zone) {
          const node = document.createElement("div");
          node.className = "typing-zone";
          node.style.setProperty("--c", want.color);
          const zoneId = acc.addZone({ afterLineNumber: want.after, heightInLines: lines, domNode: node });
          zone = { id: zoneId, node, lines, after: want.after };
          zones.current.set(id, zone);
        }
        zone.node.textContent = shown;
        const caret = document.createElement("span");
        caret.className = "caret";
        zone.node.appendChild(caret);
        const label = document.createElement("span");
        label.className = "who-types";
        label.textContent = `${want.name} is typing`;
        zone.node.appendChild(label);
      }
    });
    // keep the agent's work on screen when you are watching it
    const watching = s.selected && wantZones.get(s.selected);
    if (watching && !following && watching.after) ed.revealLineInCenterIfOutsideViewport(watching.after + 1, 0);
  }, [m, modelPath, peers, agents, following]);

  // following someone: their line
  const theirLine = following ? peers[following]?.presence : undefined;
  useEffect(() => {
    if (theirLine?.file === modelPath && theirLine?.line) editor.current?.revealLineInCenter(theirLine.line, 0);
  }, [theirLine?.line, theirLine?.file, modelPath]);

  return <div ref={host} style={{ position: "absolute", inset: 0 }} />;
}
