// `npm run dev`: Vite serves the renderer with hot reload, esbuild watches
// the main process, and Electron restarts when the main process changes.
import { spawn } from "node:child_process";
import electron from "electron";
import { createServer } from "vite";
import { bundleWatch } from "./bundle.mjs";

const server = await createServer({ logLevel: "warn" });
await server.listen();
const url = server.resolvedUrls?.local?.[0] ?? "http://localhost:5199/";

let app = null;
let quitting = false;
function launch() {
  if (app) {
    app.removeAllListeners("exit");
    app.kill();
  }
  app = spawn(electron, [".", ...process.argv.slice(2)], {
    stdio: "inherit",
    env: { ...process.env, VITE_DEV_SERVER_URL: url },
  });
  app.on("exit", () => {
    if (!quitting) process.exit(0);
  });
}

await bundleWatch(launch);
launch();
process.on("SIGINT", () => {
  quitting = true;
  app?.kill();
  server.close();
  process.exit(0);
});
