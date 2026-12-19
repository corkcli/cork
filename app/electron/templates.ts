// New projects from a template: a folder under ~/Cork, the template's files
// (Next.js through its own creator, the rest written here so they start in
// seconds), its packages installed, and a first commit, so every change an
// agent makes after it shows as a change.
import { spawn } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

import type { CreateProject, Template } from "../shared/types";
import { run, shellEnv } from "./env";

export const TEMPLATES: Template[] = [
  { id: "nextjs", name: "Next.js app", blurb: "A full web app: pages, an API, React and Tailwind.", tags: ["Web", "React"] },
  { id: "vite-react", name: "React site", blurb: "A fast single-page site with React and Vite.", tags: ["Web", "React"] },
  { id: "static", name: "Website", blurb: "Plain HTML, CSS and JavaScript. Nothing to learn.", tags: ["Web"] },
  { id: "express", name: "API", blurb: "A Node server with Express, ready for routes.", tags: ["Backend", "Node"] },
  { id: "fastapi", name: "Python API", blurb: "FastAPI with automatic docs at /docs.", tags: ["Backend", "Python"], needs: "python3" },
  { id: "docker", name: "Docker container", blurb: "A container with a web server and a database, one command to run.", tags: ["Containers"], needs: "docker" },
  { id: "blank", name: "Empty project", blurb: "A folder and a git repo. Describe the rest.", tags: [] },
  { id: "github", name: "From GitHub", blurb: "Clone a repository and run it.", tags: [] },
];

export function projectsHome(): string {
  return path.join(os.homedir(), "Cork");
}

