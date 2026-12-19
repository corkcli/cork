// One editor group's editor: VS Code's, with everyone in it. A teammate's
// line carries their name; an agent's edit is typed out in place as the
// model writes it, over the text it replaces, and lights up when it lands.
// The group keeps one editor and swaps files under it, each file's cursor
// and scroll kept.
import { useEffect, useRef, useState } from "react";
import * as monaco from "monaco-editor";

import { presenceChanged } from "../actions";
import { agentColor, get, set, useStore } from "../store";
import { groupEditors, model, shown } from "../vscode/editors";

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
.monaco-editor .pl-${key} { box-shadow: inset 2px 0 0 ${color}; background: color-mix(in srgb, ${color} 7%, transparent); }
.monaco-editor .pn-${key} { background: ${color}; color: #fff; border-radius: 4px; padding: 0 5px; margin-left: 14px; font: 600 10.5px var(--font); }
.monaco-editor .ar-${key} { background: color-mix(in srgb, ${color} 14%, transparent); text-decoration: line-through; text-decoration-color: color-mix(in srgb, ${color} 70%, transparent); }
.monaco-editor .al-${key} { background: color-mix(in srgb, ${color} 24%, transparent); transition: background 1.2s; }
`;
  }
  return key;
}

const viewStates = new Map<string, monaco.editor.ICodeEditorViewState | null>();

export function CodeEditor({ groupId, path, focused }: { groupId: string; path: string; focused: boolean }) {
  const host = useRef<HTMLDivElement>(null);
  const [editor, setEditor] = useState<monaco.editor.IStandaloneCodeEditor | null>(null);
  const [shownPath, setShownPath] = useState<string | null>(null);
  const decorations = useRef<monaco.editor.IEditorDecorationsCollection | null>(null);
  const landed = useRef<monaco.editor.IEditorDecorationsCollection | null>(null);
  const zones = useRef(new Map<string, { id: string; node: HTMLDivElement; lines: number; after: number }>());

  const peers = useStore((s) => s.peers);
  const agents = useStore((s) => s.agents);
  const following = useStore((s) => s.following);
  const changed = useStore((s) => s.changed[path]);

  // the group's editor
  useEffect(() => {
    if (!host.current) return;
    const ed = monaco.editor.create(host.current, { model: null, automaticLayout: true });
    decorations.current = ed.createDecorationsCollection();
    landed.current = ed.createDecorationsCollection();
    const where = () => {
      const position = ed.getPosition();
      const m = ed.getModel();
      if (position && m && ed.hasTextFocus()) set({ cursor: { line: position.lineNumber, column: position.column, language: m.getLanguageId() } });
    };
    const cursor = ed.onDidChangeCursorPosition((e) => {
      presenceChanged({ line: e.position.lineNumber });
      where();
    });
    const focus = ed.onDidFocusEditorText(where);
    setEditor(ed);
    return () => {
      cursor.dispose();
      focus.dispose();
      groupEditors.delete(groupId);
      ed.dispose();
    };
  }, [groupId]);

  // the file it shows
  useEffect(() => {
    if (!editor) return;
    let alive = true;
    void model(path).then(
      (ref) => {
        if (!alive) return;
        const previous = editor.getModel();
        if (previous && shownPath) viewStates.set(`${groupId}:${shownPath}`, editor.saveViewState());
        if (previous !== ref.object.textEditorModel) {
          editor.setModel(ref.object.textEditorModel);
          const view = viewStates.get(`${groupId}:${path}`);
          if (view) editor.restoreViewState(view);
        }
        setShownPath(path);
        shown(groupId, path, editor);
      },
      () => {},
    );
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [editor, path]);

  useEffect(() => {
    if (focused && editor && shownPath === path && !get().palette) editor.focus();
  }, [focused, editor, shownPath, path]);

  // an agent's edit reached the file: light up what it wrote
  useEffect(() => {
    if (!changed || !editor || shownPath !== path) return;
    const timer = window.setTimeout(() => {
      const m = editor.getModel();
      if (!m) return;
      const s = get();
      const ranges: monaco.editor.IModelDeltaDecoration[] = [];
      for (const view of Object.values(s.agents)) {
        const typing = view.typing;
        if (!typing?.done || typing.file !== path || !typing.text.trim()) continue;
        const match = m.findMatches(typing.text, false, false, true, null, false)[0];
        if (match) ranges.push({ range: match.range, options: { className: `al-${colorClasses(agentColor(view, s))}` } });
      }
      if (!ranges.length) return;
      landed.current?.set(ranges);
      window.setTimeout(() => landed.current?.clear(), 1400);
    }, 150);
    return () => window.clearTimeout(timer);
  }, [changed, editor, shownPath, path]);

  // who is here: teammates' lines, and the text each agent is replacing
  useEffect(() => {
    const m = editor?.getModel();
    if (!editor || !m || shownPath !== path) return;
    const s = get();
    const decos: monaco.editor.IModelDeltaDecoration[] = [];
    for (const peer of Object.values(peers)) {
      const p = peer.presence;
      if (p?.view !== "code" || p.file !== path || !p.line || p.line > m.getLineCount()) continue;
      const key = colorClasses(peer.color);
      const end = m.getLineMaxColumn(p.line);
      decos.push({ range: new monaco.Range(p.line, 1, p.line, 1), options: { isWholeLine: true, className: `pl-${key}` } });
      decos.push({ range: new monaco.Range(p.line, end, p.line, end), options: { after: { content: peer.name, inlineClassName: `pn-${key}` } } });
    }
    const want = new Map<string, { after: number; text: string; color: string; name: string }>();
    for (const [id, view] of Object.entries(agents)) {
      const typing = view.typing;
      if (!typing || typing.done || typing.file !== path) continue;
      const color = agentColor(view, s);
      const key = colorClasses(color);
      let after = 0;
      if (typing.anchor && !typing.whole) {
        const match = m.findMatches(typing.anchor, false, false, true, null, false)[0];
        if (match) {
          decos.push({ range: match.range, options: { className: `ar-${key}` } });
          after = match.range.endLineNumber;
        }
      }
      want.set(id, { after, text: typing.text, color, name: view.info.name });
    }
    decorations.current?.set(decos);

    editor.changeViewZones((acc) => {
      for (const [id, zone] of zones.current) {
        const w = want.get(id);
        const lines = w ? Math.min(w.text.split("\n").length, 30) : 0;
        if (!w || w.after !== zone.after || lines !== zone.lines) {
          acc.removeZone(zone.id);
          zones.current.delete(id);
        }
      }
      for (const [id, w] of want) {
        const lines = Math.min(w.text.split("\n").length, 30);
        let zone = zones.current.get(id);
        if (!zone) {
          const node = document.createElement("div");
          node.className = "typing-zone";
          node.style.setProperty("--c", w.color);
          zone = { id: acc.addZone({ afterLineNumber: w.after, heightInLines: lines, domNode: node }), node, lines, after: w.after };
          zones.current.set(id, zone);
        }
        zone.node.textContent = w.text.split("\n").slice(-30).join("\n");
        const caret = document.createElement("span");
        caret.className = "caret";
        zone.node.appendChild(caret);
        const label = document.createElement("span");
        label.className = "who-types";
        label.textContent = `${w.name} is typing`;
        zone.node.appendChild(label);
      }
    });
    const watching = s.selected && want.get(s.selected);
    if (watching && !following && watching.after) editor.revealLineInCenterIfOutsideViewport(watching.after + 1, 0);
  }, [editor, shownPath, path, peers, agents, following]);

  // following someone: their line
  const theirs = following ? peers[following]?.presence : undefined;
  useEffect(() => {
    if (theirs?.file === path && theirs?.line && shownPath === path) editor?.revealLineInCenter(theirs.line, 0);
  }, [theirs?.line, theirs?.file, path, shownPath, editor]);

  return <div ref={host} className="code-editor" />;
}
