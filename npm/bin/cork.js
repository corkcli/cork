#!/usr/bin/env node
// npx corkcli: Cork for every repo on this machine, in one command.
// (It also answers as `cork`, and as `collide`, `collide-cli` and
// `collidemcp`, its names before the rename, so old instructions work.)
//
// Downloads the cork program for this platform from Cork's releases,
// checks it against its SHA-256 and CI's Ed25519 signature before it runs,
// puts it in ~/.cork/bin, sets it up for Claude Code, Codex and Cursor,
// and adds it to PATH. The same program the install script installs.
//
// A machine set up before the rename has a ~/.collide folder: the program
// moves it to ~/.cork on macOS and Linux and leaves ~/.collide (and
// `collide`) behind as links to the new names; on Windows it stays put.
//
//   npx corkcli              install (or update) Cork on this machine
//   npx corkcli <command>    run a cork command: login, status, update, upgrade, ...
//   npx corkcli skills add <link>  a shared skill into every agent tool here, no sign-in
//   npx corkcli --help       what it does, without installing anything

"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const tls = require("node:tls");
const { spawnSync } = require("node:child_process");

/** A setting: CORK_X, else the COLLIDE_X it was called before the rename. */
const setting = (name) => process.env[`CORK_${name}`] || process.env[`COLLIDE_${name}`] || "";

const SERVER = (setting("INSTALL_SERVER") || "https://mcp.corkcli.com").replace(/\/+$/, "");
const EXE = process.platform === "win32" ? ".exe" : "";

/** Where Cork lives on this machine: ~/.cork with `cork`, or, on a machine
 * set up before the rename, ~/.collide with its `collide` (until the
 * program's install moves it to ~/.cork; on Windows it stays). */
function layout() {
  const home = setting("HOME") || os.homedir();
  const cork = path.join(home, ".cork");
  const collide = path.join(home, ".collide");
  const legacy = !fs.existsSync(cork) && fs.existsSync(collide);
  const dir = legacy ? collide : cork;
  const name = legacy ? "collide" : "cork";
  return { home, dir, legacy, bin: path.join(dir, "bin"), program: path.join(dir, "bin", name + EXE) };
}
// CI's release-signing key; the program checks its own updates against the same one
const SIGNING_KEY = "17092e6d5632783f1d9b08fc134b0343c7e67b4a4b42feb52df6ca295f325ef8";

const color = process.stdout.isTTY && !process.env.NO_COLOR;
const paint = (code) => (text) => (color ? `\x1b[${code}m${text}\x1b[0m` : text);
// the brand yellow (#FFC61A); the logo's full cells are that yellow as a
// background, on whatever background the terminal has
const yellow = paint("38;2;255;198;26");
const onYellow = paint("48;2;255;198;26");
const dim = paint("2");
const bold = paint("1");
// a cork command for the person to run, and the name
const command = paint("1;38;2;255;198;26");

function fail(message) {
  // past the download's passing line, if it is still up
  if (process.stdout.isTTY) process.stdout.write("\r\x1b[2K");
  console.error(`Cork: ${message}`);
  process.exit(1);
}

function target() {
  const arch = { arm64: "aarch64", x64: "x86_64" }[process.arch];
  const system = { darwin: "apple-darwin", linux: "unknown-linux-gnu", win32: "pc-windows-msvc" }[process.platform];
  if (!arch || !system) fail(`there is no build for ${process.platform}-${process.arch} yet.`);
  return `${arch}-${system}`;
}

function verifySignature(statement, signature) {
  const der = Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), Buffer.from(SIGNING_KEY, "hex")]);
  const key = crypto.createPublicKey({ key: der, format: "der", type: "spki" });
  return crypto.verify(null, Buffer.from(statement), key, Buffer.from(signature, "base64"));
}

// The logo (the pin and "cork"), drawn by npm/scripts/logo-art.js from
// the logo PNG: two pixels to a character, one above the other. The install
// script (machines.rs, in Cork's server) draws the same rows.
const ART = [
  // art:start
  "    ▄▀▀▀▄▄                                ██▄",
  "   █ ▀█▄  █                               ███",
  "▄▀▀▄█   ▀ █     ▄▄███▄▄  ▄▄███▄▄   ▄▄▄▄▄▄ ███  ▄▄▄▄",
  "█ █▄   ▀▄▀     ███▀▀▀█▀ ███▀▀▀███▄ ████▀▀ ███▄███▀",
  " ▀▄ ▀█▄▄ █    ███      ███     ███ ███    ██████",
  "  █▄▀▄▄▄▀     ▀██▄     ███▄   ▄███ ███    ███▀███▄",
  " █▄▀           ▀███████ ▀███████▀  ███    ███  ▀██▄",
  "█▀                ▀▀▀▀     ▀▀▀▀    ▀▀     ▀▀    ▀▀▀",
  // art:end
];

