// The app being built, live, with everyone on it: teammates' pointers where
// their pointers are, and each agent's cursor on the elements its edit
// touches, typing as it goes. The page itself never knows: the preview's
// preload finds elements and says where they are; this draws over them.
import { useEffect, useMemo, useRef, useState } from "react";

import { routeMatches, touchOf } from "../../shared/touch";
import type { PreviewTarget, Touch } from "../../shared/types";
import { openFile, presenceChanged, runPreview } from "../actions";
import { agentColor, busy, get, set, useStore } from "../store";
import { Cursor, Icon } from "./bits";

type Located = { pointers: Record<string, { x: number; y: number } | null>; touches: Record<string, Array<{ x: number; y: number; w: number; h: number }>> };

export function PreviewView() {
  const preview = useStore((s) => s.preview);
  const [manual, setManual] = useState("");
  const url = preview.state === "running" ? preview.url : manual;
  if (url) return <Running url={url} onClose={manual ? () => setManual("") : undefined} />;
  return <NotRunning onUrl={setManual} />;
}

function NotRunning({ onUrl }: { onUrl: (url: string) => void }) {
  const preview = useStore((s) => s.preview);
  const repo = useStore((s) => s.repo);
  const [address, setAddress] = useState("http://localhost:3000");
  const logRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (logRef.current) logRef.current.scrollTop = logRef.current.scrollHeight;
  });

  if (preview.state === "starting" || preview.state === "failed") {
    return (
      <div className="stage" style={{ alignItems: "center" }}>
        <div className="empty">
          {preview.state === "starting" ? <div className="spin" style={{ width: 22, height: 22 }} /> : <Icon name="alert" size={22} style={{ color: "var(--bad)" }} />}
          <h2>{preview.state === "starting" ? `Starting ${preview.target.label}` : `${preview.target.label} stopped`}</h2>
          <p className="muted">
            <code>{preview.target.command}</code>
          </p>
          <div className="log" ref={logRef}>
            {preview.log || "…"}
          </div>
          <div style={{ display: "flex", gap: 6 }}>
            {preview.state === "failed" ? (
              <button className="btn primary" onPointerDown={() => runPreview(preview.target)}>
                Try again
              </button>
            ) : (
              <button className="btn" onPointerDown={() => window.cork.stopPreview()}>
                Stop
              </button>
            )}
          </div>
          <OtherTargets current={preview.target} targets={preview.targets} />
        </div>
      </div>
    );
  }

  const targets = preview.state === "idle" ? preview.targets : [];
  return (
    <div className="stage" style={{ alignItems: "center" }}>
      <div className="empty">
        <h2>See {repo?.name ?? "your app"} running</h2>
        <p>Run it here and watch every change land live, yours, your teammates' and every agent's.</p>
        {targets.length > 0 ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 6, width: "100%" }}>
            {targets.slice(0, 6).map((t, i) => (
              <button key={t.dir + t.command} className={`btn ${i === 0 ? "primary big" : ""}`} style={{ justifyContent: "space-between" }} onPointerDown={() => runPreview(t)}>
                <span style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <Icon name="play" size={11} />
                  {t.label}
                </span>
                <code className="muted" style={{ fontSize: 11 }}>
                  {t.command}
                </code>
              </button>
            ))}
          </div>
        ) : (
          <p className="muted">No dev command found in package.json. Open the address your app runs on instead.</p>
        )}
        <div style={{ display: "flex", gap: 6, width: "100%" }}>
          <input className="address" value={address} onChange={(e) => setAddress(e.target.value)} onKeyDown={(e) => e.key === "Enter" && onUrl(address)} spellCheck={false} />
          <button className="btn" onClick={() => onUrl(address)}>
            Open
          </button>
        </div>
      </div>
    </div>
  );
}

const key = (t: PreviewTarget) => `${t.dir}|${t.command}`;

/** After a run fails, or while one starts: the other ways to run the repo. */
function OtherTargets({ current, targets }: { current: PreviewTarget; targets: PreviewTarget[] }) {
  const others = targets.filter((t) => key(t) !== key(current));
  if (!others.length) return null;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 6, width: "100%", marginTop: 6 }}>
      <div className="muted" style={{ fontSize: 11.5, textAlign: "left" }}>
        Run something else
      </div>
      {others.slice(0, 6).map((t) => (
        <button key={key(t)} className="btn" style={{ justifyContent: "space-between" }} onPointerDown={() => runPreview(t)}>
          <span style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Icon name="play" size={11} />
            {t.label}
          </span>
          <code className="muted" style={{ fontSize: 11 }}>
            {t.command}
          </code>
        </button>
      ))}
    </div>
  );
}

