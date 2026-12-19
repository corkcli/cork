import { follow, presenceChanged, runPreview } from "../actions";
import { set, useMe, useStore } from "../store";
import { Face, Icon } from "./bits";

export function TopBar() {
  const repo = useStore((s) => s.repo);
  const view = useStore((s) => s.view);
  const live = useStore((s) => s.live);
  const peers = useStore((s) => s.peers);
  const following = useStore((s) => s.following);
  const preview = useStore((s) => s.preview);
  const self = useMe();

  const setView = (next: "preview" | "code") => {
    set({ view: next, following: null });
    presenceChanged();
  };
  const running = preview.state === "running" || preview.state === "starting";

  return (
    <div className="top">
      <button className="repo-name btn ghost" onClick={() => set({ palette: true })} title="Switch repo or find anything (⌘K)">
        <span className="cork-dot" />
        {repo?.name ?? "Cork"}
        {repo?.branch && <span className="branch">{repo.branch}</span>}
      </button>
      <div className="spacer" />
      <div className="center segmented" role="tablist">
        <button className={view === "preview" ? "on" : ""} onClick={() => setView("preview")} title="Preview (⌘1)">
          Preview
        </button>
        <button className={view === "code" ? "on" : ""} onClick={() => setView("code")} title="Code (⌘2)">
          Code
        </button>
      </div>
      <span className={`live-pill ${live.state}`} title={liveTitle(live.state)}>
        <span className="dot" />
        {live.state === "live" ? "Live" : live.state === "connecting" ? "Connecting" : "Just you"}
      </span>
      <div className="faces">
        <Face name={self.name} color={self.color} title={`${self.name} (you)`} />
        {Object.entries(peers).map(([conn, peer]) => (
          <button key={conn} className="btn ghost icon" style={{ width: "auto", padding: 0, height: "auto" }} onClick={() => follow(following === conn ? null : conn)} title={`${peer.name}: click to follow`}>
            <Face name={peer.name} color={peer.color} following={following === conn} />
          </button>
        ))}
      </div>
      <button className={`btn ${running ? "" : "primary"}`} onClick={() => (running ? window.cork.stopPreview() : runPreview())} disabled={!repo}>
        <Icon name={running ? "stop" : "play"} size={11} />
        {running ? "Stop" : "Run"}
      </button>
      <button className="btn ghost icon" onClick={() => set({ settingsOpen: true })} title="Settings (⌘,)">
        <Icon name="gear" />
      </button>
    </div>
  );
}

function liveTitle(state: string): string {
  if (state === "live") return "Everyone with this repo open sees you, your agents and your cursor, live.";
  if (state === "connecting") return "Reaching Cork's live room…";
  return "Sign in to Cork (Settings) to work with your team live. Your agents still run.";
}
