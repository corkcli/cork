// The main process, its preloads and the agents' MCP bridge, bundled for
// Electron's Node by esbuild. Shared by dev.mjs (watching) and build.mjs.
import * as esbuild from "esbuild";

export const entries = {
  main: "electron/main.ts",
  preload: "electron/preload.ts",
  "preview-preload": "electron/preview-preload.ts",
  "mcp-bridge": "electron/mcp-bridge.ts",
};

export function options(dev) {
  return {
    entryPoints: entries,
    outdir: "dist-electron",
    bundle: true,
    platform: "node",
    format: "cjs",
    target: "node22",
    external: ["electron"],
    sourcemap: dev ? "inline" : false,
    minify: !dev,
    logLevel: "warning",
    define: { "process.env.CORK_APP_DEV": JSON.stringify(dev ? "1" : "") },
  };
}

export async function bundleOnce(dev = false) {
  await esbuild.build(options(dev));
}

export async function bundleWatch(onRebuild) {
  const ctx = await esbuild.context({
    ...options(true),
    plugins: [{ name: "rebuilt", setup: (b) => b.onEnd((r) => r.errors.length === 0 && onRebuild()) }],
  });
  await ctx.watch();
  return ctx;
}
