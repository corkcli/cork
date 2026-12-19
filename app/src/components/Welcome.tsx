// No repo open: the three things to do first, in order, and nothing else.
import { useState } from "react";

import { openRepo } from "../actions";
import { set, toast, useStore } from "../store";
import { Icon } from "./bits";

export function Welcome() {
  const recent = useStore((s) => s.recent);
  const cork = useStore((s) => s.cork);
  const claude = useStore((s) => s.claude);
  const [busy, setBusy] = useState("");

  const install = async () => {
    setBusy("install");
    const result = await window.cork.installCork();
    setBusy("");
    set({ cork: await window.cork.corkStatus() });
    toast(result.ok ? "Cork is installed" : "The install did not finish");
  };
  const login = async () => {
    setBusy("login");
    const result = await window.cork.corkLogin();
    setBusy("");
    set({ cork: await window.cork.corkStatus() });
    toast(result.ok ? "Signed in" : "Sign-in did not finish");
  };

  return (
    <div className="welcome">
      <div className="top">
        <div className="spacer" />
      </div>
      <div className="welcome-body">
        <div className="welcome-card">
          <h1>
            <span className="cork-dot" style={{ width: 14, height: 14 }} />
            Cork
          </h1>
          <p className="lede">Build with your team and everyone's agents in one place. See who is changing what, live, before anyone steps on anyone.</p>

          <div className="setup">
            <Step done={Boolean(cork?.installed)} label="Cork on this computer" hint="Keeps every agent here from overwriting a teammate's work.">
              <button className="btn primary" onClick={install} disabled={busy === "install"}>
                {busy === "install" ? "Installing…" : "Install"}
              </button>
            </Step>
            <Step done={Boolean(cork?.signedIn)} label="Your team" hint="Sign in to see your teammates and their agents.">
              <button className="btn" onClick={login} disabled={!cork?.installed || busy === "login"}>
                {busy === "login" ? "In your browser…" : "Sign in"}
              </button>
            </Step>
            <Step done={Boolean(claude.path)} label="A model" hint={claude.path ? `Claude Code ${claude.version ?? ""}, on your Claude plan` : "Claude Code on your plan, or an OpenAI, OpenRouter or Gemini key."}>
              <button className="btn" onClick={() => set({ settingsOpen: true })}>
                Add a key
              </button>
            </Step>
          </div>

          <button className="btn primary big" onClick={() => openRepo()}>
            <Icon name="folder" size={15} />
            Open a repo
          </button>

          {recent.length > 0 && (
            <div className="recent">
              {recent.map((dir) => (
                <button key={dir} onClick={() => openRepo(dir)}>
                  <span>{dir.split(/[\\/]/).pop()}</span>
                  <span className="path">{dir}</span>
                </button>
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

function Step({ done, label, hint, children }: { done: boolean; label: string; hint: string; children: React.ReactNode }) {
  return (
    <div className="setup-row">
      <span className={`check${done ? " done" : ""}`}>{done ? <Icon name="check" size={11} /> : null}</span>
      <div className="grow">
        <div style={{ fontWeight: 500 }}>{label}</div>
        <div className="muted" style={{ fontSize: 11.5 }}>
          {hint}
        </div>
      </div>
      {!done && children}
    </div>
  );
}
