// VS Code's editor machinery, without VS Code's window: its TextMate
// grammars and themes, file icon themes, settings.json and keybindings.json,
// language features, and the extension host, so VS Code extensions run here
// as they do there. Cork draws everything around the editor itself.
//
// `initialize` runs once per window, for the repo the window opened with; a
// different repo reloads the window.
import { getService, initialize, IWorkbenchThemeService, LogLevel } from "@codingame/monaco-vscode-api";
import { ExtensionHostKind, registerExtension } from "@codingame/monaco-vscode-api/extensions";
import getConfigurationServiceOverride from "@codingame/monaco-vscode-configuration-service-override";
import getDialogsServiceOverride from "@codingame/monaco-vscode-dialogs-service-override";
import getEditorServiceOverride, { type OpenEditor } from "@codingame/monaco-vscode-editor-service-override";
import getEnvironmentServiceOverride from "@codingame/monaco-vscode-environment-service-override";
import getExtensionGalleryServiceOverride from "@codingame/monaco-vscode-extension-gallery-service-override";
import getExtensionServiceOverride from "@codingame/monaco-vscode-extensions-service-override";
import { registerCustomProvider, registerFileSystemOverlay } from "@codingame/monaco-vscode-files-service-override";
import getKeybindingsServiceOverride from "@codingame/monaco-vscode-keybindings-service-override";
import getLanguagesServiceOverride from "@codingame/monaco-vscode-languages-service-override";
import getLifecycleServiceOverride from "@codingame/monaco-vscode-lifecycle-service-override";
import getLogServiceOverride from "@codingame/monaco-vscode-log-service-override";
import getModelServiceOverride from "@codingame/monaco-vscode-model-service-override";
import getNotificationsServiceOverride from "@codingame/monaco-vscode-notifications-service-override";
import getSearchServiceOverride from "@codingame/monaco-vscode-search-service-override";
import getSecretStorageServiceOverride from "@codingame/monaco-vscode-secret-storage-service-override";
import getSnippetsServiceOverride from "@codingame/monaco-vscode-snippets-service-override";
import getStorageServiceOverride from "@codingame/monaco-vscode-storage-service-override";
import getTextmateServiceOverride from "@codingame/monaco-vscode-textmate-service-override";
import getThemeServiceOverride from "@codingame/monaco-vscode-theme-service-override";
import getWorkingCopyServiceOverride from "@codingame/monaco-vscode-working-copy-service-override";
import * as monaco from "monaco-editor";
import "vscode/localExtensionHost";

// what VS Code ships built in: every language's grammar, the default themes
// and icons, and the language features that run without a server
import "@codingame/monaco-vscode-all-language-default-extensions";
import "@codingame/monaco-vscode-theme-defaults-default-extension";
import "@codingame/monaco-vscode-theme-seti-default-extension";
import "@codingame/monaco-vscode-json-language-features-default-extension";
import "@codingame/monaco-vscode-css-language-features-default-extension";
import "@codingame/monaco-vscode-html-language-features-default-extension";
import "@codingame/monaco-vscode-typescript-language-features-default-extension";
import "@codingame/monaco-vscode-markdown-language-features-default-extension";
import "@codingame/monaco-vscode-emmet-default-extension";
import "@codingame/monaco-vscode-configuration-editing-default-extension";
import "@codingame/monaco-vscode-npm-default-extension";
import "@codingame/monaco-vscode-git-base-default-extension";

import corkDark from "../../themes/cork-dark.json?url";
import corkLight from "../../themes/cork-light.json?url";
import darkModern from "../../themes/dark_modern.json?url";
import darkPlus from "../../themes/dark_plus.json?url";
import darkVs from "../../themes/dark_vs.json?url";
import lightModern from "../../themes/light_modern.json?url";
import lightPlus from "../../themes/light_plus.json?url";
import lightVs from "../../themes/light_vs.json?url";
import { DiskProvider } from "./disk";

/** Holds a worker's URL: named Worker so Vite bundles what it points at. */
class Worker {
  constructor(
    public url: string | URL,
    public options?: WorkerOptions,
  ) {}
}

const workers: Partial<Record<string, Worker>> = {
  editorWorkerService: new Worker(new URL("monaco-editor/esm/vs/editor/editor.worker.js", import.meta.url), { type: "module" }),
  extensionHostWorkerMain: new Worker(new URL("@codingame/monaco-vscode-api/workers/extensionHost.worker", import.meta.url), { type: "module" }),
  TextMateWorker: new Worker(new URL("@codingame/monaco-vscode-textmate-service-override/worker", import.meta.url), { type: "module" }),
  LocalFileSearchWorker: new Worker(new URL("@codingame/monaco-vscode-search-service-override/worker", import.meta.url), { type: "module" }),
};

window.MonacoEnvironment = {
  getWorkerUrl: (_module: string, label: string) => workers[label]?.url.toString(),
  getWorkerOptions: (_module: string, label: string) => workers[label]?.options,
};

