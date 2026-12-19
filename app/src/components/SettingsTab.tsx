// Settings, as a tab. The editor's and the look's settings are VS Code's
// (they live in settings.json, which opens from here, and any VS Code
// setting works there); the workbench's shape, the person, Cork and the
// models are Cork's.
import { type ReactNode, useEffect, useState } from "react";
import { getService, IWorkbenchThemeService } from "@codingame/monaco-vscode-api";

import { COLORS, PROVIDERS, type ProviderId } from "../../shared/types";
import { openFile } from "../actions";
import { DEFAULT_STUDIO, set, type Studio, studio, toast, useStore } from "../store";
import * as config from "../vscode/config";
import { Icon } from "./bits";

type Choice = { id: string; label: string };

function useSetting<T>(key: string): [T | undefined, (value: T) => void] {
  const engine = useStore((s) => s.engine);
  const [value, setValue] = useState<T | undefined>(() => (engine ? config.read<T>(key) : undefined));
  useEffect(() => {
    if (!engine) return;
    setValue(config.read<T>(key));
    return config.onChange([key], () => setValue(config.read<T>(key)));
  }, [engine, key]);
  return [value, (v: T) => void config.write(key, v)];
}

function Row({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <div className="setting">
      <div className="setting-text">
        <div className="setting-label">{label}</div>
        {hint && <div className="setting-hint">{hint}</div>}
      </div>
      <div className="setting-control">{children}</div>
    </div>
  );
}

function Toggle({ on, onChange }: { on: boolean; onChange: (on: boolean) => void }) {
  return <button className={`toggle${on ? " on" : ""}`} role="switch" aria-checked={on} onPointerDown={(e) => e.button === 0 && onChange(!on)} />;
}

function BoolSetting({ k, label, hint }: { k: string; label: string; hint?: string }) {
  const [value, write] = useSetting<boolean>(k);
  return (
    <Row label={label} hint={hint}>
      <Toggle on={Boolean(value)} onChange={write} />
    </Row>
  );
}

function NumberSetting({ k, label, hint, min, max, step = 1 }: { k: string; label: string; hint?: string; min: number; max: number; step?: number }) {
  const [value, write] = useSetting<number>(k);
  return (
    <Row label={label} hint={hint}>
      <div className="stepper">
        <button onClick={() => write(Math.max(min, (value ?? min) - step))}>−</button>
        <input type="number" value={value ?? ""} min={min} max={max} step={step} onChange={(e) => e.target.value && write(Math.max(min, Math.min(max, Number(e.target.value))))} />
        <button onClick={() => write(Math.min(max, (value ?? min) + step))}>+</button>
      </div>
    </Row>
  );
}

function ChoiceSetting({ k, label, hint, choices }: { k: string; label: string; hint?: string; choices: Choice[] }) {
  const [value, write] = useSetting<string>(k);
  return (
    <Row label={label} hint={hint}>
      <select className="select" value={String(value ?? "")} onChange={(e) => write(e.target.value)}>
        {choices.map((c) => (
          <option key={c.id} value={c.id}>
            {c.label}
          </option>
        ))}
      </select>
    </Row>
  );
}

function TextSetting({ k, label, hint }: { k: string; label: string; hint?: string }) {
  const [value, write] = useSetting<string>(k);
  const [draft, setDraft] = useState(value ?? "");
  useEffect(() => setDraft(value ?? ""), [value]);
  return (
    <Row label={label} hint={hint}>
      <input className="text-input" value={draft} onChange={(e) => setDraft(e.target.value)} onBlur={() => draft !== value && write(draft)} onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()} spellCheck={false} />
    </Row>
  );
}

function useThemes(): { colors: Choice[]; icons: Choice[] } {
  const engine = useStore((s) => s.engine);
  const [themes, setThemes] = useState<{ colors: Choice[]; icons: Choice[] }>({ colors: [], icons: [] });
  useEffect(() => {
    if (!engine) return;
    let alive = true;
    const load = async () => {
      const service = await getService(IWorkbenchThemeService);
      const [colors, icons] = await Promise.all([service.getColorThemes(), service.getFileIconThemes()]);
      if (!alive) return;
      setThemes({
        colors: colors.map((t) => ({ id: t.settingsId, label: t.label })).sort((a, b) => a.label.localeCompare(b.label)),
        icons: [{ id: "", label: "None" }, ...icons.map((t) => ({ id: t.settingsId ?? "", label: t.label }))],
      });
    };
    void load();
    let off: { dispose(): void } | null = null;
    void getService(IWorkbenchThemeService).then((service) => {
      // a theme extension installed or removed
      off = service.onDidColorThemeChange(() => void load());
    });
    return () => {
      alive = false;
      off?.dispose();
    };
  }, [engine]);
  return themes;
}

