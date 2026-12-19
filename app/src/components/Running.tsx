// What the project runs, and what is up: one card per service (the app, an
// API, a container, a database), each started and stopped on its own, its
// address, how long it has been up, and its output.
import { useEffect, useRef, useState } from "react";

import type { Service, ServiceState } from "../../shared/types";
import { showPreview } from "../actions";
import { useStore } from "../store";
import { Icon } from "./bits";

const KIND: Record<Service["kind"], { label: string; icon: string }> = {
  web: { label: "Web app", icon: "desktop" },
  api: { label: "API", icon: "code" },
  container: { label: "Container", icon: "extensions" },
  database: { label: "Database", icon: "cloud" },
  worker: { label: "Worker", icon: "output" },
};

const STATUS: Record<ServiceState["status"], string> = { stopped: "Stopped", starting: "Starting", running: "Running", crashed: "Crashed", exited: "Finished" };

function uptime(since?: number): string {
  if (!since) return "";
  const s = Math.max(0, Math.round((Date.now() - since) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}

function Card({ service, state, on, preview, onPick }: { service: Service; state: ServiceState; on: boolean; preview: boolean; onPick: () => void }) {
  const up = state.status === "running" || state.status === "starting";
  return (
    <div className={`svc-card ${state.status}${on ? " on" : ""}`} onPointerDown={(e) => e.button === 0 && onPick()}>
      <div className="svc-top">
        <span className="svc-icon">
          <Icon name={KIND[service.kind].icon} size={15} />
        </span>
        <span className="svc-name">{service.name}</span>
        {preview && <span className="tag">preview</span>}
      </div>
      <div className="svc-kind">
        {KIND[service.kind].label}
        {service.framework ? ` · ${service.framework}` : service.image ? ` · ${service.image}` : ""}
      </div>
      <div className="svc-status">
        <span className={`svc-dot ${state.status}`} />
        {STATUS[state.status]}
        {state.status === "running" && state.startedAt ? <span className="muted"> · {uptime(state.startedAt)}</span> : null}
        {state.status === "crashed" && state.exitCode !== undefined ? <span className="muted"> · code {state.exitCode}</span> : null}
      </div>
      {state.url && up && (
        <button
          className="svc-url"
          onPointerDown={(e) => {
            e.stopPropagation();
            if (e.button !== 0) return;
            if (preview) showPreview();
            else window.cork.openExternal(state.url!);
          }}
        >
          {state.url.replace(/^https?:\/\//, "").replace(/\/$/, "")}
          <Icon name="external" size={10} />
        </button>
      )}
      <div className="svc-actions">
        {up ? (
          <>
            <button className="pill-btn" onPointerDown={(e) => (e.stopPropagation(), e.button === 0 && void window.cork.startService(service.id))}>
              <Icon name="reload" size={11} /> Restart
            </button>
            <button className="pill-btn" onPointerDown={(e) => (e.stopPropagation(), e.button === 0 && void window.cork.stopService(service.id))}>
              <Icon name="stop" size={9} /> Stop
            </button>
          </>
        ) : (
          <button className="pill-btn primary" onPointerDown={(e) => (e.stopPropagation(), e.button === 0 && void window.cork.startService(service.id))}>
            <Icon name="play" size={10} /> Start
          </button>
        )}
      </div>
    </div>
  );
}

export function RunningView() {
  const snapshot = useStore((s) => s.services);
  const [picked, setPicked] = useState<string | null>(null);
  const [, tick] = useState(0);
  const logRef = useRef<HTMLPreElement>(null);
  const main = snapshot.services.filter((s) => !s.alternate);
  const more = snapshot.services.filter((s) => s.alternate);
  const [showMore, setShowMore] = useState(false);
  const selected = snapshot.services.find((s) => s.id === picked) ?? main.find((s) => snapshot.states[s.id]?.status !== "stopped") ?? main[0];
  const log = selected ? (snapshot.states[selected.id]?.log ?? "") : "";

  useEffect(() => {
    const timer = window.setInterval(() => tick((n) => n + 1), 1000);
    return () => window.clearInterval(timer);
  }, []);
  useEffect(() => {
    const el = logRef.current;
    if (el && el.scrollHeight - el.scrollTop - el.clientHeight < 120) el.scrollTop = el.scrollHeight;
  }, [log]);

  const running = main.filter((s) => ["running", "starting"].includes(snapshot.states[s.id]?.status ?? "stopped")).length;

  return (
    <div className="running">
      <div className="running-head">
        <div>
          <h2>What's running</h2>
          <p>
            {main.length ? `${running} of ${main.length} running.` : "Nothing to run yet."} Everything this project can run, found in its files. Start, stop and read each on its own.
          </p>
        </div>
        <span className="spacer" />
        <button className="pill-btn" onPointerDown={(e) => e.button === 0 && void window.cork.refreshServices()} title="Look again for services">
          <Icon name="reload" size={11} /> Look again
        </button>
      </div>
      <div className="svc-grid">
        {main.map((service) => (
          <Card key={service.id} service={service} state={snapshot.states[service.id] ?? { status: "stopped", log: "" }} on={selected?.id === service.id} preview={snapshot.preview === service.id} onPick={() => setPicked(service.id)} />
        ))}
        {showMore &&
          more.map((service) => (
            <Card key={service.id} service={service} state={snapshot.states[service.id] ?? { status: "stopped", log: "" }} on={selected?.id === service.id} preview={snapshot.preview === service.id} onPick={() => setPicked(service.id)} />
          ))}
        {!main.length && (
          <div className="svc-empty">
            <Icon name="play" size={18} />
            <p>No app, API or container found yet. Ask an agent to make one, and it shows up here.</p>
          </div>
        )}
      </div>
      {more.length > 0 && (
        <button className="link small" onClick={() => setShowMore(!showMore)}>
          {showMore ? "Fewer" : `${more.length} more ways to run it`}
        </button>
      )}
      {selected && (
        <div className="svc-log">
          <div className="svc-log-head">
            <span className={`svc-dot ${snapshot.states[selected.id]?.status ?? "stopped"}`} />
            {selected.name}
            <code>{selected.command}</code>
          </div>
          <pre ref={logRef}>{log || "No output yet. Start it to see what it says."}</pre>
        </div>
      )}
    </div>
  );
}
