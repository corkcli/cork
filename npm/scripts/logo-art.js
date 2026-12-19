#!/usr/bin/env node
// The install screen's logo, drawn from the logo itself: cork-logo.png (the
// yellow pin and wordmark on black) cropped to the yellow, downsampled to
// a few terminal rows and thresholded. Each character holds two pixels, one
// above the other (▀ ▄), so a row of text is two rows of the picture; a
// character with both is █, which the screen paints as a space on a yellow
// background (no gaps where a terminal spaces its lines).
//
//   node npm/scripts/logo-art.js            print the art
//   node npm/scripts/logo-art.js --write    and put it in cork.js, and in
//                                                the install script (Cork's
//                                                server, machines.rs) when
//                                                CORK_CLOUD names its checkout
//   --rows N (8)  --threshold T (0.5)  --stroke S (0.3)  --word-dy D (0.5)
//   --png FILE
//
// No dependencies: the PNG is read with Node's zlib.

"use strict";

const fs = require("node:fs");
const path = require("node:path");
const zlib = require("node:zlib");

const arg = (name, fallback) => {
  const i = process.argv.indexOf(name);
  return i > 0 && process.argv[i + 1] ? process.argv[i + 1] : fallback;
};
const ROWS = Number(arg("--rows", "8"));
const THRESHOLD = Number(arg("--threshold", "0.5"));
// how much of a pixel a stroke inside the pin's head must cover to be drawn
const STROKE = Number(arg("--stroke", "0.3"));
// the wordmark sampled this many pixels lower than the pin: at half a
// pixel its letters' tops and bottoms fall on pixel edges, so the c and the
// o come out round instead of notched
const WORD_DY = Number(arg("--word-dy", "0.5"));
const PNG = arg("--png", path.join(__dirname, "cork-logo.png"));
const REPO = path.join(__dirname, "..", "..");

/** An 8-bit RGB or RGBA PNG, unfiltered: { width, height, channels, data }. */
function readPng(file) {
  const bytes = fs.readFileSync(file);
  let width = 0, height = 0, depth = 0, type = 0;
  const idat = [];
  for (let at = 8; at < bytes.length; ) {
    const length = bytes.readUInt32BE(at);
    const kind = bytes.toString("ascii", at + 4, at + 8);
    const body = bytes.subarray(at + 8, at + 8 + length);
    if (kind === "IHDR") [width, height, depth, type] = [body.readUInt32BE(0), body.readUInt32BE(4), body[8], body[9]];
    if (kind === "IDAT") idat.push(body);
    at += 12 + length;
  }
  if (depth !== 8 || (type !== 2 && type !== 6)) throw new Error("the logo must be an 8-bit RGB or RGBA PNG");
  const channels = type === 6 ? 4 : 3;
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const stride = width * channels;
  const data = Buffer.alloc(height * stride);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    const line = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    for (let x = 0; x < stride; x++) {
      const a = x >= channels ? data[y * stride + x - channels] : 0;
      const b = y > 0 ? data[(y - 1) * stride + x] : 0;
      const c = x >= channels && y > 0 ? data[(y - 1) * stride + x - channels] : 0;
      const p = a + b - c;
      const paeth = Math.abs(p - a) <= Math.abs(p - b) && Math.abs(p - a) <= Math.abs(p - c) ? a : Math.abs(p - b) <= Math.abs(p - c) ? b : c;
      const predicted = [0, a, b, (a + b) >> 1, paeth][filter];
      data[y * stride + x] = (line[x] + predicted) & 0xff;
    }
  }
  return { width, height, channels, data };
}

/** How yellow each pixel is, 0 (the black ground) to 1: its red, which the
 * brand yellow (#FFC61A) has at full and the ground (#0A0A0A) nearly none. */
function yellowness(png) {
  const out = new Float32Array(png.width * png.height);
  for (let i = 0; i < out.length; i++) {
    const at = i * png.channels;
    const alpha = png.channels === 4 ? png.data[at + 3] / 255 : 1;
    out[i] = Math.max(0, (png.data[at] - 10) / 245) * alpha;
  }
  return out;
}

