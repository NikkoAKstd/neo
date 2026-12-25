// La bannière du README : le mot « neo » composé par la pluie du mode Matrix, en GIF et en image fixe.
//
//   NODE_PATH=$(npm root -g) node scripts/brand/banner.mjs     écrit docs/brand/banner.gif, banner-mobile.gif et banner.png
//
// Tout est dessiné par scene.mjs : les lettres et les signes de la pluie. Aucune police, aucun hasard au
// lancement : deux exécutions avec le même Chromium donnent les mêmes octets. Dépendance : playwright (celui de
// scripts/screenshots, ou l'installation globale).
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { CAP, FRAMES, LOOP, scene, STEM, WORD } from "./scene.mjs";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "../..");

/**
 * Tailles affichées (px CSS) ; les images sont produites au double, pour les écrans denses. Même mot, deux cadres :
 * sur un téléphone, le grand rétrécirait jusqu'à rendre les signes illisibles. `x` : où commence le mot, centré.
 */
const FORMATS = [
  { gif: "banner.gif", png: "banner.png", W: 800, H: 260, x: 190 },
  { gif: "banner-mobile.gif", W: 480, H: 256, x: 30 },
];
const SCALE = 2;
/** Délai entre deux images (centièmes de seconde, l'unité du GIF). */
const DELAY = Math.round((LOOP * 100) / FRAMES);
const COLORS = 32;

// ---------------------------------------------------------------- GIF
// Écrit à la main plutôt que par ffmpeg : avec des coins transparents, celui-ci renonce à ne coder que ce qui change.

/** Les couleurs les plus présentes d'abord (les aplats sont exacts), puis les plus éloignées de celles déjà prises. */
function palette(frames, size) {
  const count = new Map();
  for (const f of frames) for (const p of f) if (p >>> 24 > 127) count.set(p & 0xffffff, (count.get(p & 0xffffff) ?? 0) + 1);
  const all = [...count].sort((a, b) => b[1] - a[1] || a[0] - b[0]);
  const pal = all.slice(0, size >> 1).map(([p]) => p);
  const gap = new Map(all.map(([p]) => [p, Infinity]));
  const near = (q) => gap.forEach((d, p) => gap.set(p, Math.min(d, dist(p, q))));
  pal.forEach(near);
  while (pal.length < size && pal.length < all.length) {
    let best = 0;
    let score = -1;
    for (const [p, n] of all) {
      const s = gap.get(p) * Math.sqrt(n);
      if (s > score) [best, score] = [p, s];
    }
    pal.push(best);
    near(best);
  }
  const index = new Map(all.map(([p]) => [p, pal.reduce((b, q, i) => (dist(p, q) < dist(p, pal[b]) ? i : b), 0)]));
  return { pal, index };
}
const dist = (a, b) => 2 * ((a & 255) - (b & 255)) ** 2 + 4 * ((a >> 8 & 255) - (b >> 8 & 255)) ** 2 + 3 * ((a >> 16) - (b >> 16)) ** 2;

/** Compression LZW du format GIF, en blocs de 255 octets. */
function lzw(px, bits) {
  const out = [];
  const [clear, end] = [1 << bits, (1 << bits) + 1];
  let [acc, held, width, next, dict] = [0, 0, bits + 1, end + 1, new Map()];
  const emit = (code) => {
    acc |= code << held;
    for (held += width; held >= 8; held -= 8, acc >>>= 8) out.push(acc & 255);
  };
  emit(clear);
  let cur = px[0];
  for (let i = 1; i < px.length; i++) {
    const key = cur * 256 + px[i];
    const seen = dict.get(key);
    if (seen !== undefined) { cur = seen; continue; }
    emit(cur);
    if (next < 4096) {
      dict.set(key, next);
      if (next++ === 1 << width) width++;
    } else {
      emit(clear);
      [width, next, dict] = [bits + 1, end + 1, new Map()];
    }
    cur = px[i];
  }
  emit(cur);
  emit(end);
  if (held) out.push(acc & 255);
  const blocks = [Buffer.from([bits])];
  for (let i = 0; i < out.length; i += 255) blocks.push(Buffer.from([Math.min(255, out.length - i)]), Buffer.from(out.slice(i, i + 255)));
  return Buffer.concat([...blocks, Buffer.from([0])]);
}

