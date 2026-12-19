import { memo, useEffect, useLayoutEffect, useRef, useState } from "react";

import { PROVIDERS, type AgentItem, type ProviderId } from "../../shared/types";
import { openFile, openSettings, sendTo, startAgent } from "../actions";
import { agentColor, type AgentView, busy, get, set, toast, useStore } from "../store";
import { AgentFace, Icon, ProviderLabel } from "./bits";

export function AgentsPanel() {
  const agents = useStore((s) => s.agents);
  const selected = useStore((s) => s.selected);
  const peers = useStore((s) => s.peers);
  const view = selected ? agents[selected] : undefined;
  const list = Object.values(agents).sort((a, b) => Number(Boolean(a.remote)) - Number(Boolean(b.remote)) || a.info.startedAt - b.info.startedAt);
  const s = get();

  return (
    <div className="agents-view">
      <div className="agent-strip">
        <button className={`agent-pill${!view ? " on" : ""}`} onPointerDown={(e) => e.button === 0 && set({ selected: null })} title="Start a new agent (⌘N)">
          <span className="face agent small" style={{ ["--c" as string]: "var(--text-2)" }}>
            <Icon name="plus" size={11} />
          </span>
          New
        </button>
        {list.map((a) => (
          <button key={a.info.id} className={`agent-pill${selected === a.info.id ? " on" : ""}`} onPointerDown={(e) => e.button === 0 && set({ selected: a.info.id })} title={a.remote ? `${peers[a.remote]?.name ?? "A teammate"}'s agent` : "Your agent"}>
            <AgentFace agent={a.info} color={agentColor(a, s)} small />
            {a.info.name}
          </button>
        ))}
      </div>
      {view ? <Timeline view={view} /> : <Start />}
      <Composer view={view} />
    </div>
  );
}

/** One agent, as a tab: its whole timeline, wide. */
export function AgentTab({ agentId }: { agentId: string }) {
  const view = useStore((s) => s.agents[agentId]);
  if (!view) return <div className="muted pad">This agent has finished and gone.</div>;
  return (
    <div className="agents-view agent-tab">
      <Timeline view={view} />
      <Composer view={view} />
    </div>
  );
}

export function Start() {
  const peers = useStore((s) => s.peers);
  const teammates = useStore((s) => s.teammates);
  const others = Object.keys(peers).length + teammates.filter((t) => t.online).length;
  return (
    <div className="timeline" style={{ justifyContent: "flex-end" }}>
      <div className="empty" style={{ margin: "auto 0 0", alignItems: "flex-start", textAlign: "left", padding: "8px 4px" }}>
        <h2>What should we build?</h2>
        <p>
          Describe it below and an agent starts on it. It sees what {others === 1 ? "the other person here is" : others ? `the ${others} others here are` : "everyone else here is"} changing, and they see it work.
        </p>
      </div>
    </div>
  );
}

export function Timeline({ view }: { view: AgentView }) {
  const ref = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const peers = useStore((s) => s.peers);
  const color = agentColor(view, get());
  const owner = view.remote ? (peers[view.remote]?.name ?? view.info.owner.name) : null;

  useLayoutEffect(() => {
    const el = ref.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  });

  const last = view.items[view.items.length - 1];
  const waiting = busy(view.info.status) && !(last && (last.kind === "text" || last.kind === "thinking") && view.info.status === "typing");

  return (
    <div
      className="timeline"
      ref={ref}
      style={{ ["--c" as string]: color }}
      onScroll={(e) => {
        const el = e.currentTarget;
        stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
      }}
    >
      <div className="agent-head">
        <AgentFace agent={view.info} color={color} />
        <div style={{ flex: 1, minWidth: 0 }}>
          <div className="title">{view.info.name}</div>
          <div className="sub">
            {owner ? `${owner}'s agent · ` : ""}
            <ProviderLabel provider={view.info.provider} model={view.info.model} />
            {view.info.access === "full" && (
              <span className="tag" style={{ marginLeft: 4 }}>
                runs commands
              </span>
            )}
            {view.info.costUsd ? <span className="muted"> · ${view.info.costUsd.toFixed(2)}</span> : null}
          </div>
        </div>
        {!view.remote && busy(view.info.status) && (
          <button className="btn" onClick={() => window.cork.stopAgent(view.info.id)}>
            Stop
          </button>
        )}
        {!view.remote && !busy(view.info.status) && (
          <button
            className="btn ghost icon"
            title="Close this agent"
            onClick={() => {
              void window.cork.removeAgent(view.info.id);
              set({ selected: null });
            }}
          >
            <Icon name="trash" size={13} />
          </button>
        )}
      </div>
      {view.items.map((item) => (
        <Item key={item.id} item={item} />
      ))}
      {waiting && (
        <div className="thinking-dots">
          <i />
          <i />
          <i />
        </div>
      )}
      {view.remote && !view.items.length && <div className="notice">You will see what {view.info.name} does from now on. Message it below.</div>}
    </div>
  );
}

