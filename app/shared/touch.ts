// What an edit touches on screen. A page's DOM does not say which source
// file drew it, so the preview looks for what the edit names: the words a
// person would see (JSX text, string literals) and the classes it sets.
// Cheap, framework-free, and right often enough to put a cursor where the
// agent is working; the file's route says which page to look on.

import type { Touch } from "./types";

const TEXT_IN_JSX = />\s*([^<>{}\n][^<>{}]{2,80}?)\s*</g;
const QUOTED = /(["'`])((?:(?!\1)[^\\\n]|\\.){3,80})\1/g;
const CLASS_ATTR = /\b(?:className|class)\s*=\s*(?:\{\s*)?(["'`])([^"'`]{2,400})\1/g;
const CODE_LIKE = /^[\w$.-]+$|^[./@~]|[{}();=<>]|^\s*$|^(?:https?:|mailto:)|\.(?:tsx?|jsx?|css|json|svg|png)$/;

/** Whole words people read, not identifiers or paths. */
function readable(text: string): boolean {
  const t = text.trim();
  if (t.length < 3 || CODE_LIKE.test(t)) return false;
  return /[A-Za-z]{2,}/.test(t) && (/\s/.test(t) || /^[A-Z][a-z]+/.test(t));
}

/** "flex items-center gap-2": a class list, not words. */
function classList(text: string): boolean {
  const tokens = text.trim().split(/\s+/);
  return tokens.every((t) => /^[a-z0-9!:/[\]().%#-]+$/.test(t)) && tokens.some((t) => /[-:]/.test(t));
}

export function touchOf(file: string, newText: string, oldText = ""): Touch {
  const texts = new Set<string>();
  const classes = new Set<string>();
  for (const source of [newText, oldText]) {
    const classValues = new Set<string>();
    for (const match of source.matchAll(CLASS_ATTR)) {
      classValues.add(match[2]);
      for (const name of match[2].split(/\s+/)) if (name && /^[A-Za-z_-][\w:/\-[\].%]*$/.test(name)) classes.add(name);
    }
    for (const match of source.matchAll(TEXT_IN_JSX)) if (readable(match[1])) texts.add(match[1].trim());
    for (const match of source.matchAll(QUOTED)) {
      if (classValues.has(match[2]) || classList(match[2])) continue;
      if (readable(match[2])) texts.add(match[2].trim());
    }
  }
  return { file, texts: [...texts].slice(0, 12), classes: [...classes].slice(0, 24), route: routeOf(file), at: Date.now() };
}

/** The page a file draws, for the frameworks that route by file. */
export function routeOf(file: string): string | undefined {
  const f = file.replace(/\\/g, "/");
  const page = (dir: string) =>
    "/" +
    dir
      .split("/")
      .filter((part) => part && !/^\(.*\)$/.test(part) && !part.startsWith("@"))
      .join("/");
  let m = f.match(/(?:^|\/)(?:src\/)?app\/(.*?)\/?(?:page|layout)\.(?:tsx|jsx|ts|js|mdx)$/);
  if (m) return page(m[1]);
  m = f.match(/(?:^|\/)(?:src\/)?pages\/(.*?)(?:\/index)?\.(?:tsx|jsx|ts|js|mdx|vue|astro)$/);
  if (m && !m[1].startsWith("api") && !m[1].startsWith("_")) return page(m[1] === "index" ? "" : m[1]);
  m = f.match(/(?:^|\/)src\/routes\/(.*?)\/?\+page\.svelte$/);
  if (m) return page(m[1]);
  return undefined;
}

/** Whether the page on screen is the one a route names ([id] matches anything). */
export function routeMatches(route: string, pathname: string): boolean {
  const want = route.replace(/\/+$/, "").split("/");
  const have = pathname.replace(/\/+$/, "").split("/");
  if (want.length !== have.length) return false;
  return want.every((part, i) => /^\[.*\]$/.test(part) || part === have[i]);
}
