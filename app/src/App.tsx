import { useEffect, useState } from "react";

import { boot, openRepo, presenceChanged, refreshFiles, runPreview } from "./actions";
import { AgentsPanel } from "./components/Agents";
import { CodeView } from "./components/Code";
import { Palette } from "./components/Palette";
import { PreviewView } from "./components/Preview";
import { SettingsSheet } from "./components/Settings";
import { Sidebar } from "./components/Sidebar";
import { TopBar } from "./components/TopBar";
import { Welcome } from "./components/Welcome";
import { agentEvent, get, roomFrame, set, useStore } from "./store";

function useBridge(): void {
  useEffect(() => {
    void boot();
    let refresh = 0;
    const offs = [
      window.cork.onAgentEvent(agentEvent),
      window.cork.onLive(roomFrame),
      window.cork.onLiveState((live) => set({ live })),
      window.cork.onPreview((preview) => set({ preview })),
      window.cork.onTeammates((teammates) => set({ teammates })),
      window.cork.onFilesChanged((paths) => {
        const s = get();
        const now = Date.now();
        const changed = { ...s.changed };
        for (const p of paths) changed[p] = now;
        set({ changed });
        const known = new Set(s.files.map((f) => f.path));
        if (paths.some((p) => !known.has(p))) {
          window.clearTimeout(refresh);
          refresh = window.setTimeout(() => void refreshFiles(), 400);
        }
      }),
      window.cork.onMenu((command) => {
        switch (command) {
          case "open-repo":
            return void openRepo();
          case "new-agent":
            set({ selected: null });
            return void window.dispatchEvent(new Event("cork:compose"));
          case "save":
            return void window.dispatchEvent(new Event("cork:save"));
          case "settings":
            return set({ settingsOpen: true });
          case "view-preview":
            return set({ view: "preview", following: null });
          case "view-code":
            return set({ view: "code", following: null });
          case "palette":
            return set({ palette: !get().palette });
          case "sidebar":
            return set({ sidebar: !get().sidebar });
          case "run":
            return void runPreview();
        }
      }),
    ];
    const keys = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        const s = get();
        if (s.palette) set({ palette: false });
        else if (s.settingsOpen) set({ settingsOpen: false });
        else if (s.following) set({ following: null });
      }
    };
    window.addEventListener("keydown", keys);
    return () => {
      offs.forEach((off) => off());
      window.removeEventListener("keydown", keys);
    };
  }, []);
}

export function App() {
  useBridge();
  const ready = useStore((s) => s.ready);
  const repo = useStore((s) => s.repo);
  const palette = useStore((s) => s.palette);
  const settingsOpen = useStore((s) => s.settingsOpen);
  const toast = useStore((s) => s.toast);

  return (
    <>
      {ready && (repo ? <Workspace /> : <Welcome />)}
      {palette && <Palette />}
      {settingsOpen && <SettingsSheet />}
      {toast && <div className="toast">{toast}</div>}
    </>
  );
}

function Workspace() {
  const view = useStore((s) => s.view);
  const sidebar = useStore((s) => s.sidebar);
  const following = useStore((s) => s.following);
  const peers = useStore((s) => s.peers);
  const active = useStore((s) => s.active);
  const route = useStore((s) => s.route);
  const [codeSeen, setCodeSeen] = useState(view === "code");
  const followed = following ? peers[following] : undefined;

  useEffect(() => {
    if (view === "code") setCodeSeen(true);
  }, [view]);

  // following someone: their view (the file or page comes from each view)
  useEffect(() => {
    const theirs = followed?.presence?.view;
    if (theirs && theirs !== get().view) set({ view: theirs });
  }, [followed?.presence?.view]);

  // stop following someone who left
  useEffect(() => {
    if (following && !followed) set({ following: null });
  }, [following, followed]);

  useEffect(() => presenceChanged(), [view, active, route]);

  return (
    <div className={`app${sidebar ? "" : " no-left"}`}>
      <TopBar />
      <Sidebar />
      <main className={`canvas${followed ? " following" : ""}`} style={followed ? { ["--c" as string]: followed.color } : undefined}>
        {followed && (
          <div className="follow-banner">
            Following {followed.name}
            <span style={{ opacity: 0.8 }}>· Esc to stop</span>
          </div>
        )}
        <div style={{ display: view === "preview" ? "flex" : "none", flexDirection: "column", flex: 1, minHeight: 0 }}>
          <PreviewView />
        </div>
        {codeSeen && (
          <div style={{ display: view === "code" ? "flex" : "none", flexDirection: "column", flex: 1, minHeight: 0 }}>
            <CodeView />
          </div>
        )}
      </main>
      <AgentsPanel />
    </div>
  );
}