export function slug(name: string): string {
  return (
    name
      .toLowerCase()
      .replace(/['"]/g, "")
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 48) || "project"
  );
}

/** Which templates this computer can make (Docker and Python need them installed). */
export async function available(): Promise<Record<string, boolean>> {
  const has = async (bin: string) => (await run(process.platform === "win32" ? "where" : "which", [bin], { timeoutMs: 4000 })).code === 0;
  const [docker, python] = await Promise.all([has("docker"), has(process.platform === "win32" ? "python" : "python3")]);
  return Object.fromEntries(TEMPLATES.map((t) => [t.id, t.needs === "docker" ? docker : t.needs === "python3" ? python : true]));
}

type Log = (text: string) => void;

function sh(command: string, cwd: string, log: Log): Promise<void> {
  return new Promise((resolve, reject) => {
    log(`\n$ ${command}\n`);
    const child = spawn(command, { cwd, shell: true, env: { ...shellEnv(), CI: "1", npm_config_yes: "true", FORCE_COLOR: "0", NO_COLOR: "1" }, windowsHide: true });
    child.stdout.on("data", (b: Buffer) => log(b.toString("utf8")));
    child.stderr.on("data", (b: Buffer) => log(b.toString("utf8")));
    child.on("error", reject);
    child.on("exit", (code) => (code === 0 ? resolve() : reject(new Error(`${command.split(" ").slice(0, 3).join(" ")} failed (${code})`))));
  });
}

function write(dir: string, files: Record<string, string>): void {
  for (const [rel, text] of Object.entries(files)) {
    const full = path.join(dir, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, text.replace(/^\n/, ""));
  }
}

const title = (name: string) => name.replace(/[-_]+/g, " ").replace(/\b\w/g, (c) => c.toUpperCase());

/** A tiny server that serves the folder and reloads the page on a change. */
const LIVE_SERVER = `
// Serves this folder and reloads the page when a file changes.
const http = require("http"), fs = require("fs"), path = require("path");
const port = Number(process.env.PORT) || 3000;
let version = Date.now();
fs.watch(__dirname, { recursive: true }, () => (version = Date.now()));
const types = { ".html": "text/html", ".css": "text/css", ".js": "text/javascript", ".svg": "image/svg+xml", ".png": "image/png", ".jpg": "image/jpeg", ".json": "application/json" };
http.createServer((req, res) => {
  if (req.url === "/__version") return res.end(String(version));
  const url = req.url.split("?")[0];
  const file = path.join(__dirname, url === "/" ? "index.html" : url);
  if (!file.startsWith(__dirname)) return res.writeHead(403).end();
  fs.readFile(file, (err, body) => {
    if (err) return res.writeHead(404).end("not found");
    if (file.endsWith(".html")) body = String(body).replace("</body>", "<script>let v;setInterval(async()=>{const n=await(await fetch('/__version')).text();if(v&&n!==v)location.reload();v=n},500)</script></body>");
    res.writeHead(200, { "content-type": types[path.extname(file)] || "application/octet-stream" }).end(body);
  });
}).listen(port, () => console.log(\`Ready on http://localhost:\${port}/\`));
`;

async function scaffold(template: string, dir: string, name: string, request: CreateProject, log: Log): Promise<void> {
  const parent = path.dirname(dir);
  const folder = path.basename(dir);
  const pretty = title(name);
  switch (template) {
    case "nextjs":
      await sh(`npx --yes create-next-app@latest ${folder} --ts --tailwind --eslint --app --src-dir --import-alias "@/*" --use-npm --yes`, parent, log);
      return;
    case "vite-react":
      write(dir, {
        "package.json": JSON.stringify({ name: folder, private: true, type: "module", scripts: { dev: "vite", build: "vite build", preview: "vite preview" } }, null, 2) + "\n",
        "index.html": `<!doctype html>\n<html lang="en">\n  <head>\n    <meta charset="UTF-8" />\n    <meta name="viewport" content="width=device-width, initial-scale=1.0" />\n    <title>${pretty}</title>\n  </head>\n  <body>\n    <div id="root"></div>\n    <script type="module" src="/src/main.tsx"></script>\n  </body>\n</html>\n`,
        "vite.config.ts": `import react from "@vitejs/plugin-react";\nimport { defineConfig } from "vite";\n\nexport default defineConfig({ plugins: [react()] });\n`,
        "tsconfig.json": JSON.stringify({ compilerOptions: { target: "ES2022", lib: ["ES2022", "DOM", "DOM.Iterable"], module: "ESNext", moduleResolution: "bundler", jsx: "react-jsx", strict: true, skipLibCheck: true, noEmit: true }, include: ["src"] }, null, 2) + "\n",
        "src/main.tsx": `import { StrictMode } from "react";\nimport { createRoot } from "react-dom/client";\n\nimport { App } from "./App";\nimport "./index.css";\n\ncreateRoot(document.getElementById("root")!).render(\n  <StrictMode>\n    <App />\n  </StrictMode>,\n);\n`,
        "src/App.tsx": `import { useState } from "react";\n\nexport function App() {\n  const [count, setCount] = useState(0);\n  return (\n    <main>\n      <h1>${pretty}</h1>\n      <p>Edit <code>src/App.tsx</code>, or ask an agent to.</p>\n      <button onClick={() => setCount((c) => c + 1)}>Clicked {count} times</button>\n    </main>\n  );\n}\n`,
        "src/index.css": `:root { font-family: system-ui, sans-serif; color-scheme: light dark; }\nbody { margin: 0; min-height: 100vh; display: grid; place-items: center; }\nmain { text-align: center; }\nbutton { font: inherit; padding: 0.6em 1.2em; border-radius: 8px; border: 1px solid #8884; cursor: pointer; }\n`,
        ".gitignore": "node_modules\ndist\n",
      });
      await sh("npm install react react-dom && npm install -D vite @vitejs/plugin-react typescript @types/react @types/react-dom", dir, log);
      return;
    case "static":
      write(dir, {
        "package.json": JSON.stringify({ name: folder, private: true, scripts: { dev: "node serve.js" } }, null, 2) + "\n",
        "serve.js": LIVE_SERVER,
        "index.html": `<!doctype html>\n<html lang="en">\n<head>\n  <meta charset="utf-8" />\n  <meta name="viewport" content="width=device-width, initial-scale=1" />\n  <title>${pretty}</title>\n  <link rel="stylesheet" href="/style.css" />\n</head>\n<body>\n  <main>\n    <h1>${pretty}</h1>\n    <p>Describe what you want and an agent builds it.</p>\n  </main>\n  <script src="/script.js"></script>\n</body>\n</html>\n`,
        "style.css": `body { margin: 0; font-family: system-ui, sans-serif; min-height: 100vh; display: grid; place-items: center; }\nmain { text-align: center; padding: 2rem; }\n`,
        "script.js": "// Your page's JavaScript.\n",
        ".gitignore": "node_modules\n",
      });
      return;
    case "express":
      write(dir, {
        "package.json": JSON.stringify({ name: folder, private: true, type: "module", scripts: { dev: "node --watch index.js", start: "node index.js" } }, null, 2) + "\n",
        "index.js": `import express from "express";\n\nconst app = express();\napp.use(express.json());\n\napp.get("/", (_req, res) => res.json({ name: "${pretty}", ok: true }));\n\napp.get("/hello/:name", (req, res) => res.json({ message: \`Hello, \${req.params.name}!\` }));\n\nconst port = Number(process.env.PORT) || 3000;\napp.listen(port, () => console.log(\`Ready on http://localhost:\${port}/\`));\n`,
        ".gitignore": "node_modules\n.env\n",
      });
      await sh("npm install express", dir, log);
      return;
    case "fastapi":
      write(dir, {
        "main.py": `from fastapi import FastAPI\n\napp = FastAPI(title="${pretty}")\n\n\n@app.get("/")\ndef root():\n    return {"name": "${pretty}", "ok": True}\n\n\n@app.get("/hello/{name}")\ndef hello(name: str):\n    return {"message": f"Hello, {name}!"}\n`,
        "requirements.txt": "fastapi\nuvicorn[standard]\n",
        ".gitignore": ".venv\n__pycache__\n.env\n",
      });
      await sh(process.platform === "win32" ? "python -m venv .venv && .venv\\Scripts\\pip install -r requirements.txt" : "python3 -m venv .venv && .venv/bin/pip install -q -r requirements.txt", dir, log);
      return;
    case "docker":
      write(dir, {
        "compose.yaml": `services:\n  web:\n    build: .\n    ports:\n      - "8080:80"\n    depends_on:\n      - db\n  db:\n    image: postgres:17-alpine\n    environment:\n      POSTGRES_PASSWORD: postgres\n      POSTGRES_DB: ${folder.replace(/-/g, "_")}\n    ports:\n      - "5432:5432"\n`,
        Dockerfile: `FROM nginx:alpine\nCOPY site /usr/share/nginx/html\nEXPOSE 80\n`,
        "site/index.html": `<!doctype html>\n<html lang="en">\n<head><meta charset="utf-8" /><title>${pretty}</title></head>\n<body style="font-family: system-ui; display: grid; place-items: center; min-height: 100vh; margin: 0">\n  <h1>${pretty} is running in a container</h1>\n</body>\n</html>\n`,
        ".gitignore": ".env\n",
      });
      return;
    case "github": {
      if (!request.repoUrl) throw new Error("Paste the repository's address.");
      await sh(`git clone ${JSON.stringify(request.repoUrl)} ${JSON.stringify(folder)}`, parent, log);
      return;
    }
    default:
      write(dir, { "README.md": `# ${pretty}\n\n${request.prompt ?? ""}\n` });
  }
}

/** Make the project and return its folder. */
export async function create(request: CreateProject, log: Log): Promise<string> {
  const home = projectsHome();
  fs.mkdirSync(home, { recursive: true });
  const base = slug(request.name || (request.repoUrl ? path.basename(request.repoUrl).replace(/\.git$/, "") : request.template));
  let folder = base;
  for (let i = 2; fs.existsSync(path.join(home, folder)); i++) folder = `${base}-${i}`;
  const dir = path.join(home, folder);
  if (request.template !== "nextjs" && request.template !== "github") fs.mkdirSync(dir, { recursive: true });
  log(`Making ${folder} in ${home}\n`);
  await scaffold(request.template, dir, request.name || folder, request, log);
  // a first commit: what the agents change from here shows as their change
  if (!fs.existsSync(path.join(dir, ".git"))) await sh("git init -q -b main", dir, log).catch(() => {});
  const status = await run("git", ["-C", dir, "status", "--porcelain"], { timeoutMs: 10_000 });
  if (status.stdout.trim()) {
    await run("git", ["-C", dir, "add", "-A"], { timeoutMs: 20_000 });
    const name = TEMPLATES.find((t) => t.id === request.template)?.name ?? "a template";
    const commit = await run("git", ["-C", dir, "commit", "-q", "-m", `Start from Cork's ${name} template`], { timeoutMs: 20_000 });
    if (commit.code !== 0) log("\n(no first commit: git has no name and email set on this computer)\n");
  }
  log("\nDone.\n");
  return dir;
}
