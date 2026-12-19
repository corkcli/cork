// The workbench's shapes and defaults (no imports, so the store can start
// from them without a cycle).
export type ViewId = "files" | "search" | "people" | "agents" | "extensions" | "problems" | "output";
export type DockId = "left" | "right" | "bottom";

export type Dock = { views: ViewId[]; active: ViewId | null; size: number; open: boolean };
export type Docks = Record<DockId, Dock>;

export type Tab =
  | { id: string; kind: "file"; path: string; preview?: boolean }
  | { id: "preview"; kind: "preview" }
  | { id: "settings"; kind: "settings" }
  | { id: string; kind: "agent"; agentId: string }
  | { id: string; kind: "extension"; extensionId: string };

export type Group = { id: string; tabs: Tab[]; active: string | null };
export type Node = { kind: "group"; group: Group } | { kind: "split"; id: string; dir: "row" | "column"; children: Node[]; sizes: number[] };
export type Editors = { root: Node; focused: string };

export const VIEW_TITLES: Record<ViewId, string> = {
  files: "Files",
  search: "Search",
  people: "People",
  agents: "Agents",
  extensions: "Extensions",
  problems: "Problems",
  output: "Run",
};

export const DEFAULT_DOCKS: Docks = {
  left: { views: ["files", "search", "people", "extensions"], active: "files", size: 260, open: true },
  right: { views: ["agents"], active: "agents", size: 360, open: true },
  bottom: { views: ["problems", "output"], active: "output", size: 220, open: false },
};

let counter = 0;
export const newId = (prefix: string) => `${prefix}${Date.now().toString(36)}${(counter++).toString(36)}`;

export function emptyEditors(): Editors {
  const id = newId("g");
  return { root: { kind: "group", group: { id, tabs: [], active: null } }, focused: id };
}
