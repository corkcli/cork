// Home: say what you want to make, pick what it starts from, and Cork makes
// the project, runs it and puts an agent on it. Or open one you have.
import { useEffect, useMemo, useRef, useState } from "react";

import type { Template } from "../../shared/types";
import { openRepo } from "../actions";
import { set, toast, useStore } from "../store";
import { Icon } from "./bits";

/** Each template's mark: a few strokes, in the template's colour. */
const MARKS: Record<string, { color: string; glyph: string }> = {
  nextjs: { color: "#f4f4f5", glyph: "N" },
  "vite-react": { color: "#61dafb", glyph: "⚛" },
  static: { color: "#ff8a00", glyph: "<>" },
  express: { color: "#14ae5c", glyph: "{}" },
  fastapi: { color: "#05998b", glyph: "Py" },
  docker: { color: "#2496ed", glyph: "▦" },
  blank: { color: "#a6a6b0", glyph: "+" },
  github: { color: "#c9d1d9", glyph: "⎇" },
};

/** A template the words point at, when nobody picked one. */
function guess(prompt: string): string {
  const p = prompt.toLowerCase();
  if (/\b(docker|container|postgres|database|compose)\b/.test(p)) return "docker";
  if (/\b(python|fastapi|flask|django|ml|data)\b/.test(p)) return "fastapi";
  if (/\b(api|backend|server|endpoint|webhook)\b/.test(p)) return "express";
  if (/\b(landing|portfolio|static|simple (web)?site|one page)\b/.test(p)) return "static";
  return "nextjs";
}

function nameFrom(prompt: string): string {
  const words = prompt
    .replace(/[^\w\s-]/g, " ")
    .split(/\s+/)
    .filter((w) => w.length > 2 && !/^(make|build|create|want|that|with|for|and|the|app|site|website|please|me|an?|lets|let)$/i.test(w));
  return words.slice(0, 3).join("-").toLowerCase() || "my-project";
}

