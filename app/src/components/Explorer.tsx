// The file tree: the repo's files (git's list, so ignored ones stay out),
// with the icon theme's icons, drawn only where it is on screen so a repo of
// tens of thousands of files scrolls as fast as a small one. A press opens
// the file in a preview tab; a double click keeps it. Where people and their
// agents are shows beside each file.
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { openFile } from "../actions";
import { closeEverywhere, fileTab, pinTab } from "../layout";
import { agentColor, showMenu, toast, useStore } from "../store";
import { iconClasses } from "../vscode/looks";
import { Icon } from "./bits";

const ROW = 22;

type Dir = { name: string; path: string; dirs: Map<string, Dir>; files: string[] };
type Row = { path: string; name: string; depth: number; dir: boolean; open?: boolean };

function build(paths: string[], extra: string[]): Dir {
  const root: Dir = { name: "", path: "", dirs: new Map(), files: [] };
  const dirFor = (parts: string[]) => {
    let at = root;
    for (const part of parts) {
      let next = at.dirs.get(part);
      if (!next) {
        next = { name: part, path: at.path ? `${at.path}/${part}` : part, dirs: new Map(), files: [] };
        at.dirs.set(part, next);
      }
      at = next;
    }
    return at;
  };
  for (const p of paths) {
    const parts = p.split("/");
    dirFor(parts.slice(0, -1)).files.push(p);
  }
  for (const d of extra) dirFor(d.split("/"));
  return root;
}

function flatten(dir: Dir, open: Set<string>, depth: number, out: Row[]): void {
  const dirs = [...dir.dirs.values()].sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
  for (const d of dirs) {
    // a folder holding only one folder reads as one row, the way VS Code compacts it
    let shown = d;
    let name = d.name;
    while (!shown.files.length && shown.dirs.size === 1) {
      shown = [...shown.dirs.values()][0];
      name = `${name}/${shown.name}`;
    }
    const isOpen = open.has(shown.path);
    out.push({ path: shown.path, name, depth, dir: true, open: isOpen });
    if (isOpen) flatten(shown, open, depth + 1, out);
  }
  const files = dir.files.slice().sort((a, b) => a.localeCompare(b, undefined, { sensitivity: "base" }));
  for (const f of files) out.push({ path: f, name: f.slice(f.lastIndexOf("/") + 1), depth, dir: false });
}

function loadOpen(root: string): Set<string> {
  try {
    return new Set(JSON.parse(localStorage.getItem(`cork.open:${root}`) ?? "[]") as string[]);
  } catch {
    return new Set();
  }
}

