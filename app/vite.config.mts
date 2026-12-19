import * as fs from "node:fs";
import * as path from "node:path";

import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin } from "vite";

// The renderer. Loaded from Vite's dev server while developing and from
// cork-app://app/ in the packaged app, hence the relative base.
//
// The editor is VS Code's (through monaco-vscode-api): its CSS is imported as
// strings and injected where it is needed, its extension files are plain
// assets, and SharedArrayBuffer (the TypeScript server) needs the page
// cross-origin isolated, here and in the app's protocol handler.

const VSCODE_CSS = /node_modules\/(@codingame\/monaco-vscode|vscode|monaco-editor).*\.css$/;

const vscodeCssAsString: Plugin = {
  name: "vscode-css-as-string",
  enforce: "pre",
  async resolveId(source, importer, options) {
    const resolved = await this.resolve(source, importer, options);
    if (resolved && VSCODE_CSS.test(resolved.id)) return { ...resolved, id: `${resolved.id}?inline` };
    return undefined;
  },
};

const isolated: Plugin = {
  name: "cross-origin-isolated",
  apply: "serve",
  configureServer(server) {
    server.middlewares.use((_req, res, next) => {
      res.setHeader("Cross-Origin-Embedder-Policy", "credentialless");
      res.setHeader("Cross-Origin-Opener-Policy", "same-origin");
      res.setHeader("Cross-Origin-Resource-Policy", "cross-origin");
      next();
    });
  },
};

// the extension host's iframe is an .html file inside a package: serve it as is
const rawHtml: Plugin = {
  name: "raw-package-html",
  apply: "serve",
  configureServer(server) {
    return () => {
      server.middlewares.use((req, res, next) => {
        const pathname = req.originalUrl ? new URL(req.originalUrl, "http://x").pathname : "";
        if (pathname.endsWith(".html") && pathname.includes("/node_modules/")) {
          const file = pathname.startsWith("/@fs/") ? pathname.slice(4) : path.join(import.meta.dirname, pathname);
          if (fs.existsSync(file)) {
            res.setHeader("Content-Type", "text/html");
            res.end(fs.readFileSync(file));
            return;
          }
        }
        next();
      });
    };
  },
};

export default defineConfig({
  base: "./",
  plugins: [vscodeCssAsString, isolated, rawHtml, react()],
  worker: { format: "es" },
  build: { outDir: "dist", emptyOutDir: true, target: "esnext", chunkSizeWarningLimit: 16384, assetsInlineLimit: 0 },
  optimizeDeps: {
    include: [
      "@codingame/monaco-vscode-api",
      "@codingame/monaco-vscode-api/extensions",
      "@codingame/monaco-vscode-api/monaco",
      "vscode/localExtensionHost",
      "vscode-textmate",
      "vscode-oniguruma",
      "marked",
    ],
  },
  resolve: { dedupe: ["vscode", "monaco-editor"] },
  server: { port: 5199, strictPort: true },
});
