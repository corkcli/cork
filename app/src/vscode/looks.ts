// How things look, from VS Code's theme services: the colour theme's kind
// (the window's own colours are its CSS variables, read straight from the
// stylesheet the theme service writes), and file icons from the icon theme.
import { getService, ILanguageService, IModelService, IWorkbenchThemeService } from "@codingame/monaco-vscode-api";
import { URI } from "@codingame/monaco-vscode-api/vscode/vs/base/common/uri";
import { getIconClasses } from "@codingame/monaco-vscode-api/vscode/vs/editor/common/services/getIconClasses";
import { FileKind } from "@codingame/monaco-vscode-api/vscode/vs/platform/files/common/files";

import { get, set } from "../store";

let services: { model: IModelService; language: ILanguageService } | null = null;
const cache = new Map<string, string>();

export async function watchLooks(): Promise<void> {
  const themes = await getService(IWorkbenchThemeService);
  const applyColors = () => {
    const type = themes.getColorTheme().type;
    const dark = type === "dark" || type === "hcDark";
    document.documentElement.dataset.theme = dark ? "dark" : "light";
    window.cork.themeChanged(dark, getComputedStyle(document.body).getPropertyValue("--vscode-titleBar-activeBackground").trim());
    set({ dark });
  };
  const bump = () => {
    cache.clear();
    set({ icons: get().icons + 1 });
  };
  services = { model: await getService(IModelService), language: await getService(ILanguageService) };
  applyColors();
  bump();
  themes.onDidColorThemeChange(applyColors);
  themes.onDidFileIconThemeChange(bump);
  services.language.onDidChange(bump);
}

/** The icon theme's classes for a file or folder (by name and language). */
export function iconClasses(root: string, path: string, folder: boolean): string {
  if (!services) return folder ? "folder-icon" : "file-icon";
  const key = `${folder ? "d" : "f"}:${path}`;
  let classes = cache.get(key);
  if (classes === undefined) {
    classes = getIconClasses(services.model, services.language, URI.file(`${root}/${path}`), folder ? FileKind.FOLDER : FileKind.FILE).join(" ");
    cache.set(key, classes);
  }
  return classes;
}