const SECTIONS = ["Appearance", "Editor", "Layout", "You", "Models", "Cork"] as const;
type Section = (typeof SECTIONS)[number];

export function SettingsTab() {
  const [section, setSection] = useState<Section>("Appearance");
  return (
    <div className="settings">
      <nav className="settings-nav">
        {SECTIONS.map((s) => (
          <button key={s} className={section === s ? "on" : ""} onPointerDown={(e) => e.button === 0 && setSection(s)}>
            {s}
          </button>
        ))}
        <div className="spacer" />
        <button onPointerDown={(e) => e.button === 0 && openFile("vscode-userdata:/User/settings.json")}>
          <Icon name="code" size={12} /> settings.json
        </button>
        <button onPointerDown={(e) => e.button === 0 && openFile("vscode-userdata:/User/keybindings.json")}>
          <Icon name="keyboard" size={12} /> keybindings.json
        </button>
      </nav>
      <div className="settings-body">
        {section === "Appearance" && <Appearance />}
        {section === "Editor" && <Editor />}
        {section === "Layout" && <Layout />}
        {section === "You" && <You />}
        {section === "Models" && <Models />}
        {section === "Cork" && <CorkSection />}
      </div>
    </div>
  );
}

function Appearance() {
  const { colors, icons } = useThemes();
  const zoom = useStore((s) => s.settings?.zoom ?? 0);
  const glass = useStore((s) => s.settings?.glass !== false);
  const still = useStore((s) => Boolean(s.settings?.reduceMotion));
  const save = async (patch: Parameters<typeof window.cork.setSettings>[0]) => set({ settings: await window.cork.setSettings(patch) });
  return (
    <>
      <h2>Appearance</h2>
      <p className="settings-lede">Any VS Code theme or icon theme works: install one from Extensions and it shows up here, for the whole window, not just the editor.</p>
      <BoolSetting k="window.autoDetectColorScheme" label="Follow the system" hint="Switch between your light and dark theme with macOS, Windows or Linux." />
      <ChoiceSetting k="workbench.colorTheme" label="Theme" choices={colors} />
      <ChoiceSetting k="workbench.preferredDarkColorTheme" label="Dark theme" hint="When following the system." choices={colors} />
      <ChoiceSetting k="workbench.preferredLightColorTheme" label="Light theme" hint="When following the system." choices={colors} />
      <ChoiceSetting k="workbench.iconTheme" label="File icons" choices={icons} />
      <Row label="Glass" hint={window.cork.platform === "linux" ? "Frosted panels over Cork's own light. Off: solid panels." : "Your desktop, blurred, behind the window. Off: solid panels."}>
        <Toggle on={glass} onChange={(on) => void save({ glass: on })} />
      </Row>
      <Row label="Reduce motion" hint="Keep animations to a minimum.">
        <Toggle on={still} onChange={(on) => void save({ reduceMotion: on })} />
      </Row>
      <Row label="Zoom" hint="Everything in the window. ⌘+ and ⌘− (Ctrl on Windows and Linux).">
        <div className="stepper">
          <button onClick={() => window.cork.zoom(-1)}>−</button>
          <span className="stepper-value">{Math.round(100 * 1.2 ** zoom)}%</span>
          <button onClick={() => window.cork.zoom(1)}>+</button>
          <button className="btn ghost small" onClick={() => window.cork.zoom(0)}>
            Reset
          </button>
        </div>
      </Row>
    </>
  );
}