export function Explorer() {
  const files = useStore((s) => s.files);
  const root = useStore((s) => s.repo?.root ?? "");
  const name = useStore((s) => s.repo?.name ?? "");
  const [open, setOpen] = useState(() => loadOpen(root));
  const [made, setMade] = useState<string[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [editing, setEditing] = useState<{ path: string; kind: "new-file" | "new-folder" | "rename" } | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const [view, setView] = useState({ top: 0, height: 600 });

  const tree = useMemo(() => build(files.map((f) => f.path), made), [files, made]);
  const rows = useMemo(() => {
    const out: Row[] = [];
    flatten(tree, open, 0, out);
    return out;
  }, [tree, open]);

  useEffect(() => {
    try {
      localStorage.setItem(`cork.open:${root}`, JSON.stringify([...open]));
    } catch {
      /* not remembered */
    }
  }, [open, root]);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setView((v) => ({ ...v, height: el.clientHeight })));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // the active file, shown in the tree
  const activeFile = useStore((s) => {
    const all = s.editors.root;
    const walk = (n: typeof all): string | null => {
      if (n.kind === "group") {
        if (n.group.id !== s.editors.focused) return null;
        const t = n.group.tabs.find((x) => x.id === n.group.active);
        return t?.kind === "file" ? t.path : null;
      }
      for (const c of n.children) {
        const hit = walk(c);
        if (hit) return hit;
      }
      return null;
    };
    return walk(all);
  });
  useEffect(() => {
    if (!activeFile || activeFile.startsWith("/")) return;
    setSelected(activeFile);
    const parts = activeFile.split("/");
    const parents = parts.slice(0, -1).map((_, i) => parts.slice(0, i + 1).join("/"));
    setOpen((o) => (parents.every((p) => o.has(p)) ? o : new Set([...o, ...parents])));
  }, [activeFile]);
  useEffect(() => {
    const at = rows.findIndex((r) => r.path === selected);
    const el = box.current;
    if (at < 0 || !el) return;
    if (at * ROW < el.scrollTop) el.scrollTop = at * ROW;
    else if ((at + 1) * ROW > el.scrollTop + el.clientHeight) el.scrollTop = (at + 1) * ROW - el.clientHeight;
  }, [selected, rows]);

  const toggle = (path: string, to?: boolean) =>
    setOpen((o) => {
      const next = new Set(o);
      if (to ?? !next.has(path)) next.add(path);
      else next.delete(path);
      return next;
    });

  const press = (row: Row, e: React.PointerEvent) => {
    if (e.button !== 0) return;
    setSelected(row.path);
    if (row.dir) toggle(row.path);
    else openFile(row.path, { preview: true, side: e.altKey || e.metaKey });
  };

  const parentOf = (row: Row | null) => (row ? (row.dir ? row.path : row.path.split("/").slice(0, -1).join("/")) : "");

  const menu = (e: React.MouseEvent, row: Row | null) => {
    if (row) setSelected(row.path);
    showMenu(e, [
      { label: "New File…", run: () => startEdit(parentOf(row), "new-file") },
      { label: "New Folder…", run: () => startEdit(parentOf(row), "new-folder") },
      ...(row
        ? ([
            "-",
            ...(row.dir ? [] : [{ label: "Open to the Side", run: () => openFile(row.path, { side: true }) }]),
            { label: "Rename…", hint: "↵", run: () => setEditing({ path: row.path, kind: "rename" }) },
            { label: "Delete", danger: true, run: () => void remove(row) },
            "-",
            { label: "Copy Path", run: () => void navigator.clipboard.writeText(`${root}/${row.path}`) },
            { label: "Copy Relative Path", run: () => void navigator.clipboard.writeText(row.path) },
            { label: window.cork.platform === "darwin" ? "Reveal in Finder" : "Reveal in File Manager", run: () => window.cork.reveal(row.path) },
          ] as const)
        : []),
      "-",
      { label: "Collapse Folders", run: () => setOpen(new Set()) },
    ]);
  };

  const startEdit = (dir: string, kind: "new-file" | "new-folder") => {
    if (dir) toggle(dir, true);
    setEditing({ path: dir, kind });
  };
  useEffect(() => {
    const onNew = () => startEdit(parentOf(rows.find((r) => r.path === selected) ?? null), "new-file");
    window.addEventListener("cork:new-file", onNew);
    return () => window.removeEventListener("cork:new-file", onNew);
  });

  const remove = async (row: Row) => {
    const ok = await window.cork.trash(row.path);
    if (!ok) return toast(`Could not move ${row.name} to the trash.`);
    if (!row.dir) closeEverywhere(fileTab(row.path).id);
  };

  const finishEdit = async (value: string) => {
    const e = editing;
    setEditing(null);
    const clean = value.trim().replace(/^\/+|\/+$/g, "");
    if (!e || !clean) return;
    if (e.kind === "rename") {
      const to = [...e.path.split("/").slice(0, -1), clean].join("/");
      if (to !== e.path && (await window.cork.rename(e.path, to))) {
        setSelected(to);
        closeEverywhere(fileTab(e.path).id);
        if (!rows.find((r) => r.path === e.path)?.dir) openFile(to);
      }
      return;
    }
    const path = e.path ? `${e.path}/${clean}` : clean;
    if (e.kind === "new-folder") {
      if (await window.cork.mkdir(path)) setMade((m) => [...m, path]);
      return;
    }
    if (await window.cork.createFile(path)) {
      setSelected(path);
      openFile(path);
      pinTab(fileTab(path).id);
    }
  };

  const key = (e: React.KeyboardEvent) => {
    const at = rows.findIndex((r) => r.path === selected);
    const row = rows[at];
    if (editing) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const next = rows[Math.max(0, Math.min(rows.length - 1, at + (e.key === "ArrowDown" ? 1 : -1)))];
      if (next) {
        setSelected(next.path);
        if (!next.dir) openFile(next.path, { preview: true });
      }
    } else if (e.key === "ArrowRight" && row?.dir) toggle(row.path, true);
    else if (e.key === "ArrowLeft" && row) {
      if (row.dir && row.open) toggle(row.path, false);
      else {
        const parent = row.path.split("/").slice(0, -1).join("/");
        if (parent) setSelected(rows.find((r) => r.dir && (r.path === parent || parent.startsWith(`${r.path}/`)))?.path ?? parent);
      }
    } else if (e.key === "Enter" && row) {
      if (window.cork.platform === "darwin") setEditing({ path: row.path, kind: "rename" });
      else if (!row.dir) openFile(row.path);
    } else if ((e.key === "Backspace" && e.metaKey) || e.key === "Delete") row && void remove(row);
  };

  const first = Math.max(0, Math.floor(view.top / ROW) - 8);
  const last = Math.min(rows.length, Math.ceil((view.top + view.height) / ROW) + 8);
  const insertAt = editing && editing.kind !== "rename" ? rows.findIndex((r) => r.path === editing.path) + 1 : -1;

  return (
    <div className="explorer">
      <div className="view-toolbar">
        <span className="view-title">{name}</span>
        <span className="spacer" />
        <button className="icon-btn" title="New file" onClick={() => startEdit(parentOf(rows.find((r) => r.path === selected) ?? null), "new-file")}>
          <Icon name="new-file" size={14} />
        </button>
        <button className="icon-btn" title="New folder" onClick={() => startEdit(parentOf(rows.find((r) => r.path === selected) ?? null), "new-folder")}>
          <Icon name="new-folder" size={14} />
        </button>
        <button className="icon-btn" title="Collapse folders" onClick={() => setOpen(new Set())}>
          <Icon name="collapse" size={14} />
        </button>
      </div>
      <div
        ref={box}
        className="tree show-file-icons"
        tabIndex={0}
        onScroll={(e) => setView((v) => ({ ...v, top: e.currentTarget.scrollTop }))}
        onKeyDown={key}
        onContextMenu={(e) => menu(e, null)}
      >
        <div style={{ height: (rows.length + (insertAt >= 0 ? 1 : 0)) * ROW, position: "relative" }}>
          {rows.slice(first, last).map((row, i) => {
            const index = first + i;
            const shift = insertAt >= 0 && index >= insertAt ? ROW : 0;
            return editing?.kind === "rename" && editing.path === row.path ? (
              <EditRow key={row.path} top={index * ROW} depth={row.depth} initial={row.name.split("/").pop()!} onDone={finishEdit} root={root} path={row.path} dir={row.dir} />
            ) : (
              <TreeRow key={row.path} row={row} top={index * ROW + shift} root={root} selected={row.path === selected} onPress={press} onMenu={menu} />
            );
          })}
          {insertAt >= 0 && editing && (
            <EditRow
              top={insertAt * ROW}
              depth={editing.path ? (rows[insertAt - 1]?.depth ?? -1) + 1 : 0}
              initial=""
              onDone={finishEdit}
              root={root}
              path={editing.kind === "new-folder" ? "folder" : "file"}
              dir={editing.kind === "new-folder"}
            />
          )}
        </div>
        {!rows.length && !editing && <div className="tree-empty">No files yet.</div>}
      </div>
    </div>
  );
}

