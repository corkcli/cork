// Small shared pieces: icons, faces and the multiplayer cursor.
import type { CSSProperties, ReactNode } from "react";

import type { AgentInfo } from "../../shared/types";

const PATHS: Record<string, ReactNode> = {
  play: <path d="M7 4.5v15l12-7.5z" fill="currentColor" stroke="none" />,
  stop: <rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor" stroke="none" />,
  plus: <path d="M12 5v14M5 12h14" />,
  x: <path d="M6 6l12 12M18 6L6 18" />,
  search: (
    <>
      <circle cx="11" cy="11" r="6.5" />
      <path d="M20 20l-4.2-4.2" />
    </>
  ),
  gear: (
    <>
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z" />
    </>
  ),
  spark: <path d="M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8zM19 16l.8 2.2L22 19l-2.2.8L19 22l-.8-2.2L16 19l2.2-.8z" fill="currentColor" stroke="none" />,
  chevron: <path d="M9 6l6 6-6 6" />,
  back: <path d="M15 6l-6 6 6 6" />,
  forward: <path d="M9 6l6 6-6 6" />,
  reload: <path d="M20 11a8 8 0 1 0-2.3 5.7M20 5v6h-6" />,
  desktop: (
    <>
      <rect x="3" y="4" width="18" height="12" rx="2" />
      <path d="M8 20h8M12 16v4" />
    </>
  ),
  tablet: <rect x="5" y="3" width="14" height="18" rx="2" />,
  phone: <rect x="7" y="3" width="10" height="18" rx="2" />,
  up: <path d="M12 19V5M6 11l6-6 6 6" />,
  file: <path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8zM14 3v5h5" />,
  folder: <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />,
  check: <path d="M5 12.5l4.5 4.5L19 7.5" />,
  alert: <path d="M12 8v5M12 16.5v.5M10.3 4.2L2.6 18a2 2 0 0 0 1.7 3h15.4a2 2 0 0 0 1.7-3L13.7 4.2a2 2 0 0 0-3.4 0z" />,
  shield: <path d="M12 3l8 3v6c0 4.5-3.4 8.3-8 9-4.6-.7-8-4.5-8-9V6z" />,
  eye: (
    <>
      <path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12z" />
      <circle cx="12" cy="12" r="3" />
    </>
  ),
  code: <path d="M8 7l-5 5 5 5M16 7l5 5-5 5" />,
  external: <path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" />,
  message: <path d="M4 5h16v11H8l-4 4z" />,
  trash: <path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13" />,
};

export function Icon({ name, size = 14, style }: { name: keyof typeof PATHS | string; size?: number; style?: CSSProperties }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round" style={{ flex: "none", ...style }} aria-hidden>
      {PATHS[name]}
    </svg>
  );
}

const initial = (name: string) => (name.trim()[0] ?? "?").toUpperCase();

export function Face({ name, color, small, status, title, following }: { name: string; color: string; small?: boolean; status?: string; title?: string; following?: boolean }) {
  return (
    <div className={`face${small ? " small" : ""}${following ? " following" : ""}`} style={{ background: color, ["--c" as string]: color }} title={title ?? name}>
      {initial(name)}
      {status && <span className={`status ${status}`} />}
    </div>
  );
}

export function AgentFace({ agent, color, small }: { agent: AgentInfo; color: string; small?: boolean }) {
  return (
    <div className={`face agent${small ? " small" : ""}`} style={{ ["--c" as string]: color }} title={`${agent.name} · ${agent.status}`}>
      <Icon name="spark" size={small ? 11 : 13} />
      <span className={`status ${agent.status}`} style={{ ["--c" as string]: color }} />
    </div>
  );
}

/** The multiplayer cursor: Figma's arrow, a name, and for an agent what it is typing. */
export function Cursor({ x, y, color, label, agent, typed, flip }: { x: number; y: number; color: string; label: string; agent?: boolean; typed?: string; flip?: boolean }) {
  return (
    <div className={`cursor${flip ? " flip" : ""}`} style={{ transform: `translate3d(${x}px, ${y}px, 0)`, ["--c" as string]: color }}>
      <svg width="18" height="20" viewBox="0 0 18 20">
        <path d="M1.5 1.5l14 7.2-6.3 1.6-3 6.2z" fill={color} stroke="#fff" strokeWidth="1.5" strokeLinejoin="round" />
      </svg>
      <div className="tag-name">
        {agent && <Icon name="spark" size={10} />}
        {label}
      </div>
      {typed !== undefined && (
        <div className="typed">
          {typed.slice(-160)}
          <span className="caret" />
        </div>
      )}
    </div>
  );
}

export function ProviderLabel({ provider, model }: { provider: string; model: string }) {
  const name = provider === "claude-code" ? "Claude" : provider === "openai" ? "OpenAI" : provider === "openrouter" ? "OpenRouter" : "Gemini";
  return (
    <span className="tag">
      {name}
      {model && model !== "default" ? ` · ${model.replace(/^claude-/, "")}` : ""}
    </span>
  );
}