/** What is running, and a switch to run something else instead. */
function RunningPicker() {
  const preview = useStore((s) => s.preview);
  if (preview.state !== "running" || preview.targets.length < 2) return null;
  return (
    <select
      className="select"
      value={key(preview.target)}
      title="Run something else"
      onChange={(e) => {
        const next = preview.targets.find((t) => key(t) === e.target.value);
        if (next) void runPreview(next);
      }}
    >
      {preview.targets.map((t) => (
        <option key={key(t)} value={key(t)}>
          {t.label}
        </option>
      ))}
    </select>
  );
}

const DEVICES = { desktop: "", tablet: "tablet", phone: "phone" } as const;

function Running({ url, onClose }: { url: string; onClose?: () => void }) {
  const ref = useRef<Electron.WebviewTag | null>(null);
  const [address, setAddress] = useState(url);
  const [device, setDevice] = useState<keyof typeof DEVICES>("desktop");
  const [located, setLocated] = useState<Located>({ pointers: {}, touches: {} });
  const [ready, setReady] = useState(false);
  const route = useStore((s) => s.route);
  const agents = useStore((s) => s.agents);
  const peers = useStore((s) => s.peers);
  const following = useStore((s) => s.following);
  const origin = useMemo(() => new URL(url).origin, [url]);
  const askId = useRef(0);
  const overlay = useRef<HTMLDivElement>(null);

  // the webview's own events
  useEffect(() => {
    const view = ref.current;
    if (!view) return;
    const onMessage = (event: Electron.IpcMessageEvent) => {
      const [arg] = event.args;
      if (event.channel === "pointer") presenceChanged({ pointer: arg });
      else if (event.channel === "route") {
        set({ route: String(arg) });
        presenceChanged();
      } else if (event.channel === "located") {
        if (arg.id === askId.current) setLocated({ pointers: arg.pointers, touches: arg.touches });
      } else if (event.channel === "moved") locate();
    };
    const onNavigate = () => setAddress(view.getURL());
    const onReady = () => setReady(true);
    view.addEventListener("ipc-message", onMessage);
    view.addEventListener("did-navigate", onNavigate);
    view.addEventListener("did-navigate-in-page", onNavigate);
    view.addEventListener("dom-ready", onReady);
    return () => {
      view.removeEventListener("ipc-message", onMessage);
      view.removeEventListener("did-navigate", onNavigate);
      view.removeEventListener("did-navigate-in-page", onNavigate);
      view.removeEventListener("dom-ready", onReady);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // what to find on this page: pointers of people on it, edits of agents
  const wanted = useMemo(() => {
    const now = Date.now();
    const pointers = Object.entries(peers)
      .filter(([, p]) => p.presence?.view === "preview" && p.presence.pointer && routeMatches(p.presence.pointer.route, route))
      .map(([conn, p]) => ({ key: conn, ...p.presence!.pointer! }));
    const touches: Array<{ key: string; touch: Touch }> = [];
    const elsewhere: Array<{ id: string; touch: Touch }> = [];
    for (const [id, view] of Object.entries(agents)) {
      const live = view.typing && !view.typing.done ? touchOf(view.typing.file, view.typing.text, view.typing.anchor ?? "") : null;
      const touch = live ?? (view.touch && now - view.touch.at < 30_000 ? view.touch : null);
      if (!touch || (!touch.texts.length && !touch.classes.length)) continue;
      if (touch.route && !routeMatches(touch.route, route)) elsewhere.push({ id, touch });
      else touches.push({ key: id, touch });
    }
    return { pointers, touches, elsewhere };
  }, [peers, agents, route]);

  const locate = () => {
    const view = ref.current;
    if (!view || !ready) return;
    askId.current += 1;
    const { pointers, touches } = wanted;
    view.send("locate", {
      id: askId.current,
      pointers,
      touches: touches.map((t) => ({ key: t.key, texts: t.touch.texts, classes: t.touch.classes })),
    });
  };

  useEffect(() => {
    if (!ready) return;
    locate();
    if (!wanted.pointers.length && !wanted.touches.length) return;
    const timer = window.setInterval(locate, 120);
    return () => window.clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wanted, ready]);

  // following someone onto their page
  const followed = following ? peers[following] : undefined;
  useEffect(() => {
    const target = followed?.presence?.view === "preview" ? (followed.presence.pointer?.route ?? followed.presence.route) : undefined;
    if (target && target !== route && ref.current) void ref.current.loadURL(origin + target);
  }, [followed?.presence?.route, followed?.presence?.pointer?.route]); // eslint-disable-line react-hooks/exhaustive-deps

  const go = (to: string) => {
    const target = /^https?:\/\//.test(to) ? to : origin + (to.startsWith("/") ? to : `/${to}`);
    void ref.current?.loadURL(target);
  };

  const s = get();
  return (
    <>
      <div className="bar">
        <button className="btn ghost icon" onClick={() => ref.current?.goBack()} title="Back">
          <Icon name="back" />
        </button>
        <button className="btn ghost icon" onClick={() => ref.current?.goForward()} title="Forward">
          <Icon name="forward" />
        </button>
        <button className="btn ghost icon" onClick={() => ref.current?.reload()} title="Reload">
          <Icon name="reload" />
        </button>
        <input className="address" value={address} onChange={(e) => setAddress(e.target.value)} onKeyDown={(e) => e.key === "Enter" && go(address)} spellCheck={false} />
        <RunningPicker />
        <div className="segmented">
          {(Object.keys(DEVICES) as Array<keyof typeof DEVICES>).map((d) => (
            <button key={d} className={device === d ? "on" : ""} onClick={() => setDevice(d)} title={d} style={{ padding: "0 8px" }}>
              <Icon name={d} size={13} />
            </button>
          ))}
        </div>
        <button className="btn ghost icon" onClick={() => window.cork.openExternal(address)} title="Open in your browser">
          <Icon name="external" />
        </button>
        {onClose && (
          <button className="btn ghost icon" onClick={onClose} title="Close">
            <Icon name="x" />
          </button>
        )}
      </div>
      <div className={`stage ${DEVICES[device]}`}>
        <div className="frame-wrap">
          <webview ref={ref as never} src={url} className="frame" partition="persist:preview" />
          <div className="overlay" ref={overlay}>
            {wanted.touches.map(({ key }) => {
              const view = agents[key];
              const rects = located.touches[key] ?? [];
              if (!view || !rects.length) return null;
              const color = agentColor(view, s);
              const fresh = view.touch && Date.now() - view.touch.at < 1000;
              const typing = view.typing && !view.typing.done ? view.typing.text : undefined;
              return (
                <div key={key}>
                  {rects.map((r, i) => (
                    <div
                      key={i}
                      className={`touch-box${fresh ? " landed" : ""}`}
                      style={{ ["--c" as string]: color, transform: `translate3d(${r.x - 3}px, ${r.y - 3}px, 0)`, width: r.w + 6, height: r.h + 6 }}
                    />
                  ))}
                  {(() => {
                    // at the end of the element, kept on the stage; its label and what it
                    // types open to the left near the right edge
                    const width = overlay.current?.clientWidth ?? 1200;
                    const x = Math.min(rects[0].x + rects[0].w - 6, width - 24);
                    return <Cursor x={x} y={rects[0].y + Math.min(rects[0].h, 28) - 6} color={color} label={view.info.name} agent typed={typing} flip={x > width - 300} />;
                  })()}
                </div>
              );
            })}
            {wanted.pointers.map(({ key }) => {
              const at = located.pointers[key];
              const peer = peers[key];
              if (!at || !peer) return null;
              return <Cursor key={key} x={at.x} y={at.y} color={peer.color} label={peer.name} flip={at.x > (overlay.current?.clientWidth ?? 1200) - 160} />;
            })}
          </div>
          {wanted.elsewhere.length > 0 || Object.values(agents).some((a) => a.typing && !a.typing.done) ? (
            <div className="route-chips">
              {wanted.elsewhere.map(({ id, touch }) => {
                const view = agents[id];
                if (!view) return null;
                return (
                  <button key={id} className="chip" onClick={() => go(touch.route!.replace(/\[[^\]]+\]/g, "1"))}>
                    <span className="face agent small" style={{ ["--c" as string]: agentColor(view, s), width: 18, height: 18 }}>
                      <Icon name="spark" size={10} />
                    </span>
                    {view.info.name} is changing <b>{touch.route}</b>
                    <Icon name="forward" size={11} />
                  </button>
                );
              })}
              {Object.values(agents)
                .filter((a) => a.typing && !a.typing.done && busy(a.info.status) && !(located.touches[a.info.id] ?? []).length && !wanted.elsewhere.some((e) => e.id === a.info.id))
                .map((a) => (
                  <button key={a.info.id} className="chip" onClick={() => openFile(a.typing!.file)}>
                    <span className="face agent small" style={{ ["--c" as string]: agentColor(a, s), width: 18, height: 18 }}>
                      <Icon name="spark" size={10} />
                    </span>
                    {a.info.name} is writing <b>{a.typing!.file.split("/").pop()}</b>
                    <Icon name="code" size={11} />
                  </button>
                ))}
            </div>
          ) : null}
        </div>
      </div>
    </>
  );
}
