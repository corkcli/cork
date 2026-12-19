// What a project runs, Railway style: every service found in the repo (each
// app's dev script, an API, a compose file's containers and databases, a
// Python server), each started, stopped and watched on its own, several at
// once. One web service is the preview.
import { type ChildProcess, spawn } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";

import type { PreviewState, PreviewTarget, Service, ServiceKind, ServiceState, ServicesSnapshot } from "../shared/types";
import { shellEnv } from "./env";

/** How likely a script is to be what a person wants running. */
const SCRIPT_RANK: Record<string, number> = { dev: 6, web: 5, start: 4, serve: 2, preview: 1 };
/** Folders that hold the app people look at, and those that hold what serves it. */
const APP_DIRS = /(^|\/)(web|app|apps|frontend|client|site|www|ui|expo-app|mobile|dashboard)([-_/]|$)/i;
const BACKEND_DIRS = /(^|\/)(functions|server|api|backend|worker|workers|lambda|infra|scripts|tools)([-_/]|$)/i;
const FRAMEWORKS = ["next", "vite", "react-scripts", "expo", "astro", "nuxt", "@sveltejs/kit", "remix", "@remix-run/dev", "gatsby", "webpack-dev-server", "parcel"];
const SERVERS = ["express", "fastify", "hono", "koa", "@nestjs/core", "@hapi/hapi"];
const DATABASES = /^(postgres|mysql|mariadb|mongo|redis|valkey|memcached|clickhouse|elasticsearch|rabbitmq|minio)/i;
const SKIP = new Set(["node_modules", ".git", "dist", "build", "target", ".next", "out", ".venv", "venv", "__pycache__"]);

function manager(dir: string, root: string): string {
  for (const at of [dir, root]) {
    if (fs.existsSync(path.join(at, "pnpm-lock.yaml"))) return "pnpm";
    if (fs.existsSync(path.join(at, "yarn.lock"))) return "yarn";
    if (fs.existsSync(path.join(at, "bun.lockb")) || fs.existsSync(path.join(at, "bun.lock"))) return "bun";
  }
  return "npm";
}

const read = (file: string) => {
  try {
    return fs.readFileSync(file, "utf8");
  } catch {
    return "";
  }
};