function Editor() {
  return (
    <>
      <h2>Editor</h2>
      <TextSetting k="editor.fontFamily" label="Font" hint="Any font on this computer, with fallbacks after commas." />
      <NumberSetting k="editor.fontSize" label="Font size" min={8} max={32} />
      <NumberSetting k="editor.lineHeight" label="Line height" hint="0 picks one from the font size." min={0} max={48} />
      <BoolSetting k="editor.fontLigatures" label="Ligatures" />
      <NumberSetting k="editor.tabSize" label="Tab size" min={1} max={8} />
      <BoolSetting k="editor.insertSpaces" label="Indent with spaces" />
      <ChoiceSetting k="editor.wordWrap" label="Wrap lines" choices={[{ id: "off", label: "Off" }, { id: "on", label: "At the window" }, { id: "wordWrapColumn", label: "At a column" }, { id: "bounded", label: "Whichever is first" }]} />
      <BoolSetting k="editor.minimap.enabled" label="Minimap" />
      <BoolSetting k="editor.stickyScroll.enabled" label="Sticky scroll" hint="The scopes you are in stay at the top." />
      <ChoiceSetting k="editor.lineNumbers" label="Line numbers" choices={[{ id: "on", label: "On" }, { id: "relative", label: "Relative" }, { id: "off", label: "Off" }]} />
      <ChoiceSetting k="editor.cursorStyle" label="Cursor" choices={[{ id: "line", label: "Line" }, { id: "block", label: "Block" }, { id: "underline", label: "Underline" }, { id: "line-thin", label: "Thin line" }]} />
      <ChoiceSetting k="editor.cursorBlinking" label="Cursor blink" choices={[{ id: "smooth", label: "Smooth" }, { id: "blink", label: "Blink" }, { id: "phase", label: "Phase" }, { id: "expand", label: "Expand" }, { id: "solid", label: "Solid" }]} />
      <BoolSetting k="editor.smoothScrolling" label="Smooth scrolling" />
      <BoolSetting k="editor.formatOnSave" label="Format on save" hint="With the formatter for the file's language, from an extension or built in." />
      <ChoiceSetting k="files.autoSave" label="Save automatically" choices={[{ id: "off", label: "Off" }, { id: "afterDelay", label: "After a moment" }, { id: "onFocusChange", label: "When leaving the editor" }, { id: "onWindowChange", label: "When leaving the window" }]} />
      <ChoiceSetting k="editor.renderWhitespace" label="Show whitespace" choices={[{ id: "none", label: "Never" }, { id: "boundary", label: "Between words" }, { id: "selection", label: "In the selection" }, { id: "trailing", label: "Trailing" }, { id: "all", label: "Always" }]} />
      <BoolSetting k="editor.bracketPairColorization.enabled" label="Colour bracket pairs" />
    </>
  );
}

const MODES: Choice[] = [
  { id: "preview", label: "The app" },
  { id: "code", label: "The code" },
  { id: "running", label: "What runs" },
];

function Layout() {
  const shape = useStore((s) => s.studio);
  return (
    <>
      <h2>Layout</h2>
      <p className="settings-lede">Show as much or as little as you like. Drag the edges between the columns to resize them.</p>
      <Row label="Sidebar" hint="Your agents, the people here and your projects. ⌘B.">
        <Toggle on={shape.sidebar} onChange={(on) => studio({ sidebar: on })} />
      </Row>
      <Row label="Conversation" hint="The chat with the agent you picked, or everything between agents.">
        <Toggle on={shape.chat} onChange={(on) => studio({ chat: on })} />
      </Row>
      <Row label="The big panel shows" hint="⌘1, ⌘2 and ⌘3 switch it.">
        <div className="segmented">
          {MODES.map((m) => (
            <button key={m.id} className={shape.mode === m.id ? "on" : ""} onPointerDown={(e) => e.button === 0 && studio({ mode: m.id as Studio["mode"] })}>
              {m.label}
            </button>
          ))}
        </div>
      </Row>
      <Row label="File tree beside the code" hint="Off shows the code alone.">
        <Toggle on={shape.codeSide !== null} onChange={(on) => studio({ codeSide: on ? "files" : null })} />
      </Row>
      <Row label="Start over" hint="Every column back where it began.">
        <button className="btn" onClick={() => studio(DEFAULT_STUDIO)}>
          Reset layout
        </button>
      </Row>
    </>
  );
}

function You() {
  const settings = useStore((s) => s.settings);
  const [name, setName] = useState(settings?.name ?? "");
  if (!settings) return null;
  const save = async (patch: Parameters<typeof window.cork.setSettings>[0]) => set({ settings: await window.cork.setSettings(patch) });
  return (
    <>
      <h2>You</h2>
      <p className="settings-lede">What everyone in the repo sees: your name, and the colour of your cursor, your lines and your agents.</p>
      <Row label="Name">
        <input className="text-input" value={name} onChange={(e) => setName(e.target.value)} onBlur={() => name.trim() && save({ name: name.trim() })} />
      </Row>
      <Row label="Colour">
        <div className="swatches">
          {COLORS.map((c) => (
            <button key={c} className={`swatch${settings.color === c ? " on" : ""}`} style={{ background: c, ["--c" as string]: c }} onClick={() => save({ color: c })} aria-label={c} />
          ))}
        </div>
      </Row>
    </>
  );
}