/** Cork's defaults, under the person's settings.json (which starts empty). */
export const DEFAULT_SETTINGS: Record<string, unknown> = {
  "workbench.colorTheme": "Cork Dark",
  "workbench.preferredDarkColorTheme": "Cork Dark",
  "workbench.preferredLightColorTheme": "Cork Light",
  "workbench.iconTheme": "vs-seti",
  "window.autoDetectColorScheme": false,
  "editor.fontFamily": '"SF Mono", "JetBrains Mono", Menlo, Consolas, monospace',
  "editor.fontSize": 13,
  "editor.lineHeight": 20,
  "editor.fontLigatures": true,
  "editor.cursorSmoothCaretAnimation": "on",
  "editor.cursorBlinking": "smooth",
  "editor.smoothScrolling": true,
  "editor.minimap.enabled": false,
  "editor.stickyScroll.enabled": true,
  "editor.bracketPairColorization.enabled": true,
  "editor.guides.bracketPairs": "active",
  "editor.renderLineHighlight": "line",
  "editor.scrollBeyondLastLine": false,
  "editor.padding.top": 8,
  "editor.scrollbar.verticalScrollbarSize": 10,
  "editor.scrollbar.horizontalScrollbarSize": 10,
  "editor.overviewRulerBorder": false,
  "files.autoSave": "off",
  "typescript.tsserver.web.projectWideIntellisense.enabled": true,
  "chat.disableAIFeatures": true,
  "extensions.ignoreRecommendations": true,
  "telemetry.telemetryLevel": "off",
};

export type Engine = { monaco: typeof monaco; root: string };

let started: Promise<Engine> | null = null;

/** VS Code's services for this window's repo, started once. */
export function startEngine(root: string, openEditor: OpenEditor): Promise<Engine> {
  started ??= boot(root, openEditor);
  return started;
}

async function boot(root: string, openEditor: OpenEditor): Promise<Engine> {
  // the repo on disk, and the person's own files (settings.json,
  // keybindings.json, snippets, installed extensions and their state) in the
  // app's folder, read before the services start so the theme is right from
  // the first frame
  registerFileSystemOverlay(1, new DiskProvider("file"));
  registerCustomProvider("vscode-userdata", new DiskProvider("vscode-userdata"));
  registerCorkThemes();

  const folderUri = monaco.Uri.file(root);
  await initialize(
    {
      ...getLogServiceOverride(),
      ...getEnvironmentServiceOverride(),
      ...getLifecycleServiceOverride(),
      ...getStorageServiceOverride(),
      ...getExtensionServiceOverride({ enableWorkerExtensionHost: true }),
      ...getExtensionGalleryServiceOverride({ webOnly: true }),
      ...getModelServiceOverride(),
      ...getEditorServiceOverride(openEditor),
      ...getConfigurationServiceOverride(),
      ...getKeybindingsServiceOverride(),
      ...getLanguagesServiceOverride(),
      ...getTextmateServiceOverride(),
      ...getThemeServiceOverride(),
      ...getSnippetsServiceOverride(),
      ...getNotificationsServiceOverride(),
      ...getDialogsServiceOverride(),
      ...getSecretStorageServiceOverride(),
      ...getWorkingCopyServiceOverride(),
      ...getSearchServiceOverride(),
    },
    undefined,
    {
      workspaceProvider: {
        trusted: true,
        workspace: { folderUri },
        open: async () => false,
      },
      configurationDefaults: DEFAULT_SETTINGS,
      developmentOptions: { logLevel: LogLevel.Warning },
      productConfiguration: {
        nameShort: "Cork",
        nameLong: "Cork",
        applicationName: "cork",
        dataFolderName: ".cork-app",
        extensionsGallery: {
          serviceUrl: "https://open-vsx.org/vscode/gallery",
          resourceUrlTemplate: "https://open-vsx.org/vscode/unpkg/{publisher}/{name}/{version}/{path}",
          extensionUrlTemplate: "https://open-vsx.org/vscode/gallery/{publisher}/{name}/latest",
          controlUrl: "",
          nlsBaseUrl: "",
        },
      },
    },
  );

  return { monaco, root };
}

/** Cork Dark and Cork Light, as a built-in theme extension: any other
 * VS Code theme sits beside them in the picker. */
function registerCorkThemes(): void {
  const { registerFileUrl } = registerExtension(
    {
      name: "cork-themes",
      publisher: "corkcli",
      version: "1.0.0",
      engines: { vscode: "*" },
      contributes: {
        themes: [
          { id: "Cork Dark", label: "Cork Dark", uiTheme: "vs-dark", path: "./cork-dark.json" },
          { id: "Cork Light", label: "Cork Light", uiTheme: "vs", path: "./cork-light.json" },
        ],
      },
    },
    ExtensionHostKind.LocalProcess,
    { system: true },
  );
  const files: Record<string, string> = {
    "cork-dark.json": corkDark,
    "cork-light.json": corkLight,
    "dark_modern.json": darkModern,
    "dark_plus.json": darkPlus,
    "dark_vs.json": darkVs,
    "light_modern.json": lightModern,
    "light_plus.json": lightPlus,
    "light_vs.json": lightVs,
  };
  for (const [name, url] of Object.entries(files)) registerFileUrl(`/${name}`, new URL(url, import.meta.url).toString());
}

export async function themeService() {
  return getService(IWorkbenchThemeService);
}
