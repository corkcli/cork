// The workbench's shape, and every change to it. Three docks (left, right,
// bottom) hold views that can be moved between them, resized or hidden; the
// middle is a tree of editor groups, split any way, each with its own tabs.
// The docks are the person's (kept across repos), the tabs are the repo's.
import { get, set } from "./store";

import { DEFAULT_DOCKS, type Dock, type DockId, type Docks, type Editors, emptyEditors, type Group, newId, type Node, type Tab, type ViewId } from "./layout-model";

export * from "./layout-model";

/* ---------------------------------------------------------------- persistence */

function read<T>(key: string): T | null {
  try {
    const raw = localStorage.getItem(key);
    return raw ? (JSON.parse(raw) as T) : null;
  } catch {
    return null;
  }
}

function write(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    /* storage full or blocked: the layout just isn't remembered */
  }
}

export function loadDocks(): Docks {
  const saved = read<Docks>("cork.docks");
  if (!saved) return structuredClone(DEFAULT_DOCKS);
  // a view added since: back in its default dock
  const placed = new Set(Object.values(saved).flatMap((d) => d.views));
  for (const [dock, d] of Object.entries(DEFAULT_DOCKS) as [DockId, Dock][])
    for (const view of d.views) if (!placed.has(view)) saved[dock].views.push(view);
  return saved;
}

export function loadEditors(root: string): Editors {
  return read<Editors>(`cork.editors:${root}`) ?? emptyEditors();
}

let saveTimer = 0;
export function persist(): void {
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(() => {
    const s = get();
    write("cork.docks", s.docks);
    if (s.repo) write(`cork.editors:${s.repo.root}`, s.editors);
  }, 300);
}

/* ---------------------------------------------------------------- reading the tree */

export function groups(node: Node, out: Group[] = []): Group[] {
  if (node.kind === "group") out.push(node.group);
  else for (const child of node.children) groups(child, out);
  return out;
}

export function findGroup(id: string): Group | undefined {
  return groups(get().editors.root).find((g) => g.id === id);
}

export function focusedGroup(): Group {
  const all = groups(get().editors.root);
  return all.find((g) => g.id === get().editors.focused) ?? all[0];
}

/** Where a tab is open, if anywhere. */
export function whereIs(tabId: string): Group | undefined {
  return groups(get().editors.root).find((g) => g.tabs.some((t) => t.id === tabId));
}

/* ---------------------------------------------------------------- changing it */

/** A copy of the tree with one group replaced (or removed, with null). */
function mapGroup(node: Node, id: string, fn: (g: Group) => Group | null): Node | null {
  if (node.kind === "group") {
    if (node.group.id !== id) return node;
    const next = fn(node.group);
    return next ? { kind: "group", group: next } : null;
  }
  const kept: Node[] = [];
  const sizes: number[] = [];
  node.children.forEach((child, i) => {
    const next = mapGroup(child, id, fn);
    if (next) {
      kept.push(next);
      sizes.push(node.sizes[i] ?? 1);
    }
  });
  if (!kept.length) return null;
  if (kept.length === 1) return kept[0];
  const total = sizes.reduce((a, b) => a + b, 0) || 1;
  return { ...node, children: kept, sizes: sizes.map((s) => s / total) };
}

function update(editors: Editors): void {
  set({ editors });
  persist();
}

function withGroup(id: string, fn: (g: Group) => Group | null): void {
  const s = get();
  const root = mapGroup(s.editors.root, id, fn);
  if (root) {
    const still = groups(root).some((g) => g.id === s.editors.focused);
    update({ root, focused: still ? s.editors.focused : groups(root)[0].id });
  } else update(emptyEditors());
}

export function focusGroup(id: string): void {
  if (get().editors.focused !== id) update({ ...get().editors, focused: id });
}

export const fileTab = (path: string, preview = false): Tab => ({ id: `file:${path}`, kind: "file", path, preview });

/** Open a tab: where it already is, else in the focused group (a preview
 * tab, from a single click, replaces the group's last preview tab). */