/** The logo in the terminal's own colours: a full cell is a space on yellow
 * (so line spacing shows no stripes), a half cell a yellow ▀ or ▄; plain
 * characters with NO_COLOR, left out when the output is not a terminal.
 * Then the name and what it does. */
function banner(version) {
  if (process.stdout.isTTY) {
    const painted = (row) => row.replace(/█+|[▀▄]+/g, (run) => (run[0] === "█" ? onYellow(" ".repeat(run.length)) : yellow(run)));
    console.log("\n" + ART.map((row) => `  ${color ? painted(row) : row}`).join("\n"));
  }
  console.log(`\n  ${command("cork")}  ${dim("agents that see each other")}  ${dim(`v${version}`)}`);
}

/** The secure connection as a real TLS handshake with `url`'s host reports
 * it: { protocol, cipher, verified, why }, or { error } when there was none. */
function handshake(url) {
  const { hostname, port } = new URL(url);
  return new Promise((resolve) => {
    const socket = tls.connect({ host: hostname, port: Number(port) || 443, servername: hostname, rejectUnauthorized: false }, () => {
      const cipher = socket.getCipher() || {};
      resolve({
        protocol: socket.getProtocol(),
        cipher: cipher.standardName || cipher.name,
        verified: socket.authorized,
        why: socket.authorizationError ? String(socket.authorizationError) : "",
      });
      socket.end();
    });
    socket.setTimeout(5000, () => {
      socket.destroy();
      resolve({ error: "no answer in 5 seconds" });
    });
    socket.on("error", (err) => resolve({ error: err.code || err.message }));
  });
}

/** One line for a handshake: `wss://mcp.corkcli.com · TLS 1.3 · ... ·
 * certificate verified`, or, when it could not be made, why. */
function secureLine(shown, host, result) {
  if (result.error) return `could not check the connection to ${host} (${result.error}); the install is done all the same`;
  const protocol = String(result.protocol || "TLS").replace(/^TLSv/, "TLS ");
  const certificate = result.verified ? "certificate verified" : `certificate NOT verified (${result.why || "unknown"})`;
  return [shown, protocol, result.cipher, certificate].filter(Boolean).join(" · ");
}

/** A path the short way, under the home folder. */
function tilde(file) {
  const rel = path.relative(os.homedir(), file);
  return rel.startsWith("..") || path.isAbsolute(rel) ? file : `~/${rel.split(path.sep).join("/")}`;
}

