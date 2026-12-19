// Dragging tabs and views. A press selects at once; moving the pointer a few
// pixels turns it into a drag. Drop targets are marked in the DOM
// (data-drop), so one hit test finds where a drag would land.
import { moveTab, moveView, splitWith } from "./layout";
import type { DockId } from "./layout";
import { type DragItem, type DropTarget, get, set } from "./store";

const THRESHOLD = 4;

function targetAt(x: number, y: number, item: DragItem): DropTarget | null {
  const el = document.elementFromPoint(x, y) as HTMLElement | null;
  const zone = el?.closest<HTMLElement>("[data-drop]");
  if (!zone) return null;
  const kind = zone.dataset.drop;

  if (kind === "tabs" && item.kind === "tab") {
    const tabs = Array.from(zone.querySelectorAll<HTMLElement>("[data-tab]"));
    let index = tabs.length;
    let at = tabs.length ? tabs[tabs.length - 1].getBoundingClientRect().right : zone.getBoundingClientRect().left;
    for (let i = 0; i < tabs.length; i++) {
      const r = tabs[i].getBoundingClientRect();
      if (x < r.left + r.width / 2) {
        index = i;
        at = r.left;
        break;
      }
    }
    return { kind: "tabs", group: zone.dataset.group!, index, x: at };
  }

  if (kind === "group" && item.kind === "tab") {
    const r = zone.getBoundingClientRect();
    const fx = (x - r.left) / r.width;
    const fy = (y - r.top) / r.height;
    const edge = fx < 0.22 ? "left" : fx > 0.78 ? "right" : fy < 0.22 ? "top" : fy > 0.78 ? "bottom" : "center";
    return { kind: "group", group: zone.dataset.group!, edge };
  }

  if (kind === "dock" && item.kind === "view") {
    const views = Array.from(zone.querySelectorAll<HTMLElement>("[data-view]"));
    const vertical = zone.dataset.axis === "y";
    let index = views.length;
    for (let i = 0; i < views.length; i++) {
      const r = views[i].getBoundingClientRect();
      if (vertical ? y < r.top + r.height / 2 : x < r.left + r.width / 2) {
        index = i;
        break;
      }
    }
    return { kind: "dock", dock: zone.dataset.dock as DockId, index };
  }
  return null;
}

function drop(item: DragItem, target: DropTarget): void {
  if (item.kind === "tab") {
    if (target.kind === "tabs") moveTab(item.tab.id, item.from, target.group, target.index);
    else if (target.kind === "group") {
      if (target.edge === "center") {
        if (target.group !== item.from) moveTab(item.tab.id, item.from, target.group, Number.MAX_SAFE_INTEGER);
      } else splitWith(item.tab, target.group, target.edge, item.from);
    }
  } else if (target.kind === "dock") moveView(item.view, target.dock, target.index);
}

/** Call on pointerdown, after selecting: a move past the threshold drags. */
export function beginDrag(event: React.PointerEvent, item: DragItem): void {
  if (event.button !== 0) return;
  const startX = event.clientX;
  const startY = event.clientY;
  let dragging = false;
  let frame = 0;
  let last = { x: startX, y: startY };

  const move = (e: PointerEvent) => {
    last = { x: e.clientX, y: e.clientY };
    if (!dragging) {
      if (Math.hypot(e.clientX - startX, e.clientY - startY) < THRESHOLD) return;
      dragging = true;
      document.body.classList.add("dragging");
    }
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      set({ drag: { item, x: last.x, y: last.y, target: targetAt(last.x, last.y, item) } });
    });
  };
  const end = (e: PointerEvent) => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", end);
    window.removeEventListener("pointercancel", end);
    window.removeEventListener("keydown", key);
    if (frame) cancelAnimationFrame(frame);
    document.body.classList.remove("dragging");
    if (!dragging) return;
    const target = e.type === "pointerup" ? targetAt(e.clientX, e.clientY, item) : null;
    set({ drag: null });
    if (target) drop(item, target);
  };
  const key = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || !get().drag) return;
    dragging = false;
    set({ drag: null });
    end(new PointerEvent("pointercancel"));
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", end);
  window.addEventListener("pointercancel", end);
  window.addEventListener("keydown", key);
}

/** A divider: drag to resize. `onMove` gets the distance from the press. */
export function beginResize(event: React.PointerEvent, axis: "x" | "y", onMove: (delta: number) => void): void {
  if (event.button !== 0) return;
  event.preventDefault();
  const start = axis === "x" ? event.clientX : event.clientY;
  let frame = 0;
  let delta = 0;
  document.body.classList.add(axis === "x" ? "resizing-x" : "resizing-y");
  const move = (e: PointerEvent) => {
    delta = (axis === "x" ? e.clientX : e.clientY) - start;
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      onMove(delta);
    });
  };
  const end = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", end);
    document.body.classList.remove("resizing-x", "resizing-y");
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", end);
}