const TreeRow = memo(function TreeRow({
  row,
  top,
  root,
  selected,
  onPress,
  onMenu,
}: {
  row: Row;
  top: number;
  root: string;
  selected: boolean;
  onPress: (row: Row, e: React.PointerEvent) => void;
  onMenu: (e: React.MouseEvent, row: Row) => void;
}) {
  useStore((s) => s.icons);
  const changedAt = useStore((s) => (row.dir ? 0 : (s.changed[row.path] ?? 0)));
  const dirty = useStore((s) => (row.dir ? false : Boolean(s.dirty[row.path])));
  // who is on this file (or, for a closed folder, in it)
  const marks = useStore((s) => {
    const out: string[] = [];
    const hit = (file?: string) => Boolean(file) && (row.dir ? !row.open && file!.startsWith(`${row.path}/`) : file === row.path);
    for (const p of Object.values(s.peers)) if (p.presence?.view === "code" && hit(p.presence.file)) out.push(p.color);
    for (const a of Object.values(s.agents)) if (hit(a.typing && !a.typing.done ? a.typing.file : a.info.file)) out.push(agentColor(a, s));
    return out.slice(0, 4).join(",");
  });
  const fresh = Date.now() - changedAt < 2000;
  return (
    <div
      className={`tree-row${selected ? " on" : ""}${fresh ? " fresh" : ""}`}
      style={{ transform: `translateY(${top}px)`, paddingLeft: 8 + row.depth * 12 }}
      onPointerDown={(e) => onPress(row, e)}
      onDoubleClick={() => !row.dir && pinTab(fileTab(row.path).id)}
      onContextMenu={(e) => onMenu(e, row)}
      title={row.path}
    >
      {Array.from({ length: row.depth }, (_, i) => (
        <span key={i} className="guide" style={{ left: 14 + i * 12 }} />
      ))}
      <div className={`monaco-tl-twistie${row.dir ? ` collapsible${row.open ? "" : " collapsed"}` : ""}`}>{row.dir && <Icon name="chevron" size={10} />}</div>
      <div className="monaco-tl-contents">
        <span className={`ficon ${iconClasses(root, row.path, row.dir)}`} />
        <span className="tree-name">{row.name}</span>
        {dirty && <span className="tree-dirty" />}
        {marks && (
          <span className="tree-marks">
            {marks.split(",").map((c, i) => (
              <span key={i} style={{ background: c }} />
            ))}
          </span>
        )}
      </div>
    </div>
  );
});

function EditRow({ top, depth, initial, onDone, root, path, dir }: { top: number; depth: number; initial: string; onDone: (value: string) => void; root: string; path: string; dir: boolean }) {
  const input = useRef<HTMLInputElement>(null);
  const [value, setValue] = useState(initial);
  useEffect(() => {
    const el = input.current;
    if (!el) return;
    el.focus();
    const dot = initial.lastIndexOf(".");
    el.setSelectionRange(0, dot > 0 && !dir ? dot : initial.length);
  }, [initial, dir]);
  let done = false;
  const finish = (v: string) => {
    if (done) return;
    done = true;
    onDone(v);
  };
  return (
    <div className="tree-row editing" style={{ transform: `translateY(${top}px)`, paddingLeft: 8 + depth * 12 }}>
      <div className="monaco-tl-twistie" />
      <div className="monaco-tl-contents">
        <span className={`ficon ${iconClasses(root, value || path, dir)}`} />
        <input
          ref={input}
          value={value}
          spellCheck={false}
          onChange={(e) => setValue(e.target.value)}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === "Enter") finish(value);
            if (e.key === "Escape") finish("");
          }}
          onBlur={() => finish(value)}
        />
      </div>
    </div>
  );
}