export function Home() {
  const recent = useStore((s) => s.recent);
  const cork = useStore((s) => s.cork);
  const claude = useStore((s) => s.claude);
  const settings = useStore((s) => s.settings);
  const [catalog, setCatalog] = useState<{ templates: Template[]; available: Record<string, boolean>; home: string } | null>(null);
  const [prompt, setPrompt] = useState("");
  const [picked, setPicked] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [repoUrl, setRepoUrl] = useState("");
  const [making, setMaking] = useState<{ log: string; template: string } | null>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  const logBox = useRef<HTMLPreElement>(null);

  useEffect(() => {
    void window.cork.templates().then(setCatalog);
    box.current?.focus();
    return window.cork.onProjectProgress((text) => setMaking((m) => (m ? { ...m, log: (m.log + text).slice(-30_000) } : m)));
  }, []);
  useEffect(() => {
    if (logBox.current) logBox.current.scrollTop = logBox.current.scrollHeight;
  }, [making?.log]);

  const template = picked ?? (prompt.trim() ? guess(prompt) : "nextjs");
  const chosen = catalog?.templates.find((t) => t.id === template);
  const projectName = name.trim() || (template === "github" && repoUrl ? repoUrl.split("/").pop()!.replace(/\.git$/, "") : nameFrom(prompt));
  const hasModel = Boolean(claude.path) || Object.values(settings?.keys ?? {}).some(Boolean);
  const ready = template === "github" ? Boolean(repoUrl.trim()) : Boolean(prompt.trim() || picked);

  const start = async () => {
    if (!ready || making) return;
    if (catalog && !catalog.available[template]) return toast(template === "docker" ? "Install Docker Desktop first, then try again." : "Install Python 3 first, then try again.");
    setMaking({ log: "", template });
    try {
      const repo = await window.cork.createProject({ template, name: projectName, prompt: prompt.trim() || undefined, repoUrl: repoUrl.trim() || undefined });
      if (repo) window.location.reload();
      else setMaking(null);
    } catch (error) {
      setMaking((m) => (m ? { ...m, log: `${m.log}\n${error instanceof Error ? error.message.replace(/^Error invoking remote method '[^']+': (Error: )?/, "") : "It did not finish."}\n`, template: "failed" } : m));
    }
  };

  const projects = useMemo(() => recent.slice(0, 9), [recent]);

  return (
    <div className="home">
      <div className="home-bar">
        <span className="cork-mark" />
        <span className="home-brand">Cork</span>
        <span className="spacer" />
        <button className="btn ghost small" onClick={() => void openRepo()}>
          <Icon name="folder" size={12} /> Open a folder
        </button>
      </div>

      <div className="home-scroll">
        <section className="home-hero">
          <h1>What do you want to make?</h1>
          <p>Describe it. Cork sets up the project, runs it, and an agent starts building while you watch.</p>

          <div className={`prompt-box${making ? " busy" : ""}`}>
            {template === "github" ? (
              <input className="prompt-url" placeholder="https://github.com/owner/repo" value={repoUrl} onChange={(e) => setRepoUrl(e.target.value)} onKeyDown={(e) => e.key === "Enter" && void start()} spellCheck={false} />
            ) : null}
            <textarea
              ref={box}
              rows={3}
              value={prompt}
              placeholder={template === "github" ? "What should the agent do first? (optional)" : "A booking site for my barbershop with a calendar and reminders…"}
              onChange={(e) => setPrompt(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  void start();
                }
              }}
              disabled={Boolean(making)}
            />
            <div className="prompt-row">
              <span className="chip-static">
                <span className="tmark small" style={{ ["--t" as string]: MARKS[template]?.color }}>
                  {MARKS[template]?.glyph}
                </span>
                {chosen?.name ?? "Next.js app"}
              </span>
              <span className="prompt-name">
                in ~/Cork/
                <input value={name} placeholder={projectName} onChange={(e) => setName(e.target.value)} spellCheck={false} />
              </span>
              <span className="spacer" />
              {!hasModel && prompt.trim() && <span className="muted small">Add a model in Settings to start an agent</span>}
              <button className="send big" disabled={!ready || Boolean(making)} onClick={() => void start()} title="Make it (⏎)">
                {making ? <span className="spin small" /> : <Icon name="up" size={15} />}
              </button>
            </div>
          </div>

          {making && (
            <div className="making">
              <div className="making-head">
                {making.template === "failed" ? <Icon name="alert" size={13} style={{ color: "var(--bad)" }} /> : <span className="spin small" />}
                {making.template === "failed" ? "It stopped. The log says why." : `Making ${projectName} from the ${chosen?.name ?? ""} template…`}
                <span className="spacer" />
                {making.template === "failed" && (
                  <button className="btn ghost small" onClick={() => setMaking(null)}>
                    Close
                  </button>
                )}
              </div>
              <pre ref={logBox}>{making.log || "…"}</pre>
            </div>
          )}
        </section>

        <section className="home-section">
          <h2>Start from</h2>
          <div className="templates">
            {(catalog?.templates ?? []).map((t) => {
              const can = catalog?.available[t.id] !== false;
              return (
                <button key={t.id} className={`template${template === t.id && (picked || prompt) ? " on" : ""}${can ? "" : " off"}`} onPointerDown={(e) => e.button === 0 && (setPicked(picked === t.id ? null : t.id), box.current?.focus())} title={can ? t.blurb : `Needs ${t.needs === "docker" ? "Docker Desktop" : "Python 3"} installed`}>
                  <span className="tmark" style={{ ["--t" as string]: MARKS[t.id]?.color }}>
                    {MARKS[t.id]?.glyph}
                  </span>
                  <span className="template-text">
                    <span className="template-name">{t.name}</span>
                    <span className="template-blurb">{can ? t.blurb : `Needs ${t.needs === "docker" ? "Docker Desktop" : "Python 3"}.`}</span>
                  </span>
                </button>
              );
            })}
          </div>
        </section>

        {projects.length > 0 && (
          <section className="home-section">
            <h2>Your projects</h2>
            <div className="projects">
              {projects.map((dir) => (
                <button key={dir} className="project-card" onPointerDown={(e) => e.button === 0 && void openRepo(dir)}>
                  <span className="project-thumb">{(dir.split(/[\\/]/).pop() ?? "?")[0]?.toUpperCase()}</span>
                  <span className="project-text">
                    <span className="project-name">{dir.split(/[\\/]/).pop()}</span>
                    <span className="project-path">{dir.replace(/^\/Users\/[^/]+/, "~")}</span>
                  </span>
                </button>
              ))}
            </div>
          </section>
        )}

        <section className="home-section setup-strip">
          <Setup label="Cork" done={Boolean(cork?.installed)} hint={cork?.installed ? "Keeps every agent from overwriting another's work." : "Install it so every agent here, and in your terminal, works together."} action={cork?.installed ? null : { label: "Install", run: async () => {
            const r = await window.cork.installCork();
            set({ cork: await window.cork.corkStatus() });
            toast(r.ok ? "Cork is installed" : "The install did not finish");
          } }} />
          <Setup label="Your team" done={Boolean(cork?.signedIn)} hint={cork?.signedIn ? cork.account ?? "Signed in" : "Sign in to see your teammates and their agents, live."} action={cork?.signedIn ? null : { label: "Sign in", run: async () => {
            const r = await window.cork.corkLogin();
            set({ cork: await window.cork.corkStatus() });
            toast(r.ok ? "Signed in" : "Sign-in did not finish");
          } }} />
          <Setup label="A model" done={hasModel} hint={claude.path ? `Claude Code ${claude.version ?? ""} on your Claude plan` : "Claude Code on your plan, or an OpenAI, OpenRouter or Gemini key."} action={claude.path ? null : { label: "Get Claude Code", run: () => window.cork.openExternal("https://claude.com/claude-code") }} />
        </section>
      </div>
    </div>
  );
}

function Setup({ label, hint, done, action }: { label: string; hint: string; done: boolean; action: { label: string; run: () => unknown } | null }) {
  const [busy, setBusy] = useState(false);
  return (
    <div className="setup-card">
      <span className={`check${done ? " done" : ""}`}>{done && <Icon name="check" size={11} />}</span>
      <span className="grow">
        <span className="setup-label">{label}</span>
        <span className="setup-hint">{hint}</span>
      </span>
      {action && (
        <button
          className="btn small"
          disabled={busy}
          onClick={async () => {
            setBusy(true);
            await action.run();
            setBusy(false);
          }}
        >
          {busy ? "…" : action.label}
        </button>
      )}
    </div>
  );
}
