// Monaco, VS Code's editor, loaded the first time the code view opens so the
// app starts on the preview at full speed.
import * as monaco from "monaco-editor";
import EditorWorker from "monaco-editor/editor/editor.worker?worker";
import CssWorker from "monaco-editor/language/css/css.worker?worker";
import HtmlWorker from "monaco-editor/language/html/html.worker?worker";
import JsonWorker from "monaco-editor/language/json/json.worker?worker";
import TsWorker from "monaco-editor/language/typescript/ts.worker?worker";

self.MonacoEnvironment = {
  getWorker(_id: string, label: string) {
    if (label === "json") return new JsonWorker();
    if (label === "css" || label === "scss" || label === "less") return new CssWorker();
    if (label === "html" || label === "handlebars" || label === "razor") return new HtmlWorker();
    if (label === "typescript" || label === "javascript") return new TsWorker();
    return new EditorWorker();
  },
};

// the repo's own types are not loaded here, so imports would all read as
// errors: keep syntax checks, drop the rest
for (const defaults of [monaco.typescript.typescriptDefaults, monaco.typescript.javascriptDefaults]) {
  defaults.setDiagnosticsOptions({ noSemanticValidation: true, noSyntaxValidation: false, noSuggestionDiagnostics: true });
  defaults.setCompilerOptions({ jsx: monaco.typescript.JsxEmit.Preserve, target: monaco.typescript.ScriptTarget.ESNext, allowJs: true, allowNonTsExtensions: true });
}

monaco.editor.defineTheme("cork-light", {
  base: "vs",
  inherit: true,
  rules: [],
  colors: {
    "editor.background": "#ffffff",
    "editor.lineHighlightBackground": "#f6f6f8",
    "editorLineNumber.foreground": "#b4b4bd",
    "editorLineNumber.activeForeground": "#5c5c66",
    "editorIndentGuide.background1": "#ececf0",
    "editor.selectionBackground": "#cfe8ff",
    "editorCursor.foreground": "#17171a",
  },
});
monaco.editor.defineTheme("cork-dark", {
  base: "vs-dark",
  inherit: true,
  rules: [],
  colors: {
    "editor.background": "#0e0e10",
    "editor.lineHighlightBackground": "#17171b",
    "editorLineNumber.foreground": "#45454f",
    "editorLineNumber.activeForeground": "#a6a6b0",
    "editorIndentGuide.background1": "#1f1f25",
    "editor.selectionBackground": "#26415f",
    "editorCursor.foreground": "#ededf0",
  },
});

export { monaco };