// The files the program's install writes, so the screen can say which it
// wrote and what is in them: each tool's hooks, its MCP config, Hermes's plugin.
const WRITES = [
  { file: [".claude", "settings.json"], hooks: true },
  { file: [".codex", "hooks.json"], hooks: true },
  { file: [".cursor", "hooks.json"], hooks: true },
  { file: [".claude.json"], mcp: (text) => Boolean(JSON.parse(text).mcpServers?.cork) },
  { file: [".codex", "config.toml"], mcp: (text) => /^\[mcp_servers\.("?)cork\1\]/m.test(text) },
  { file: [".cursor", "mcp.json"], mcp: (text) => Boolean(JSON.parse(text).mcpServers?.cork) },
  { file: [".hermes", "plugins", "cork", "__init__.py"], plugin: true },
];
// the events in the order a session meets them; any other after, as found
const LIFECYCLE = ["sessionstart", "userpromptsubmit", "beforesubmitprompt", "pretooluse", "posttooluse", "posttoolusefailure", "posttoolbatch", "stop", "stopfailure", "subagentstop", "sessionend"];

/** When each file the install may write last changed, before it runs. */
function stamps(home) {
  return WRITES.map((w) => {
    try {
      return fs.statSync(path.join(home, ...w.file)).mtimeMs;
    } catch {
      return -1;
    }
  });
}

/** What the install wrote, from the files themselves: one line per hooks
 * file with the events Cork is on (the gate's marked), one for the MCP
 * server, one for Hermes's plugin. Only files this run changed. */
function written(home, before) {
  const lines = [];
  const mcp = [];
  WRITES.forEach((w, i) => {
    const file = path.join(home, ...w.file);
    let text;
    try {
      if (fs.statSync(file).mtimeMs === before[i]) return;
      text = fs.readFileSync(file, "utf8");
    } catch {
      return;
    }
    try {
      if (w.hooks) {
        const events = [];
        for (const [event, entries] of Object.entries(JSON.parse(text).hooks || {})) {
          const ours = JSON.stringify(entries).match(/[^"]*(?:cork|collide)-machine[^"]*/g) || [];
          if (ours.length) events.push(ours.some((c) => / gate\b/.test(c)) ? `${event} (gate)` : event);
        }
        const rank = (e) => {
          const at = LIFECYCLE.indexOf(e.split(" ")[0].toLowerCase());
          return at < 0 ? LIFECYCLE.length : at;
        };
        events.sort((a, b) => rank(a) - rank(b));
        if (events.length) lines.push(`${tilde(file)} + hooks: ${events.join(", ")}`);
      } else if (w.mcp && w.mcp(text)) {
        mcp.push(tilde(file));
      } else if (w.plugin) {
        lines.push(`${tilde(path.dirname(file))} + Cork's Hermes plugin`);
      }
    } catch {}
  });
  if (mcp.length) lines.push(`${mcp.join(", ")} + MCP server "cork"`);
  return lines;
}

/** Lines in dark grey under the checks, each wrapped to the terminal with
 * its continuation indented. */
function sayGrey(lines) {
  const width = Math.max(60, (process.stdout.isTTY && process.stdout.columns) || 100);
  for (const line of lines) {
    let rest = line;
    let lead = "    ";
    while (rest.length) {
      let cut = rest.length;
      if (lead.length + rest.length > width) {
        cut = rest.lastIndexOf(" ", width - lead.length);
        if (cut <= 0) cut = width - lead.length;
      }
      console.log(lead + dim(rest.slice(0, cut).trimEnd()));
      rest = rest.slice(cut).trimStart();
      lead = "      ";
    }
  }
}

/** Claude Code is on this machine with no status line set: the install
 * mentions Cork's (`cork statusline on` never replaces one of the person's). */
function statuslineUnset() {
  const claude = path.join(setting("HOME") || os.homedir(), ".claude");
  if (!fs.existsSync(claude)) return false;
  try {
    return !("statusLine" in JSON.parse(fs.readFileSync(path.join(claude, "settings.json"), "utf8")));
  } catch (err) {
    return err.code === "ENOENT";
  }
}

/** `cork` by name in every new terminal: ~/.cork/bin (or an old install's
 * ~/.collide/bin, where a `cork` sits beside its `collide`) joins PATH once. */
function addToPath(binDir) {
  if (setting("NO_MODIFY_PATH") === "1") return "";
  const home = os.homedir();
  const rel = path.relative(home, binDir).split(path.sep).join("/");
  // under the home folder as $HOME/..., else (a CORK_HOME elsewhere) as is
  const entry = rel.startsWith("..") || path.isAbsolute(rel) ? binDir : `$HOME/${rel}`;
  if (process.platform === "win32") {
    // the user's own PATH, read and written through PowerShell (setx truncates long values)
    const script =
      `$p=[Environment]::GetEnvironmentVariable('Path','User'); if(-not $p){$p=''}; ` +
      `if(($p -split ';') -notcontains '${binDir}'){[Environment]::SetEnvironmentVariable('Path',($p.TrimEnd(';')+';${binDir}').TrimStart(';'),'User'); 'added'}`;
    const out = spawnSync("powershell", ["-NoProfile", "-Command", script], { encoding: "utf8" });
    return out.stdout && out.stdout.includes("added") ? "your user PATH" : "";
  }
  const shell = process.env.SHELL || "";
  const files = shell.endsWith("/zsh")
    ? [".zshrc"]
    : shell.endsWith("/bash")
      ? process.platform === "darwin" ? [".bashrc", ".bash_profile"] : [".bashrc"]
      : shell.endsWith("/fish")
        ? [".config/fish/conf.d/cork.fish"]
        : [".profile"];
  const added = [];
  for (const name of files) {
    const file = path.join(home, name);
    let current = "";
    try {
      current = fs.readFileSync(file, "utf8");
    } catch {}
    if (current.includes(entry.replace("$HOME/", ""))) continue;
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.appendFileSync(
      file,
      name.endsWith(".fish") ? `fish_add_path "${entry}"\n` : `\n# Cork\nexport PATH="${entry}:$PATH"\n`,
    );
    added.push(`~/${name}`);
  }
  return added.join(", ");
}

async function install(args) {
  // the secure connection, checked while the rest goes on
  const checking = handshake(SERVER);
  const triple = target();
  let index;
  try {
    const response = await fetch(`${SERVER}/artifacts/hooks`, { headers: { "user-agent": "corkcli-npm" } });
    if (!response.ok) throw new Error(String(response.status));
    index = await response.json();
  } catch (err) {
    fail(`could not reach Cork's releases (${err.message}). Check your connection and run it again.`);
  }
  // a release whose builds are still on their way: the version before,
  // which every installed copy then updates from by itself
  let version = index.version;
  let build = (index.free_builds || []).find((b) => b.target === triple);
  if (!build && index.previous) {
    build = (index.previous.free_builds || []).find((b) => b.target === triple);
    if (build) version = index.previous.version;
  }
  if (!build) fail(`there is no build for ${triple} in release v${index.version} yet; try again in a few minutes.`);
  banner(version);

  // on a terminal a passing line, cleared once the download checks out
  const fetching = `  ${dim(`Downloading cork v${version} for ${triple}...`)}`;
  if (process.stdout.isTTY) process.stdout.write(fetching);
  else console.log(fetching);
  const response = await fetch(build.url, { headers: { "user-agent": "corkcli-npm" } });
  if (!response.ok) fail(`the download failed (${response.status}). Run it again.`);
  const bytes = Buffer.from(await response.arrayBuffer());
  const digest = crypto.createHash("sha256").update(bytes).digest("hex");
  if (digest !== build.sha256) fail("the download did not match its checksum, so nothing was installed.");
  // CI signs the free program as `collide`, whatever it is called on the machine
  if (!build.sig || !verifySignature(`collide ${triple} v${version} sha256:${digest}`, build.sig)) {
    fail("the download is not signed by Cork's release key, so nothing was installed.");
  }
  if (process.stdout.isTTY) process.stdout.write("\r\x1b[2K");

  const where = layout();
  const binDir = where.bin;
  fs.mkdirSync(binDir, { recursive: true });
  const program = where.program;
  const staged = `${program}.part`;
  fs.writeFileSync(staged, bytes, { mode: 0o755 });
  // a running copy on Windows cannot be replaced, only renamed aside
  if (fs.existsSync(program)) {
    try {
      fs.renameSync(program, `${program}.old`);
    } catch {}
  }
  fs.renameSync(staged, program);

  const noLogin = args.includes("--no-login") || setting("NO_LOGIN") === "1";
  const passed = args.filter((a) => a !== "--no-login");
  // the program says what it did (who, the agent tools, this repo), in
  // this style; it also places a `cork` beside an old `collide`
  const styled = { ...process.env, CORK_STYLE: "1", COLLIDE_STYLE: "1" };
  const home = setting("HOME") || os.homedir();
  const before = stamps(home);
  const setup = spawnSync(program, ["install", ...passed], { stdio: "inherit", env: styled });
  if (setup.status !== 0) process.exit(setup.status || 1);
  // what this machine's agents spent and where they ran into each other,
  // read from their transcripts here (nothing is sent): the install waits
  // for it, and says what it found once corked in. A cork from before
  // `cork history` only prints its usage to stderr, which is dropped.
  spawnSync(program, ["history", "--scan"], { stdio: ["ignore", "inherit", "ignore"], env: styled });
  // what this run put where, in grey: the program and its checks, the
  // files written (read back), PATH
  // an old ~/.collide is ~/.cork after the program's install (macOS, Linux)
  const added = addToPath(layout().bin);
  sayGrey([
    `${tilde(layout().program)} v${version} · SHA-256 ${digest.slice(0, 12)}… ✓ · Ed25519 signature ✓`,
    ...written(home, before),
    ...(added ? [`${added} + PATH: ${tilde(layout().bin)}`] : []),
  ]);

  // one sign-in, in the browser, as part of the install: the dashboard opens
  // there, and this terminal comes back to the front when it is done
  if (!noLogin && process.stdin.isTTY && process.stdout.isTTY && !linked()) {
    console.log(`\n  ${bold("Sign in")}  ${dim("opens your browser · free · links this machine to your dashboard")}`);
    spawnSync(program, ["login"], { stdio: "inherit", env: styled });
    focusTerminal();
  }

  // signed in, the hooks talk to the workspace's server over a WebSocket;
  // otherwise only this download left the machine
  const machine = settings();
  const cloud = machine.mode === "cloud" && machine.account?.server_url;
  const server = cloud ? machine.account.server_url : SERVER;
  const same = new URL(server).host === new URL(SERVER).host;
  const result = await (same ? checking : handshake(server));
  const host = new URL(server).host;
  sayGrey([secureLine(cloud ? `wss://${host}` : `https://${host} (this download)`, host, result)]);

  // signed in, the machine works with the workspace on any plan: Free is
  // metered in agent hours, not machines
  console.log(`  ${command("you're corked in.")}`);
  spawnSync(program, ["history", "--summary"], { stdio: ["ignore", "inherit", "ignore"], env: styled });
  const tips = linked()
    ? [`${dim("signed-in machines share one workspace · Free is 10 agent hours a month; more:")} ${command("cork upgrade")}`]
    : [`${dim("one sign-in for hooks and MCP tools, across your machines and with other people, free:")} ${command("cork login")}`];
  if (statuslineUnset()) tips.push(`${dim("status line:")} ${command("cork statusline on")}`);
  console.log(`  ${tips.join(dim(" · "))}\n`);
}

/** ~/.cork/machine.json: the machine's mode and account. */
function settings() {
  try {
    return JSON.parse(fs.readFileSync(path.join(layout().dir, "machine.json"), "utf8")) || {};
  } catch {
    return {};
  }
}

/** This machine already signed in (`cork login` keeps the account in
 * machine.json): the install leaves it as it is. */
function linked() {
  return Boolean(settings().account);
}

/** Back to the app the install was run from, once the browser is done with
 * the sign-in. macOS names that app in __CFBundleIdentifier (Terminal,
 * iTerm, Ghostty, VS Code, Cursor...); elsewhere the person switches back. */
function focusTerminal() {
  const app = process.env.__CFBundleIdentifier;
  if (process.platform === "darwin" && app && /^[\w.-]+$/.test(app)) spawnSync("open", ["-b", app]);
}

function run(args) {
  const where = layout();
  // the `cork` beside an old install's `collide` when it is there yet
  const cork = path.join(where.bin, "cork" + EXE);
  const program = fs.existsSync(cork) ? cork : where.program;
  // a skill from a share link needs no account: no browser sign-in first
  if (!fs.existsSync(program)) return install(args[0] === "skills" ? ["--no-login"] : []).then(() => run(args));
  const result = spawnSync(program, args, { stdio: "inherit" });
  process.exit(result.status ?? 1);
}

function help() {
  // the package's name as it was run (`npx collidemcp`, `npx collide-cli` still work)
  const invoked = path.basename(process.argv[1] || "").replace(/\.js$/, "");
  const name = ["collidemcp", "collide-cli"].includes(invoked) ? invoked : "corkcli";
  console.log(`${bold("corkcli")} ${dim(`v${require("../package.json").version}`)}: Cork for every repo on this machine.

  ${command(`npx ${name}`)}              install or update Cork (checks SHA-256 and signature first)
  ${command(`npx ${name} --no-login`)}   install without the browser sign-in
  ${command(`npx ${name} <command>`)}    run a cork command: status, login, update, upgrade, statusline, ...
  ${command(`npx ${name} skills add <link>`)}  install a skill someone shared with you (no sign-in)
  ${command(`npx ${name} --help`)}       this text

After the install, ${command("cork <command>")} works directly in a new terminal.
${command("cork update")} gets a new version of cork; ${command("cork upgrade")} adds agent hours to your workspace.
More at https://corkcli.com/docs/cli`);
}

const args = process.argv.slice(2);
if (args[0] === "--help" || args[0] === "-h") {
  help();
} else if (args.length === 0 || args[0] === "install" || args[0].startsWith("--")) {
  install(args[0] === "install" ? args.slice(1) : args).catch((err) => fail(err.message));
} else {
  run(args);
}