export function openTab(tab: Tab, opts: { group?: string; side?: boolean } = {}): string {
  const here = focusedGroup();
  const existing = here?.tabs.some((t) => t.id === tab.id) ? here : whereIs(tab.id);
  if (existing && !opts.side) {
    withGroup(existing.id, (g) => ({
      ...g,
      active: tab.id,
      // opening a previewed file for real keeps it
      tabs: g.tabs.map((t) => (t.id === tab.id && t.kind === "file" && tab.kind === "file" && !tab.preview ? { ...t, preview: false } : t)),
    }));
    focusGroup(existing.id);
    return existing.id;
  }
  if (opts.side) return splitWith(tab, opts.group ?? get().editors.focused, "right");
  const target = opts.group ?? focusedGroup().id;
  withGroup(target, (g) => {
    let tabs = g.tabs;
    const at = g.tabs.findIndex((t) => t.id === g.active);
    if (tab.kind === "file" && tab.preview) {
      const old = tabs.findIndex((t) => t.kind === "file" && t.preview);
      if (old >= 0) {
        tabs = tabs.slice();
        tabs[old] = tab;
        return { ...g, tabs, active: tab.id };
      }
    }
    tabs = tabs.slice();
    tabs.splice(at >= 0 ? at + 1 : tabs.length, 0, tab);
    return { ...g, tabs, active: tab.id };
  });
  focusGroup(target);
  return target;
}

export function pinTab(tabId: string): void {
  const g = whereIs(tabId);
  if (g) withGroup(g.id, (x) => ({ ...x, tabs: x.tabs.map((t) => (t.id === tabId && t.kind === "file" ? { ...t, preview: false } : t)) }));
}

export function activateTab(groupId: string, tabId: string): void {
  withGroup(groupId, (g) => ({ ...g, active: tabId }));
  focusGroup(groupId);
}

export function closeTab(groupId: string, tabId: string): void {
  withGroup(groupId, (g) => {
    const at = g.tabs.findIndex((t) => t.id === tabId);
    if (at < 0) return g;
    const tabs = g.tabs.filter((t) => t.id !== tabId);
    // the last tab of a split group takes the group with it
    if (!tabs.length && groups(get().editors.root).length > 1) return null;
    const active = g.active === tabId ? (tabs[Math.min(at, tabs.length - 1)]?.id ?? null) : g.active;
    return { ...g, tabs, active };
  });
}

export function closeOthers(groupId: string, keep: string): void {
  withGroup(groupId, (g) => ({ ...g, tabs: g.tabs.filter((t) => t.id === keep), active: keep }));
}

/** Close a tab wherever it is (a deleted file, a removed agent). */
export function closeEverywhere(tabId: string): void {
  for (const g of groups(get().editors.root)) if (g.tabs.some((t) => t.id === tabId)) closeTab(g.id, tabId);
}

/** Move a tab within its group or into another, at an index. */
export function moveTab(tabId: string, from: string, to: string, index: number): void {
  const source = findGroup(from);
  const tab = source?.tabs.find((t) => t.id === tabId);
  if (!source || !tab) return;
  if (from === to) {
    withGroup(from, (g) => {
      const tabs = g.tabs.filter((t) => t.id !== tabId);
      const at = Math.max(0, Math.min(index > g.tabs.indexOf(tab) ? index - 1 : index, tabs.length));
      tabs.splice(at, 0, tab);
      return { ...g, tabs, active: tabId };
    });
    return;
  }
  const kept = { ...tab, ...(tab.kind === "file" ? { preview: false } : {}) } as Tab;
  // into the target first, so removing the last tab of the source cannot
  // collapse the tree under the target
  withGroup(to, (g) => {
    const tabs = g.tabs.filter((t) => t.id !== tabId);
    tabs.splice(Math.max(0, Math.min(index, tabs.length)), 0, kept);
    return { ...g, tabs, active: tabId };
  });
  closeTab(from, tabId);
  focusGroup(to);
}

/** A new group beside `groupId` (on one edge) holding `tab`, moved from
 * the group `from` when dragged there. */