function Models() {
  const settings = useStore((s) => s.settings);
  const claude = useStore((s) => s.claude);
  const [keys, setKeys] = useState<Partial<Record<ProviderId, string>>>({});
  if (!settings) return null;
  const saveKey = async (provider: ProviderId, value: string | null) => {
    set({ settings: await window.cork.setKey(provider, value) });
    setKeys((k) => ({ ...k, [provider]: "" }));
    toast(value ? `${PROVIDERS[provider].label} key saved in your keychain` : "Key removed");
  };
  return (
    <>
      <h2>Models</h2>
      <p className="settings-lede">Keys stay on this computer, encrypted by your system's keychain, and go only to the provider they belong to.</p>
      <Row label="Claude" hint="Runs on your Claude plan through Claude Code.">
        {claude.path ? (
          <span className="ok-text">
            <Icon name="check" size={12} /> Claude Code {claude.version}
          </span>
        ) : (
          <button className="btn" onClick={() => window.cork.openExternal("https://claude.com/claude-code")}>
            Get Claude Code <Icon name="external" size={11} />
          </button>
        )}
      </Row>
      {(["openai", "openrouter", "gemini"] as const).map((p) => (
        <Row key={p} label={PROVIDERS[p].label}>
          {settings.keys[p] ? (
            <span className="row-inline">
              <span className="ok-text">
                <Icon name="check" size={12} /> Key saved
              </span>
              <button className="btn ghost small" onClick={() => saveKey(p, null)}>
                Remove
              </button>
            </span>
          ) : (
            <span className="row-inline">
              <input className="text-input" type="password" placeholder={PROVIDERS[p].keyLabel} value={keys[p] ?? ""} onChange={(e) => setKeys((k) => ({ ...k, [p]: e.target.value }))} onKeyDown={(e) => e.key === "Enter" && keys[p] && saveKey(p, keys[p]!)} />
              <button className="btn" disabled={!keys[p]} onClick={() => saveKey(p, keys[p]!)}>
                Save
              </button>
              <button className="icon-btn" title="Get a key" onClick={() => window.cork.openExternal(PROVIDERS[p].keyUrl!)}>
                <Icon name="external" size={12} />
              </button>
            </span>
          )}
        </Row>
      ))}
    </>
  );
}

function CorkSection() {
  const cork = useStore((s) => s.cork);
  const [busy, setBusy] = useState("");
  const [sharing, setSharing] = useState<{ on: boolean | null; page: string } | null>(null);
  useEffect(() => {
    if (cork?.signedIn) void window.cork.codeSharing().then(setSharing);
  }, [cork?.signedIn]);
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
    <>
      <h2>Cork</h2>
      <p className="settings-lede">Agents started here work with Cork on their own. Installing it on this computer also covers the agents you start in a terminal or another editor.</p>
      <Row label="On this computer">
        {cork?.installed ? (
          <span className="ok-text">
            <Icon name="check" size={12} /> Installed{cork.version ? ` (${cork.version})` : ""}
          </span>
        ) : (
          <button className="btn primary" onClick={install} disabled={busy === "install"}>
            {busy === "install" ? "Installing…" : "Install Cork"}
          </button>
        )}
      </Row>
      <Row label="Team" hint="Signed in, everyone with this repo open sees you and your agents, live.">
        {cork?.signedIn ? (
          <span>
            {cork.account ?? "Signed in"}
            {cork.workspace ? <span className="muted"> · {cork.workspace}</span> : null}
          </span>
        ) : (
          <button className="btn" onClick={login} disabled={!cork?.installed || busy === "login"}>
            {busy === "login" ? "Waiting for the browser…" : "Sign in"}
          </button>
        )}
      </Row>
      <Row
        label="Agent code sharing"
        hint={
          sharing?.on
            ? "On: each edit goes with the lines it changed, and your team's agents read them as written."
            : "Off (default): no code leaves this computer. Agents hear which symbols changed, never the lines. Your workspace's owner turns it on."
        }
      >
        {sharing ? (
          <span className="row-inline">
            {sharing.on !== null && <span className={sharing.on ? "ok-text" : "muted"}>{sharing.on ? "On" : "Off"}</span>}
            <button className="btn small" onClick={() => window.cork.openExternal(sharing.page)}>
              {sharing.on === null ? "See it on the dashboard" : "Change on the dashboard"}
            </button>
          </span>
        ) : (
          <span className="muted">{cork?.signedIn ? "Off unless your workspace's owner turned it on" : "Sign in to see it"}</span>
        )}
      </Row>
      {cork?.harnesses?.length ? (
        <Row label="Agents outside">
          <span className="muted">Also covers {cork.harnesses.map((h) => h[0].toUpperCase() + h.slice(1)).join(", ")}.</span>
        </Row>
      ) : null}
    </>
  );
}

