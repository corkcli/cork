// Cork's editor groups, as VS Code's services know them: each group's
// editor, the open files' models (one reference per file, however many
// groups show it), and what happens when VS Code itself opens a file (go to
// definition, a reference, an extension's command): it opens as a tab.
import type { OpenEditor } from "@codingame/monaco-vscode-editor-service-override";
import type { IReference } from "@codingame/monaco-vscode-api/vscode/vs/base/common/lifecycle";
import * as monaco from "monaco-editor";

import { openFile } from "../actions";
import { groups } from "../layout";
import { get, set } from "../store";
import { read } from "./config";

type ModelRef = IReference<Awaited<ReturnType<typeof monaco.editor.createModelReference>>["object"]>;

export const groupEditors = new Map<string, monaco.editor.IStandaloneCodeEditor>();
const models = new Map<string, Promise<ModelRef>>();
const waiting = new Map<string, Array<(editor: monaco.editor.IStandaloneCodeEditor) => void>>();

/** The focused group's editor, when it shows a file. */
export function focusedEditor(): monaco.editor.IStandaloneCodeEditor | undefined {
  const s = get();
  const editor = groupEditors.get(s.editors.focused);
  const group = groups(s.editors.root).find((g) => g.id === s.editors.focused);
  const tab = group?.tabs.find((t) => t.id === group.active);
  return tab?.kind === "file" ? editor : undefined;
}

/** A tab's path to a file URI: repo paths are relative, others absolute. */
export function uriOf(path: string): monaco.Uri {
  if (/^[a-z][a-z0-9+.-]+:/.test(path) && !/^[A-Za-z]:[\\/]/.test(path)) return monaco.Uri.parse(path);
  const root = get().repo?.root ?? "";
  return monaco.Uri.file(path.startsWith("/") || /^[A-Za-z]:[\\/]/.test(path) ? path : `${root}/${path}`);
}

export function pathOf(uri: monaco.Uri): string {
  if (uri.scheme !== "file") return uri.toString();
  const root = get().repo?.root ?? "";
  const full = uri.fsPath;
  return root && full.startsWith(`${root}/`) ? full.slice(root.length + 1) : full;
}

/** The file's model, loaded once and kept while any tab has it open. */
export function model(path: string): Promise<ModelRef> {
  let ref = models.get(path);
  if (!ref) {
    ref = monaco.editor.createModelReference(uriOf(path)) as Promise<ModelRef>;
    models.set(path, ref);
    void ref.then(
      (r) => {
        const dirty = () => {
          const d = get().dirty;
          if (Boolean(d[path]) !== r.object.isDirty()) set({ dirty: { ...d, [path]: r.object.isDirty() } });
        };
        r.object.onDidChangeDirty(dirty);
      },
      () => models.delete(path),
    );
  }
  return ref;
}

/** Drop the models no tab shows any more. */
export function releaseClosed(): void {
  const open = new Set(groups(get().editors.root).flatMap((g) => g.tabs.flatMap((t) => (t.kind === "file" ? [t.path] : []))));
  for (const [path, ref] of models) {
    if (open.has(path)) continue;
    models.delete(path);
    void ref.then((r) => r.dispose(), () => {});
    if (get().dirty[path]) {
      const { [path]: _gone, ...rest } = get().dirty;
      set({ dirty: rest });
    }
  }
}

export async function save(path: string): Promise<void> {
  const ref = await models.get(path);
  if (!ref) return;
  const textModel = ref.object.textEditorModel;
  const editor = [...groupEditors.values()].find((e) => e.getModel() === textModel);
  if (editor && textModel && read<boolean>("editor.formatOnSave", textModel.uri)) await editor.getAction("editor.action.formatDocument")?.run();
  await ref.object.save();
}

/** A group's editor showing `path`, as soon as it does. */
export function shown(groupId: string, path: string, editor: monaco.editor.IStandaloneCodeEditor): void {
  groupEditors.set(groupId, editor);
  for (const resolve of waiting.get(path) ?? []) resolve(editor);
  waiting.delete(path);
}

function whenShown(path: string): Promise<monaco.editor.IStandaloneCodeEditor> {
  for (const editor of groupEditors.values()) if (editor.getModel()?.uri.toString() === uriOf(path).toString()) return Promise.resolve(editor);
  return new Promise((resolve) => waiting.set(path, [...(waiting.get(path) ?? []), resolve]));
}

/** Open a file at a line (a search hit, a problem). */
export async function openAt(path: string, line: number, column = 1, preview = true): Promise<void> {
  openFile(path, { preview });
  const editor = await whenShown(path);
  editor.setPosition({ lineNumber: line, column });
  editor.revealLineInCenterIfOutsideViewport(line);
  editor.focus();
}

/** VS Code opening a file: a tab, then the selection it asked for. */
export const openEditor: OpenEditor = async (modelRef, options, sideBySide) => {
  const path = pathOf(modelRef.object.textEditorModel.uri);
  openFile(path, { side: sideBySide });
  const editor = await whenShown(path);
  modelRef.dispose();
  const selection = options && "selection" in options ? (options.selection as monaco.IRange | undefined) : undefined;
  if (selection) {
    const range = { startLineNumber: selection.startLineNumber, startColumn: selection.startColumn, endLineNumber: selection.endLineNumber ?? selection.startLineNumber, endColumn: selection.endColumn ?? selection.startColumn };
    editor.setSelection(range);
    editor.revealRangeInCenterIfOutsideViewport(range);
  }
  editor.focus();
  return editor as never;
};