/** The art: rows of ' ', '▀', '▄' and '█', `rows` high, as wide as the
 * logo's proportions make it (a half-block pixel is about square).
 *
 * The wordmark is the share of each pixel's patch of the logo that is
 * yellow, thresholded. The pin is drawn the way the logo draws it, as an
 * outline with the ground showing through its head: its strokes are thinner
 * than a terminal pixel, so thresholding them gives noise. Its silhouette
 * (the outline with what it encloses) is thresholded instead, and the
 * pixels on that silhouette's edge are drawn; inside, a stroke of the logo
 * is drawn where it has room, a pixel clear of the outline. */
function art(file, rows, threshold, stroke, wordDy) {
  const png = readPng(file);
  const level = yellowness(png);
  const W = png.width;
  const yellow = (x, y) => level[y * W + x] > 0.5;
  let [x0, y0, x1, y1] = [png.width, png.height, 0, 0];
  for (let y = 0; y < png.height; y++) {
    for (let x = 0; x < W; x++) {
      if (yellow(x, y)) [x0, y0, x1, y1] = [Math.min(x0, x), Math.min(y0, y), Math.max(x1, x + 1), Math.max(y1, y + 1)];
    }
  }
  // the pin: from the left edge to the first column of ground before the "c"
  let pinEnd = x0;
  while (pinEnd < x1) {
    let any = false;
    for (let y = y0; y < y1 && !any; y++) any = yellow(pinEnd, y);
    if (!any) break;
    pinEnd++;
  }
  // its silhouette: everything but the ground reachable from outside it
  const pw = pinEnd - x0 + 2, ph = y1 - y0 + 2;
  const outside = new Uint8Array(pw * ph);
  const stack = [0];
  outside[0] = 1;
  while (stack.length) {
    const i = stack.pop();
    const [x, y] = [i % pw, Math.floor(i / pw)];
    for (const [nx, ny] of [[x + 1, y], [x - 1, y], [x, y + 1], [x, y - 1]]) {
      const j = ny * pw + nx;
      if (nx < 0 || ny < 0 || nx >= pw || ny >= ph || outside[j]) continue;
      const [sx, sy] = [x0 + nx - 1, y0 + ny - 1];
      if (sx >= x0 && sx < pinEnd && sy >= y0 && sy < y1 && yellow(sx, sy)) continue;
      outside[j] = 1;
      stack.push(j);
    }
  }
  const silhouette = (sx, sy) => !outside[(sy - y0 + 1) * pw + (sx - x0 + 1)];

  const tall = rows * 2;
  const scale = tall / (y1 - y0);
  const wide = Math.round((x1 - x0) * scale);
  const pinWide = Math.ceil((pinEnd - x0) * scale);
  // the share of a pixel's patch of the logo for which `test` holds
  const share = (px, py, test) => {
    const [sx0, sx1, sy0, sy1] = [x0 + px / scale, x0 + (px + 1) / scale, y0 + py / scale, y0 + (py + 1) / scale];
    let sum = 0, n = 0;
    for (let y = Math.floor(sy0); y < Math.min(Math.ceil(sy1), y1); y++) {
      for (let x = Math.floor(sx0); x < Math.min(Math.ceil(sx1), x1); x++) {
        sum += test(x, y);
        n++;
      }
    }
    return n ? sum / n : 0;
  };
  const pixels = Array.from({ length: tall }, () => new Array(wide).fill(false));
  const solid = Array.from({ length: tall }, (_, py) =>
    Array.from({ length: pinWide }, (_, px) => share(px, py, (x, y) => (x < pinEnd && silhouette(x, y) ? 1 : 0)) >= threshold));
  const inSolid = (px, py) => px >= 0 && py >= 0 && px < pinWide && py < tall && solid[py][px];
  for (let py = 0; py < tall; py++) {
    for (let px = 0; px < wide; px++) {
      if (px >= pinWide) {
        pixels[py][px] = share(px, py + wordDy, (x, y) => level[y * W + x]) >= threshold;
      } else if (solid[py][px]) {
        // the silhouette's edge
        pixels[py][px] = !inSolid(px + 1, py) || !inSolid(px - 1, py) || !inSolid(px, py + 1) || !inSolid(px, py - 1);
      }
    }
  }
  // the strokes inside, not touching the outline side by side or end on
  const outline = pixels.map((row) => row.slice());
  const touches = (px, py) => [[1, 0], [-1, 0], [0, 1], [0, -1]].some(([dx, dy]) => outline[py + dy]?.[px + dx]);
  for (let py = 0; py < tall; py++) {
    for (let px = 0; px < pinWide; px++) {
      if (solid[py][px] && !outline[py][px] && !touches(px, py)) {
        pixels[py][px] = share(px, py, (x, y) => level[y * W + x]) >= stroke;
      }
    }
  }
  const out = [];
  for (let row = 0; row < rows; row++) {
    let line = "";
    for (let x = 0; x < wide; x++) {
      const [top, bottom] = [pixels[row * 2][x], pixels[row * 2 + 1][x]];
      line += top && bottom ? "█" : top ? "▀" : bottom ? "▄" : " ";
    }
    out.push(line.trimEnd());
  }
  return out;
}

