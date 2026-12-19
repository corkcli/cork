// Inside the preview (the app being built), in an isolated world: where this
// person's pointer is, said as an element path so it lands on the same spot
// on every screen; and, asked by the window, where someone else's pointer
// and an agent's edit are on this page.
import { ipcRenderer } from "electron";

type Rect = { x: number; y: number; w: number; h: number };
type LocateRequest = {
  id: number;
  pointers: Array<{ key: string; path: string; rx: number; ry: number }>;
  touches: Array<{ key: string; texts: string[]; classes: string[] }>;
};

/** A short, stable path to an element: an id where there is one, else tags and positions. */
function pathOf(el: Element): string {
  const parts: string[] = [];
  let node: Element | null = el;
  while (node && node !== document.documentElement && parts.length < 12) {
    if (node.id && /^[A-Za-z][\w-]*$/.test(node.id)) {
      parts.unshift(`#${node.id}`);
      break;
    }
    const parent: Element | null = node.parentElement;
    if (!parent) break;
    const same = Array.from(parent.children).filter((c) => c.tagName === node!.tagName);
    const tag = node.tagName.toLowerCase();
    parts.unshift(same.length > 1 ? `${tag}:nth-of-type(${same.indexOf(node) + 1})` : tag);
    node = parent;
  }
  return parts.join(" > ");
}

function rectOf(el: Element): Rect {
  const r = el.getBoundingClientRect();
  return { x: r.left, y: r.top, w: r.width, h: r.height };
}

function visible(el: Element): boolean {
  const r = el.getBoundingClientRect();
  return r.width > 0 && r.height > 0;
}

let frame = 0;
let last: MouseEvent | null = null;
window.addEventListener(
  "mousemove",
  (event) => {
    last = event;
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      const e = last;
      if (!e) return;
      const el = document.elementFromPoint(e.clientX, e.clientY);
      if (!el) return;
      const r = el.getBoundingClientRect();
      ipcRenderer.sendToHost("pointer", {
        route: location.pathname,
        path: pathOf(el),
        rx: r.width ? (e.clientX - r.left) / r.width : 0,
        ry: r.height ? (e.clientY - r.top) / r.height : 0,
      });
    });
  },
  { passive: true },
);
document.addEventListener("mouseleave", () => ipcRenderer.sendToHost("pointer", null));

let scrollTimer = 0;
window.addEventListener(
  "scroll",
  () => {
    if (scrollTimer) return;
    scrollTimer = window.setTimeout(() => {
      scrollTimer = 0;
      ipcRenderer.sendToHost("moved");
    }, 30);
  },
  { passive: true, capture: true },
);
window.addEventListener("resize", () => ipcRenderer.sendToHost("moved"));

let route = "";
setInterval(() => {
  if (location.pathname !== route) {
    route = location.pathname;
    ipcRenderer.sendToHost("route", route);
  }
}, 250);

const normal = (text: string) => text.replace(/\s+/g, " ").trim().toLowerCase();

/** The smallest visible elements whose own text has `needle`. */
function byText(needle: string): Element[] {
  const want = normal(needle);
  if (want.length < 3) return [];
  const hits: Element[] = [];
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  let node: Node | null;
  while ((node = walker.nextNode()) && hits.length < 6) {
    const parent = node.parentElement;
    if (!parent || parent.closest("script,style,noscript")) continue;
    if (normal(node.textContent ?? "").includes(want) && visible(parent)) hits.push(parent);
  }
  // a phrase split across inline elements: the smallest block that has all of it
  if (!hits.length) {
    for (const el of Array.from(document.body.querySelectorAll("h1,h2,h3,h4,p,li,a,button,label,td,th,span,div"))) {
      if (el.children.length > 8 || !visible(el)) continue;
      if (normal(el.textContent ?? "").includes(want)) {
        hits.push(el);
        if (hits.length >= 3) break;
      }
    }
  }
  return hits;
}

function byClasses(classes: string[]): Element[] {
  if (!classes.length) return [];
  const escaped = classes.map((c) => `.${CSS.escape(c)}`);
  const attempts = [escaped.join(""), [...escaped].sort((a, b) => b.length - a.length).slice(0, 3).join("")];
  for (const selector of attempts) {
    try {
      const found = Array.from(document.querySelectorAll(selector)).filter(visible);
      if (found.length && found.length <= 12) return found.slice(0, 3);
    } catch {
      /* a class CSS cannot select */
    }
  }
  return [];
}

ipcRenderer.on("locate", (_event, request: LocateRequest) => {
  const pointers: Record<string, { x: number; y: number } | null> = {};
  for (const p of request.pointers) {
    let el: Element | null = null;
    try {
      el = p.path ? document.querySelector(p.path) : null;
    } catch {
      el = null;
    }
    if (!el) {
      pointers[p.key] = null;
      continue;
    }
    const r = el.getBoundingClientRect();
    pointers[p.key] = { x: r.left + p.rx * r.width, y: r.top + p.ry * r.height };
  }
  const touches: Record<string, Rect[]> = {};
  for (const t of request.touches) {
    const found = new Set<Element>();
    for (const text of t.texts) for (const el of byText(text)) found.add(el);
    if (found.size < 3) for (const el of byClasses(t.classes)) found.add(el);
    touches[t.key] = Array.from(found).slice(0, 4).map(rectOf);
  }
  ipcRenderer.sendToHost("located", { id: request.id, pointers, touches });
});
