// Everything the agents say and do to each other, as one conversation: a
// message one agent sent another, a collision Cork stopped, an agent
// finishing, a teammate's agent asking yours. Each comes with what you can
// do about it, right there.
import { memo, useLayoutEffect, useMemo, useRef } from "react";

import { openFile, showCode, showPreview } from "../actions";
import { agentColor, type AgentView, get, set, type State, useStore } from "../store";
import { AgentFace, Icon } from "./bits";

export type FeedEvent = {
  id: string;
  at: number;
  agentId: string;
  kind: "asked" | "message" | "sent" | "caught" | "finished" | "edited" | "problem";
  who: string;
  text: string;
  file?: string;
};

const SENDS = /send_agent_message|message_agent|agent_message|handoff/i;

/** The feed, from every agent's timeline. */
export function feedOf(agents: Record<string, AgentView>, s: State): FeedEvent[] {
  const out: FeedEvent[] = [];
  for (const view of Object.values(agents)) {
    const id = view.info.id;
    const owner = view.remote ? (s.peers[view.remote]?.name ?? view.info.owner.name) : "You";
    let lastText: { text: string; at: number } | null = null;
    view.items.forEach((item, i) => {
      if (item.kind === "user") {
        if (item.from) out.push({ id: `${id}:${item.id}`, at: item.at, agentId: id, kind: "message", who: item.from, text: item.text });
        else if (i === 0 || view.remote) out.push({ id: `${id}:${item.id}`, at: item.at, agentId: id, kind: "asked", who: owner, text: item.text });
      } else if (item.kind === "tool") {
        if (item.state === "blocked") out.push({ id: `${id}:${item.id}`, at: item.at, agentId: id, kind: "caught", who: "Cork", text: item.result?.split("\n")[0] || `Stopped ${view.info.name} from overwriting a teammate's change`, file: item.file });
        else if (SENDS.test(item.tool) || SENDS.test(item.title)) out.push({ id: `${id}:${item.id}`, at: item.at, agentId: id, kind: "sent", who: view.info.name, text: item.detail || item.title });
        else if (item.file && item.state === "done" && (item.added || item.removed)) out.push({ id: `${id}:${item.id}`, at: item.at, agentId: id, kind: "edited", who: view.info.name, text: item.title, file: item.file });
      } else if (item.kind === "notice" && item.tone !== "info") {
        out.push({ id: `${id}:${item.id}`, at: item.at, agentId: id, kind: item.tone === "warn" ? "caught" : "problem", who: item.tone === "warn" ? "Cork" : view.info.name, text: item.text });
      } else if (item.kind === "text" && item.text.trim()) lastText = { text: item.text, at: item.at };
    });
    if (lastText && (view.info.status === "idle" || view.info.status === "stopped")) {
      const t = lastText as { text: string; at: number };
      out.push({ id: `${id}:done:${t.at}`, at: t.at, agentId: id, kind: "finished", who: view.info.name, text: t.text });
    }
  }
  return out.sort((a, b) => a.at - b.at).slice(-400);
}

const when = (at: number) => new Date(at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

function reply(agentId: string): void {
  set({ selected: agentId });
  window.setTimeout(() => window.dispatchEvent(new Event("cork:compose")), 30);
}

const Row = memo(function Row({ e, view, color }: { e: FeedEvent; view?: AgentView; color: string }) {
  const name = view?.info.name ?? "An agent";
  const verb = { asked: `asked ${name}`, message: `→ ${name}`, sent: "sent a message", caught: `stopped a collision`, finished: "finished", edited: "edited", problem: "hit a problem" }[e.kind];
  return (
    <div className={`feed-row ${e.kind}`} style={{ ["--c" as string]: color }}>
      <div className="feed-avatar">
        {e.kind === "caught" ? (
          <span className="cork-badge">
            <Icon name="shield" size={13} />
          </span>
        ) : view ? (
          <AgentFace agent={view.info} color={color} small />
        ) : null}
      </div>
      <div className="feed-body">
        <div className="feed-meta">
          <span className="feed-who">{e.kind === "message" || e.kind === "asked" || e.kind === "caught" ? e.who : name}</span>
          <span className="feed-verb">{verb}</span>
          {e.file && <span className="feed-file">{e.file.split("/").pop()}</span>}
          <span className="feed-time">{when(e.at)}</span>
        </div>
        {e.kind !== "edited" && <div className="feed-text">{e.text.length > 600 ? `${e.text.slice(0, 600)}…` : e.text}</div>}
        <div className="feed-actions">
          {(e.kind === "message" || e.kind === "sent" || e.kind === "finished" || e.kind === "problem" || e.kind === "asked") && (
            <button className="pill-btn" onPointerDown={(ev) => ev.button === 0 && reply(e.agentId)}>
              <Icon name="message" size={11} /> Reply
            </button>
          )}
          {e.kind === "finished" && (
            <button className="pill-btn" onPointerDown={(ev) => ev.button === 0 && showPreview()}>
              <Icon name="eye" size={11} /> See it
            </button>
          )}
          {e.kind === "finished" && (
            <button className="pill-btn" onPointerDown={(ev) => ev.button === 0 && showCode()}>
              <Icon name="code" size={11} /> Changes
            </button>
          )}
          {e.file && (
            <button className="pill-btn" onPointerDown={(ev) => ev.button === 0 && openFile(e.file!)}>
              <Icon name="file" size={11} /> Open file
            </button>
          )}
          <button className="pill-btn ghost" onPointerDown={(ev) => ev.button === 0 && set({ selected: e.agentId })}>
            Open chat
          </button>
        </div>
      </div>
    </div>
  );
});

export function ActivityFeed() {
  const agents = useStore((s) => s.agents);
  const peers = useStore((s) => s.peers);
  const events = useMemo(() => feedOf(agents, get()), [agents, peers]);
  const ref = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  });
  const s = get();
  return (
    <div
      className="feed"
      ref={ref}
      onScroll={(e) => {
        const el = e.currentTarget;
        stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
      }}
    >
      {!events.length && (
        <div className="feed-empty">
          <div className="feed-empty-mark">
            <Icon name="message" size={22} />
          </div>
          <h3>When agents talk, it shows up here</h3>
          <p>Yours and your teammates': what they ask each other, what Cork stops before it breaks something, and what each one finishes. Act on any of it in one click.</p>
        </div>
      )}
      {events.map((e) => {
        const view = agents[e.agentId];
        return <Row key={e.id} e={e} view={view} color={view ? agentColor(view, s) : "var(--text-3)"} />;
      })}
    </div>
  );
}