/** Replace what lies between two marker lines of a file: lines that are
 * the marker and nothing else, exactly one of each, so the same words in a
 * string or a test never count. */
function splice(file, start, end, body) {
  const lines = fs.readFileSync(file, "utf8").split("\n");
  const find = (marker) => {
    const at = lines.flatMap((line, i) => (line.trim() === marker ? [i] : []));
    if (at.length !== 1) throw new Error(`${file}: ${at.length} lines are "${marker}", not one`);
    return at[0];
  };
  const [a, b] = [find(start), find(end)];
  if (b < a) throw new Error(`${file}: "${end}" comes before "${start}"`);
  const kept = [...lines.slice(0, a + 1), ...body.replace(/\n$/, "").split("\n"), ...lines.slice(b)];
  fs.writeFileSync(file, kept.join("\n"));
}

const rows = art(PNG, ROWS, THRESHOLD, STROKE, WORD_DY);
console.log(rows.map((row) => `|${row}`).join("\n"));
console.log(`${rows.length} rows, ${Math.max(...rows.map((r) => r.length))} columns`);

if (process.argv.includes("--write")) {
  // cork.js: the rows as they are; it paints them
  splice(
    path.join(REPO, "npm", "bin", "cork.js"),
    "// art:start",
    "// art:end",
    rows.map((row) => `  ${JSON.stringify(row)},\n`).join(""),
  );
  // the install script: a printf per row, painted (full cells a space on
  // yellow, half cells yellow) or plain, inside a Rust format! string
  const Y = "\\033[38;2;255;198;26m", BG = "\\033[48;2;255;198;26m", R = "\\033[0m";
  const painted = (row) =>
    row.replace(/█+|[▀▄]+/g, (run) => (run[0] === "█" ? `${BG}${" ".repeat(run.length)}${R}` : `${Y}${run}${R}`));
  const printf = (list) => list.map((row) => `      printf '  ${row}\\n'\n`).join("");
  // the install script is served by Cork's server, which lives in its own
  // repo: written there when CORK_CLOUD names that checkout
  const cloud = process.env.CORK_CLOUD;
  if (cloud) {
    splice(
      path.join(cloud, "server", "cloud", "machines.rs"),
      "# art:start",
      "# art:end",
      `    if [ -n "$P" ]; then\n${printf(rows.map(painted))}    else\n${printf(rows)}    fi\n`,
    );
    console.log(`written to npm/bin/cork.js and ${path.join(cloud, "server", "cloud", "machines.rs")}`);
  } else {
    console.log("written to npm/bin/cork.js (set CORK_CLOUD to Cork's server checkout to update its install script too)");
  }
}
