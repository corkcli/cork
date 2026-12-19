import { useEffect } from "react";

import { boot, openRepo, openSettings, presenceChanged, refreshFiles, runPreview } from "./actions";
import { saveFocused } from "./components/EditorArea";
import { Home } from "./components/Home";
import { Palette } from "./components/Palette";
import { Studio } from "./components/Studio";
import { useProblems } from "./components/Views";
import { closeTab, focusedGroup, splitWith } from "./layout";
import { agentEvent, get, roomFrame, set, studio, useStore } from "./store";
import { openEditor } from "./vscode/editors";
import { startEngine } from "./vscode/engine";
import { watchLooks } from "./vscode/looks";

function palette(text: string): void {
  set({ palette: true, paletteText: text });
}

function useBridge(): void {
  useEffect(() => {
    void boot();
    let refresh = 0;
    const offs = [
      window.cork.onAgentEvent(agentEvent),
      window.cork.onLive(roomFrame),
      window.cork.onLiveState((live) => set({ live })),
      window.cork.onPreview((preview) => set({ preview })),
      window.cork.onServices((services) => set({ services })),
      window.cork.onTeammates((teammates) => set({ teammates })),
      window.cork.onSettings((settings) => set({ settings })),
      window.cork.onFilesChanged((paths) => {
        const s = get();
        const now = Date.now();
        const changed = { ...s.changed };
        for (const p of paths) changed[p] = now;
        set({ changed });
        window.clearTimeout(refresh);
        refresh = window.setTimeout(() => void refreshFiles(), 400);
      }),
      window.cork.onMenu((command) => {
        const st = get().studio;
        switch (command) {
          case "view:files":
          case "view:search":
          case "view:problems":
          case "view:extensions": {
            const side = command.slice(5) as "files" | "search" | "problems" | "extensions";
            studio({ mode: "code", codeSide: st.mode === "code" && st.codeSide === side ? null : side });
            if (side === "search") window.setTimeout(() => window.dispatchEvent(new Event("cork:focus-search")), 30);
            return;
          }
          case "view:people":
            return studio({ sidebar: true });
          case "view:agents":
            return studio({ chat: true });
          case "mode:preview":
          case "mode:code":
          case "mode:running":
            return studio({ mode: command.slice(5) as "preview" | "code" | "running" });
          case "dock:left":
            return studio({ sidebar: !st.sidebar });
          case "dock:right":
            return studio({ chat: !st.chat });
          case "dock:bottom":
            return studio({ mode: st.mode === "running" ? "preview" : "running" });
          case "open-repo":
            return void openRepo();
          case "new-agent":
            set({ selected: null });
            studio({ chat: true });
            return void window.setTimeout(() => window.dispatchEvent(new Event("cork:compose")), 20);
          case "new-file":
            studio({ mode: "code", codeSide: "files" });
            return void window.setTimeout(() => window.dispatchEvent(new Event("cork:new-file")), 20);
          case "save":
            return saveFocused();
          case "close-tab": {
            if (get().settingsOpen) return set({ settingsOpen: false });
            const g = focusedGroup();
            if (st.mode === "code" && g?.active) closeTab(g.id, g.active);
            return;
          }
          case "split": {
            const g = focusedGroup();
            const tab = g?.tabs.find((t) => t.id === g.active);
            return void (tab && g && splitWith(tab, g.id, "right"));
          }
          case "settings":
            return openSettings();
          case "palette-files":
            return palette("");
          case "palette-commands":
            return palette(">");
          case "run":
            return void runPreview();
        }
      }),
    ];
    const palettes = (e: Event) => palette((e as CustomEvent<string>).detail ?? "");
    window.addEventListener("cork:palette", palettes);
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
      window.removeEventListener("cork:palette", palettes);
      window.removeEventListener("keydown", keys);
    };
  }, []);
}

/** Glass or solid panels, and motion, as the person set them. */
function useLooks(): void {
  const glass = useStore((s) => s.settings?.glass !== false);
  const still = useStore((s) => Boolean(s.settings?.reduceMotion));
  useEffect(() => {
    const blur = window.cork.platform === "darwin" || window.cork.platform === "win32";
    document.body.classList.toggle("glass-native", glass && blur);
    document.body.classList.toggle("solid", !glass);
    document.body.classList.toggle("reduce-motion", still);
  }, [glass, still]);
}

/** VS Code's services, once the window knows its repo. */
function useEngine(): void {
  const root = useStore((s) => s.repo?.root);
  useEffect(() => {
    if (!root) return;
    void startEngine(root, openEditor).then(
      async () => {
        await watchLooks();
        set({ engine: true });
      },
      (error) => {
        console.error("The editor did not start", error);
        set({ toast: "The editor did not start. Reload the window (⌘R)." });
      },
    );
  }, [root]);
}

export function App() {
  useBridge();
  useEngine();
  useLooks();
  useProblems();
  const ready = useStore((s) => s.ready);
  const repo = useStore((s) => s.repo);
  const paletteOpen = useStore((s) => s.palette);
  const toast = useStore((s) => s.toast);
  const editors = useStore((s) => s.editors);
  const route = useStore((s) => s.route);
  useEffect(() => presenceChanged(), [editors, route]);

  return (
    <>
      {ready && (repo ? <Studio /> : <Home />)}
      {paletteOpen && <Palette />}
      {toast && <div className="toast">{toast}</div>}
    </>
  );
}