export function splitWith(tab: Tab, groupId: string, edge: "left" | "right" | "top" | "bottom", from?: string): string {
  const id = newId("g");
  const dir = edge === "left" || edge === "right" ? "row" : "column";
  const before = edge === "left" || edge === "top";
  const fresh: Node = { kind: "group", group: { id, tabs: [tab.kind === "file" ? { ...tab, preview: false } : tab], active: tab.id } };

  const insert = (node: Node, parent: Extract<Node, { kind: "split" }> | null): Node => {
    if (node.kind === "group") {
      if (node.group.id !== groupId) return node;
      if (parent && parent.dir === dir) return node; // the parent adds a sibling
      return { kind: "split", id: newId("s"), dir, children: before ? [fresh, node] : [node, fresh], sizes: [0.5, 0.5] };
    }
    const children: Node[] = [];
    const sizes: number[] = [];
    node.children.forEach((child, i) => {
      const next = insert(child, node);
      const size = node.sizes[i] ?? 1 / node.children.length;
      if (child.kind === "group" && child.group.id === groupId && node.dir === dir) {
        if (before) children.push(fresh, next);
        else children.push(next, fresh);
        sizes.push(size / 2, size / 2);
      } else {
        children.push(next);
        sizes.push(size);
      }
    });
    return { ...node, children, sizes };
  };

  const s = get();
  update({ root: insert(s.editors.root, null), focused: id });
  // dragged to an edge, a tab moves; split from a menu, a file shows in both
  // (the running app and other one-of-a-kind tabs always move)
  const source = from ?? (tab.kind === "file" ? null : groups(get().editors.root).find((g) => g.id !== id && g.tabs.some((t) => t.id === tab.id))?.id);
  if (source) closeTab(source, tab.id);
  focusGroup(id);
  return id;
}

export function resizeSplit(splitId: string, sizes: number[]): void {
  const walk = (node: Node): Node => (node.kind === "group" ? node : node.id === splitId ? { ...node, sizes } : { ...node, children: node.children.map(walk) });
  update({ ...get().editors, root: walk(get().editors.root) });
}

/* ---------------------------------------------------------------- docks */

function setDocks(docks: Docks): void {
  set({ docks });
  persist();
}

export function toggleDock(dock: DockId, open?: boolean): void {
  const s = get();
  setDocks({ ...s.docks, [dock]: { ...s.docks[dock], open: open ?? !s.docks[dock].open } });
}

export function resizeDock(dock: DockId, size: number): void {
  const s = get();
  const limit = dock === "bottom" ? [80, window.innerHeight - 160] : [170, window.innerWidth * 0.6];
  setDocks({ ...s.docks, [dock]: { ...s.docks[dock], size: Math.round(Math.max(limit[0], Math.min(limit[1], size))) } });
}

export function dockOf(view: ViewId): DockId {
  const docks = get().docks;
  return (Object.keys(docks) as DockId[]).find((d) => docks[d].views.includes(view)) ?? "left";
}

/** Show a view: its dock opens on it. Pressing the showing one hides it. */
export function showView(view: ViewId, toggle = false): void {
  const s = get();
  const dock = dockOf(view);
  const d = s.docks[dock];
  if (toggle && d.open && d.active === view) return toggleDock(dock, false);
  setDocks({ ...s.docks, [dock]: { ...d, active: view, open: true } });
}

export function moveView(view: ViewId, to: DockId, index?: number): void {
  const s = get();
  const from = dockOf(view);
  const docks = structuredClone(s.docks);
  docks[from].views = docks[from].views.filter((v) => v !== view);
  if (docks[from].active === view) docks[from].active = docks[from].views[0] ?? null;
  const views = docks[to].views.filter((v) => v !== view);
  views.splice(index ?? views.length, 0, view);
  docks[to] = { ...docks[to], views, active: view, open: true };
  setDocks(docks);
}

export function resetLayout(): void {
  setDocks(structuredClone(DEFAULT_DOCKS));
}