/** Text with `code`, kept light: no markdown engine in the hot path. */
function Rich({ text }: { text: string }) {
  const parts = text.split(/(`[^`\n]+`)/g);
  return (
    <>
      {parts.map((part, i) =>
        part.startsWith("`") && part.endsWith("`") && part.length > 2 ? (
          <code key={i}>{part.slice(1, -1)}</code>
        ) : (
          <span key={i}>{part.replace(/^#{1,4} /gm, "").replace(/\*\*(.+?)\*\*/g, "$1")}</span>
        ),
      )}
    </>
  );
}

const Item = memo(function Item({ item }: { item: AgentItem }) {
  const [open, setOpen] = useState(false);
  switch (item.kind) {
    case "user":
      return (
        <div className="msg-user">
          {item.from && <div className="from">from {item.from}</div>}
          {item.text}
        </div>
      );
    case "text":
      return item.text ? (
        <div className="msg-text">
          <Rich text={item.text} />
        </div>
      ) : null;
    case "thinking":
      return item.text ? <div className="msg-thinking">{item.text}</div> : null;
    case "notice":
      return <div className={`notice ${item.tone}`}>{item.text}</div>;
    case "tool": {
      const icon =
        item.state === "running" ? <div className="spin" /> : item.state === "blocked" ? <Icon name="shield" size={13} style={{ color: "var(--warn)" }} /> : item.state === "error" ? <Icon name="alert" size={13} style={{ color: "var(--bad)" }} /> : <Icon name="check" size={13} style={{ color: "var(--ok)" }} />;
      return (
        <div>
          <div className={`tool ${item.state}`} onPointerDown={(e) => e.button === 0 && setOpen(!open)} title={item.state === "blocked" ? "Cork stopped this: a teammate is changing the same code" : undefined}>
            {icon}
            <span className="t">{item.title}</span>
            {(item.added !== undefined || item.removed !== undefined) && (
              <span className="n">
                {item.added ? <span className="a">+{item.added}</span> : null} {item.removed ? <span className="r">−{item.removed}</span> : null}
              </span>
            )}
            {item.file && (
              <button
                className="btn ghost icon"
                style={{ width: 20, height: 20 }}
                title={`Open ${item.file}`}
                onClick={(e) => {
                  e.stopPropagation();
                  openFile(item.file!);
                }}
              >
                <Icon name="code" size={11} />
              </button>
            )}
          </div>
          {open && (item.result || item.detail) && <div className="tool-detail">{(item.detail ? `${item.detail}\n\n` : "") + (item.result ?? "")}</div>}
        </div>
      );
    }
  }
});

export function Composer({ view }: { view?: AgentView }) {
  const settings = useStore((s) => s.settings);
  const claude = useStore((s) => s.claude);
  const peers = useStore((s) => s.peers);
  const repo = useStore((s) => s.repo);
  const [text, setText] = useState("");
  const [provider, setProvider] = useState<ProviderId>(settings?.defaultProvider ?? "claude-code");
  const [model, setModel] = useState(settings?.defaultModel?.[provider] ?? "default");
  const [models, setModels] = useState<Record<string, string[]>>({ "claude-code": PROVIDERS["claude-code"].models });
  const [access, setAccess] = useState(settings?.access ?? "edits");
  const box = useRef<HTMLTextAreaElement>(null);

  // each keyed provider's models, once
  const keyed = (["openai", "openrouter", "gemini"] as const).filter((p) => settings?.keys?.[p]).join(",");
  useEffect(() => {
    for (const p of keyed.split(",").filter(Boolean) as ProviderId[]) {
      if (models[p]) continue;
      void window.cork.listModels(p).then((list) => {
        setModels((m) => ({ ...m, [p]: list }));
        if (p === provider && (!model || model === "default")) setModel(settings?.defaultModel?.[p] || list[0] || "");
      });
    }
  }, [keyed]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const focus = () => box.current?.focus();
    window.addEventListener("cork:compose", focus);
    return () => window.removeEventListener("cork:compose", focus);
  }, []);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 220)}px`;
  }, [text]);

  const running = view && !view.remote && busy(view.info.status);
  const hasKey = provider === "claude-code" ? Boolean(claude.path) : Boolean(settings?.keys?.[provider]);

  const submit = async () => {
    const prompt = text.trim();
    if (!prompt) return;
    if (!repo) return toast("Open a repo first.");
    if (view) {
      setText("");
      await sendTo(view.info.id, prompt);
      return;
    }
    if (!hasKey) {
      openSettings();
      return toast(provider === "claude-code" ? "Install Claude Code first, then sign in once." : `Add your ${PROVIDERS[provider].label} key first.`);
    }
    setText("");
    await startAgent({ provider, model, access, prompt });
    void window.cork.setSettings({ defaultProvider: provider, defaultModel: { ...(settings?.defaultModel ?? {}), [provider]: model } as never, access });
  };

  const placeholder = view
    ? view.remote
      ? `Message ${peers[view.remote]?.name ?? "their"}'s agent ${view.info.name}…`
      : `Tell ${view.info.name} what next…`
    : "Describe what you want built…";

  return (
    <div className="composer">
      <textarea
        ref={box}
        rows={1}
        value={text}
        placeholder={placeholder}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            void submit();
          }
        }}
        spellCheck
      />
      <div className="row">
        {!view && (
          <>
            <select
              className="select"
              value={`${provider}|${model}`}
              title="Model"
              onChange={(e) => {
                const [p, m] = e.target.value.split("|") as [ProviderId, string];
                if (p !== "claude-code" && !settings?.keys?.[p]) {
                  openSettings();
                  return;
                }
                setProvider(p);
                setModel(m || settings?.defaultModel?.[p] || models[p]?.[0] || "");
              }}
            >
              {(Object.keys(PROVIDERS) as ProviderId[]).map((p) => {
                const usable = p === "claude-code" ? Boolean(claude.path) : Boolean(settings?.keys?.[p]);
                const list = models[p] ?? [];
                return (
                  <optgroup key={p} label={p === "claude-code" ? "Claude (your plan)" : PROVIDERS[p].label}>
                    {!usable ? (
                      <option value={`${p}|`}>{p === "claude-code" ? "Install Claude Code…" : "Add a key…"}</option>
                    ) : list.length ? (
                      list.slice(0, 200).map((id) => (
                        <option key={id} value={`${p}|${id}`}>
                          {p === "claude-code" ? (id === "default" ? "Claude, default" : `Claude ${id[0].toUpperCase()}${id.slice(1)}`) : id}
                        </option>
                      ))
                    ) : (
                      <option value={`${p}|${p === provider ? model : ""}`}>{p === provider && model ? model : "Pick to load models"}</option>
                    )}
                  </optgroup>
                );
              })}
            </select>
            <button
              className={`btn ghost${access === "full" ? "" : " muted"}`}
              style={{ height: 26, padding: "0 8px", fontSize: 12, color: access === "full" ? "var(--warn)" : "var(--text-3)" }}
              title={access === "full" ? "It edits files and runs commands (tests, builds) without asking. Click to limit it to edits." : "It edits files; commands are refused. Click to let it run commands too."}
              onClick={() => setAccess(access === "full" ? "edits" : "full")}
            >
              <Icon name={access === "full" ? "play" : "shield"} size={11} />
              {access === "full" ? "Runs commands" : "Edits only"}
            </button>
          </>
        )}
        <span className="spacer" />
        {running && !text.trim() ? (
          <button className="send stop" onClick={() => window.cork.stopAgent(view!.info.id)} title="Stop">
            <Icon name="stop" size={10} />
          </button>
        ) : (
          <button className="send" disabled={!text.trim()} onClick={() => void submit()} title={view ? "Send (⏎)" : "Start an agent (⏎)"}>
            <Icon name="up" size={14} />
          </button>
        )}
      </div>
    </div>
  );
}