/** Des images RVBA (un entier par pixel) à un GIF en boucle : chaque image ne code que le rectangle qui a changé. */
function gif(frames, w, h, delay) {
  const { pal, index } = palette(frames, COLORS - 1);
  const bits = Math.log2(COLORS);
  const none = COLORS - 1; // l'indice transparent : les coins, et ce qui n'a pas changé
  const u16 = (n) => [n & 255, n >> 8];
  const table = Array.from({ length: COLORS }, (_, i) => [pal[i] & 255, pal[i] >> 8 & 255, pal[i] >> 16 & 255]).flat();
  const parts = [Buffer.from("GIF89a"), Buffer.from([...u16(w), ...u16(h), 0xf0 | (bits - 1), none, 0, ...table])];
  parts.push(Buffer.from([0x21, 0xff, 11]), Buffer.from("NETSCAPE2.0"), Buffer.from([3, 1, 0, 0, 0]));
  let prev = new Uint8Array(w * h).fill(none);
  for (const f of frames) {
    const now = Uint8Array.from(f, (p) => (p >>> 24 > 127 ? index.get(p & 0xffffff) : none));
    let [x0, y0, x1, y1] = [w, h, 0, 0];
    for (let i = 0; i < now.length; i++)
      if (now[i] !== prev[i]) {
        const [x, y] = [i % w, Math.floor(i / w)];
        [x0, y0, x1, y1] = [Math.min(x0, x), Math.min(y0, y), Math.max(x1, x), Math.max(y1, y)];
      }
    if (x1 < x0) [x0, y0, x1, y1] = [0, 0, 0, 0];
    const cut = new Uint8Array((x1 - x0 + 1) * (y1 - y0 + 1));
    let o = 0;
    for (let y = y0; y <= y1; y++) for (let i = y * w + x0; i <= y * w + x1; i++) cut[o++] = now[i] === prev[i] ? none : now[i];
    parts.push(Buffer.from([0x21, 0xf9, 4, 0b101, ...u16(delay), none, 0, 0x2c, ...u16(x0), ...u16(y0), ...u16(x1 - x0 + 1), ...u16(y1 - y0 + 1), 0]));
    parts.push(lzw(cut, bits));
    prev = now;
  }
  return Buffer.concat([...parts, Buffer.from([0x3b])]);
}

// ---------------------------------------------------------------- production

function playwright() {
  const require = createRequire(join(ROOT, "scripts/screenshots/"));
  return require("playwright"); // suit aussi NODE_PATH
}
const browser = await playwright().chromium.launch();
const page = await browser.newPage();
for (const { gif: file, png, W, H, x } of FORMATS) {
  await page.evaluate(`globalThis.draw = (${scene})(${JSON.stringify({ W, H, SCALE, LOOP, FRAMES, CAP, STEM, WORD: { ...WORD, x } })})`);
  if (png) {
    const still = await page.evaluate(() => draw(0).toDataURL("image/png").split(",")[1]);
    writeFileSync(join(ROOT, "docs/brand", png), Buffer.from(still, "base64"));
  }

  const frames = [];
  for (let i = 0; i < FRAMES; i++) {
    const raw = await page.evaluate((t) => {
      const cv = draw(t);
      const d = cv.getContext("2d").getImageData(0, 0, cv.width, cv.height).data;
      let s = "";
      for (let k = 0; k < d.length; k += 32768) s += String.fromCharCode(...d.subarray(k, k + 32768));
      return btoa(s);
    }, (i * DELAY) / 100);
    const b = Buffer.from(raw, "base64");
    frames.push(new Uint32Array(b.buffer.slice(b.byteOffset, b.byteOffset + b.length)));
  }

  const bytes = gif(frames, W * SCALE, H * SCALE, DELAY);
  writeFileSync(join(ROOT, "docs/brand", file), bytes);
  console.log(`${file} : ${frames.length} images de ${W * SCALE} × ${H * SCALE}, ${(bytes.length / 1e6).toFixed(2)} Mo`);
}
await browser.close();
