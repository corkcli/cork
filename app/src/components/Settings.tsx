import { useState } from "react";

import { COLORS, PROVIDERS, type ProviderId } from "../../shared/types";
import { applyTheme } from "../actions";
import { set, toast, useStore } from "../store";
import { Icon } from "./bits";

export function SettingsSheet() {
  const settings = useStore((s) => s.settings);
  const cork = useStore((s) => s.cork);
  const claude = useStore((s) => s.claude);
  const [name, setName] = useState(settings?.name ?? "");
  const [keys, setKeys] = useState<Partial<Record<ProviderId, string>>>({});
  const [busy, setBusy] = useState("");
  const close = () => set({ settingsOpen: false });
  if (!settings) return null;

  const save = async (patch: Parameters<typeof window.cork.setSettings>[0]) => set({ settings: await window.cork.setSettings(patch) });
  const saveKey = async (provider: ProviderId, value: string | null) => {
    set({ settings: await window.cork.setKey(provider, value) });
    setKeys((k) => ({ ...k, [provider]: "" }));
    toast(value ? `${PROVIDERS[provider].label} key saved in your keychain` : "Key removed");
  };
  const install = async () => {
    setBusy("install");
    const result = await window.cork.installCork();
    setBusy("");
    set({ cork: await window.cork.corkStatus() });
    toast(result.ok ? "Cork is installed" : "The install did not finish. See corkcli.com/docs");
  };
  const login = async () => {
    setBusy("login");
    toast("Finish signing in in your browser");
    const result = await window.cork.corkLogin();
    setBusy("");
    set({ cork: await window.cork.corkStatus() });
    toast(result.ok ? "Signed in to Cork" : "Sign-in did not finish");
  };

  return (
    <div className="scrim" onMouseDown={close}>
      <div className="sheet" onMouseDown={(e) => e.stopPropagation()} onKeyDown={(e) => e.key === "Escape" && close()}>
        <h3>Settings</h3>

        <h4>You</h4>
        <div className="field">
          <label>Name</label>
          <input type="text" value={name} onChange={(e) => setName(e.target.value)} onBlur={() => name.trim() && save({ name: name.trim() })} />
        </div>
        <div className="field">
          <label>Your colour</label>
          <div className="swatches">
            {COLORS.map((c) => (
              <button key={c} className={`swatch${settings.color === c ? " on" : ""}`} style={{ background: c, ["--c" as string]: c }} onClick={() => save({ color: c })} aria-label={c} />
            ))}
          </div>
        </div>
        <div className="field">
          <label>Theme</label>
          <div className="segmented">
            {(["system", "light", "dark"] as const).map((t) => (
              <button
                key={t}
                className={settings.theme === t ? "on" : ""}
                onClick={() => {
                  applyTheme(t);
                  void save({ theme: t });
                }}
              >
                {t[0].toUpperCase() + t.slice(1)}
              </button>
            ))}
          </div>
        </div>

        <h4>Cork</h4>
        <div className="field">
          <label>On this computer</label>
          {cork?.installed ? (
            <span className="ok-text">
              <Icon name="check" size={12} /> Installed{cork.version ? ` (${cork.version})` : ""}
            </span>
          ) : (
            <button className="btn primary" onClick={install} disabled={busy === "install"}>
              {busy === "install" ? "Installing…" : "Install Cork"}
            </button>
          )}
        </div>
        <div className="field">
          <label>Team</label>
          {cork?.signedIn ? (
            <span>
              {cork.account ?? "Signed in"}
              {cork.workspace ? <span className="muted"> · {cork.workspace}</span> : null}
            </span>
          ) : (
            <button className="btn" onClick={login} disabled={!cork?.installed || busy === "login"}>
              {busy === "login" ? "Waiting for the browser…" : "Sign in to work together"}
            </button>
          )}
        </div>
        {cork?.harnesses?.length ? (
          <div className="field">
            <label>Agents outside</label>
            <span className="muted">Cork also covers {cork.harnesses.map((h) => h[0].toUpperCase() + h.slice(1)).join(", ")} on this computer.</span>
          </div>
        ) : null}

        <h4>Models</h4>
        <div className="field">
          <label>Claude</label>
          {claude.path ? (
            <span>
              <span className="ok-text">
                <Icon name="check" size={12} /> Claude Code {claude.version}
              </span>
              <span className="muted"> · runs on your Claude plan</span>
            </span>
          ) : (
            <span className="muted">
              Install{" "}
              <a className="link" href="#" onClick={() => window.cork.openExternal("https://claude.com/claude-code")}>
                Claude Code
              </a>{" "}
              and sign in once to use your Claude plan here.
            </span>
          )}
        </div>
        {(["openai", "openrouter", "gemini"] as const).map((p) => (
          <div className="field" key={p}>
            <label>{PROVIDERS[p].label}</label>
            {settings.keys[p] ? (
              <>
                <span className="ok-text" style={{ flex: 1 }}>
                  <Icon name="check" size={12} /> Key saved
                </span>
                <button className="btn ghost" onClick={() => saveKey(p, null)}>
                  Remove
                </button>
              </>
            ) : (
              <>
                <input type="password" placeholder={PROVIDERS[p].keyLabel} value={keys[p] ?? ""} onChange={(e) => setKeys((k) => ({ ...k, [p]: e.target.value }))} onKeyDown={(e) => e.key === "Enter" && keys[p] && saveKey(p, keys[p]!)} />
                <button className="btn" disabled={!keys[p]} onClick={() => saveKey(p, keys[p]!)}>
                  Save
                </button>
                <a className="link" href="#" onClick={() => window.cork.openExternal(PROVIDERS[p].keyUrl!)} title="Get a key">
                  <Icon name="external" size={12} />
                </a>
              </>
            )}
          </div>
        ))}
        <p className="muted" style={{ marginTop: 14 }}>
          Keys stay on this computer, encrypted by your system's keychain. They go only to the provider they belong to.
        </p>
      </div>
    </div>
  );
}