/** Every service in the repo, likeliest first. */
export function detect(root: string): Service[] {
  const found: Array<Service & { score: number }> = [];
  const add = (s: Omit<Service, "id">, score: number) => found.push({ ...s, id: `${s.dir}|${s.command}`, score });

  const look = (rel: string, depth: number) => {
    const dir = path.join(root, rel);
    const where = rel || path.basename(root);

    const pkgText = read(path.join(dir, "package.json"));
    if (pkgText) {
      try {
        const json = JSON.parse(pkgText) as { name?: string; scripts?: Record<string, string>; dependencies?: Record<string, string>; devDependencies?: Record<string, string> };
        const scripts = json.scripts ?? {};
        const deps = { ...(json.dependencies ?? {}), ...(json.devDependencies ?? {}) };
        const framework = FRAMEWORKS.find((name) => deps[name]);
        const server = SERVERS.find((name) => deps[name]);
        const expo = Boolean(deps.expo);
        const pm = manager(dir, root);
        // the best script per folder is the service; the rest are other ways to run it
        const ranked = Object.entries(scripts)
          .map(([script, body]) => ({ script, rank: expo && /--web\b/.test(body) ? 7 : SCRIPT_RANK[script] }))
          .filter((x) => x.rank !== undefined)
          .sort((a, b) => b.rank! - a.rank!);
        for (const [i, { script, rank }] of ranked.entries()) {
          const kind: ServiceKind = framework ? "web" : server || BACKEND_DIRS.test(rel) ? "api" : "web";
          const score = rank! + (framework ? 4 : 0) + (APP_DIRS.test(rel) ? 3 : 0) - (BACKEND_DIRS.test(rel) ? 6 : 0) - depth - i * 10;
          add({ name: i === 0 ? where : `${where} · ${script}`, kind, dir: rel || ".", command: `${pm} run ${script}`, framework: framework ?? server, alternate: i > 0 }, score);
        }
      } catch {
        /* a package.json that does not parse */
      }
    }

    // containers: a compose file's services, or a lone Dockerfile
    const compose = ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"].find((f) => fs.existsSync(path.join(dir, f)));
    if (compose) {
      const text = read(path.join(dir, compose));
      const block = text.split(/^services:\s*$/m)[1] ?? "";
      for (const m of block.matchAll(/^ {2}([A-Za-z0-9._-]+):\s*$/gm)) {
        const name = m[1];
        const body = block.slice(m.index! + m[0].length).split(/^ {2}\S/m)[0];
        const image = /^\s+image:\s*["']?([^\s"']+)/m.exec(body)?.[1] ?? "";
        const port = /(\d{2,5}):\d{2,5}/.exec(/ports:[\s\S]*?(?=^\s{4}\S|$(?![\s\S]))/m.exec(body)?.[0] ?? "")?.[1];
        add({ name, kind: DATABASES.test(image) || DATABASES.test(name) ? "database" : "container", dir: rel || ".", command: `docker compose -f ${compose} up ${name}`, image: image || undefined, port: port ? Number(port) : undefined }, 3 - depth);
      }
    } else if (fs.existsSync(path.join(dir, "Dockerfile")) && !pkgText) {
      const tag = `cork-${path.basename(dir).toLowerCase().replace(/[^a-z0-9-]/g, "-")}`;
      const expose = /^EXPOSE\s+(\d+)/m.exec(read(path.join(dir, "Dockerfile")))?.[1] ?? "8080";
      add({ name: `${where} · container`, kind: "container", dir: rel || ".", command: `docker build -t ${tag} . && docker run --rm -p ${expose}:${expose} ${tag}`, port: Number(expose) }, 2 - depth);
    }

    // Python servers
    if (fs.existsSync(path.join(dir, "manage.py"))) add({ name: `${where} · django`, kind: "api", dir: rel || ".", command: `${python(dir)} manage.py runserver`, framework: "django" }, 5 - depth);
    for (const file of ["main.py", "app.py", "server.py"]) {
      const text = read(path.join(dir, file));
      if (!text) continue;
      const mod = file.replace(/\.py$/, "");
      if (/FastAPI\(/.test(text)) add({ name: `${where} · fastapi`, kind: "api", dir: rel || ".", command: `${python(dir)} -m uvicorn ${mod}:app --reload`, framework: "fastapi" }, 5 - depth);
      else if (/Flask\(/.test(text)) add({ name: `${where} · flask`, kind: "api", dir: rel || ".", command: `${python(dir)} -m flask --app ${mod} run --debug`, framework: "flask" }, 5 - depth);
    }

    if (depth === 2) return;
    let entries: fs.Dirent[] = [];
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      if (!entry.isDirectory() || entry.name.startsWith(".") || SKIP.has(entry.name)) continue;
      look(rel ? `${rel}/${entry.name}` : entry.name, depth + 1);
    }
  };
  look("", 0);
  const seen = new Set<string>();
  return found
    .sort((a, b) => b.score - a.score)
    .filter((s) => !seen.has(s.id) && seen.add(s.id))
    .map(({ score: _score, ...service }) => service);
}

/** The project's own Python, when it has a virtualenv. */
function python(dir: string): string {
  for (const venv of [".venv", "venv"]) {
    const bin = process.platform === "win32" ? path.join(dir, venv, "Scripts", "python.exe") : path.join(dir, venv, "bin", "python");
    if (fs.existsSync(bin)) return JSON.stringify(bin);
  }
  return process.platform === "win32" ? "python" : "python3";
}

const ADDRESS = /https?:\/\/(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\]):(\d{2,5})(\/[^\s'"]*)?/;
const UVICORN = /Uvicorn running on https?:\/\/[^:]+:(\d+)|Running on https?:\/\/[^:]+:(\d+)|Starting development server at https?:\/\/[^:]+:(\d+)/;
// eslint-disable-next-line no-control-regex
const ANSI = /\x1b\[[0-9;?]*[A-Za-z]/g;
const asTarget = (s: Service): PreviewTarget => ({ dir: s.dir, command: s.command, label: s.name });

export class Services {
  private list: Service[];
  private states = new Map<string, ServiceState>();
  private children = new Map<string, ChildProcess>();
  /** the web service the preview shows */
  private preview: string | null = null;
  private emitTimer: NodeJS.Timeout | null = null;

  constructor(
    private readonly root: string,
    private readonly emit: (snapshot: ServicesSnapshot, preview: PreviewState) => void,
  ) {
    this.list = detect(root);
  }

  /** Look again (a template just wrote files, an agent added a service). */
  refresh(): void {
    const running = this.list.filter((s) => this.children.has(s.id));
    const next = detect(this.root);
    for (const s of running) if (!next.some((n) => n.id === s.id)) next.push(s);
    this.list = next;
    this.changed();
  }

  snapshot(): ServicesSnapshot {
    return {
      services: this.list,
      states: Object.fromEntries(this.list.map((s) => [s.id, this.states.get(s.id) ?? { status: "stopped", log: "" }])),
      preview: this.preview,
    };
  }

  /** The preview, as the window's Preview reads it. */
  previewState(): PreviewState {
    const targets = this.list.filter((s) => (s.kind === "web" || s.kind === "api") && !s.alternate).concat(this.list.filter((s) => s.alternate)).map(asTarget);
    const service = this.preview ? this.list.find((s) => s.id === this.preview) : undefined;
    const state = service ? this.states.get(service.id) : undefined;
    if (!service || !state || state.status === "stopped") return { state: "idle", targets };
    const target = asTarget(service);
    if (state.status === "running" && state.url) return { state: "running", target, url: state.url, log: state.log, targets };
    if (state.status === "starting" || state.status === "running") return { state: "starting", target, log: state.log, targets };
    return { state: "failed", target, log: state.log, targets };
  }

  private changed(now = false): void {
    const send = () => {
      this.emitTimer = null;
      this.emit(this.snapshot(), this.previewState());
    };
    if (now) {
      if (this.emitTimer) clearTimeout(this.emitTimer);
      send();
    } else if (!this.emitTimer) this.emitTimer = setTimeout(send, 120);
  }

  /** The preview: the given target (or the likeliest web service), started. */
  startPreview(target?: PreviewTarget): void {
    let service = target ? this.list.find((s) => s.dir === target.dir && s.command === target.command) : this.list.find((s) => s.kind === "web" && !s.alternate) ?? this.list[0];
    if (target && !service) {
      service = { id: `${target.dir}|${target.command}`, name: target.label, kind: "web", dir: target.dir, command: target.command };
      this.list.push(service);
    }
    if (!service) {
      this.changed(true);
      return;
    }
    if (this.preview && this.preview !== service.id) this.stop(this.preview);
    this.preview = service.id;
    this.start(service.id);
  }

  stopPreview(): void {
    if (this.preview) this.stop(this.preview);
  }

  start(id: string): void {
    const service = this.list.find((s) => s.id === id);
    if (!service) return;
    this.stop(id, true);
    const cwd = path.join(this.root, service.dir);
    const state: ServiceState = { status: "starting", log: "", startedAt: Date.now(), url: service.port ? `http://localhost:${service.port}/` : undefined };
    this.states.set(id, state);
    const append = (text: string) => {
      state.log = (state.log + text.replace(ANSI, "")).slice(-40_000);
    };
    const isNode = /^(npm|pnpm|yarn|bun) /.test(service.command);
    const needsInstall = isNode && !fs.existsSync(path.join(cwd, "node_modules")) && !fs.existsSync(path.join(this.root, "node_modules"));
    const command = needsInstall ? `${service.command.split(" ")[0]} install && ${service.command}` : service.command;
    append(`$ ${command}\n`);
    const env = { ...shellEnv(), BROWSER: "none", FORCE_COLOR: "0", NO_COLOR: "1", PYTHONUNBUFFERED: "1" };
    const child = spawn(command, { cwd, env, shell: true, detached: process.platform !== "win32", windowsHide: true });
    this.children.set(id, child);
    const onData = (chunk: Buffer) => {
      append(chunk.toString("utf8"));
      if (state.status === "starting") {
        const address = state.log.match(ADDRESS);
        const python = address ? null : state.log.match(UVICORN);
        const port = address?.[1] ?? python?.[1] ?? python?.[2] ?? python?.[3];
        if (port) {
          state.url = `http://localhost:${port}${address?.[2] ?? "/"}`;
          state.status = "running";
          this.changed(true);
          return;
        }
        // a container or database says nothing about a URL: running once it talks
        if ((service.kind === "database" || service.kind === "container") && Date.now() - state.startedAt! > 1500) state.status = "running";
      }
      this.changed();
    };
    child.stdout?.on("data", onData);
    child.stderr?.on("data", onData);
    child.on("exit", (code) => {
      if (this.children.get(id) !== child) return;
      this.children.delete(id);
      append(`\n[exited${code === null ? "" : ` with ${code}`}]\n`);
      state.status = code === 0 ? "exited" : "crashed";
      state.exitCode = code ?? undefined;
      this.changed(true);
    });
    this.changed(true);
  }

  stop(id: string, quiet = false): void {
    const child = this.children.get(id);
    this.children.delete(id);
    if (child?.pid) {
      try {
        if (process.platform === "win32") spawn("taskkill", ["/pid", String(child.pid), "/T", "/F"], { windowsHide: true });
        else process.kill(-child.pid, "SIGTERM");
      } catch {
        child.kill();
      }
    }
    const state = this.states.get(id);
    if (state && !quiet) {
      state.status = "stopped";
      state.url = undefined;
    }
    if (!quiet) this.changed(true);
  }

  stopAll(): void {
    for (const id of [...this.children.keys()]) this.stop(id, true);
    this.children.clear();
  }
}
