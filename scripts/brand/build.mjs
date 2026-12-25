// L'identité de neo, d'un seul tenant : logos (docs/brand/), signe, icônes et mascotte (web/public/).
// Tout est dessiné ici en cellules carrées, comme les LED de la pluie : on change le dessin dans ce fichier, jamais dans
// les SVG ni les PNG produits.
//
//   node scripts/brand/build.mjs            écrit tout (les PNG demandent playwright : dépendance de scripts/screenshots)
//   node scripts/brand/build.mjs --check    échoue si un SVG du dépôt ne correspond plus à ce script
//
// Le terminal reprend le même signe et le même mot en pixels : `MARK` et `LOGO` (crates/cli/src/ui.rs), `MARK` et `WORD`
// (web/src/lib/theme.ts).
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "../..");
const CHECK = process.argv.includes("--check");

/** Les couleurs de la marque. `head` : le signe de tête d'une colonne, le plus lumineux. */
export const C = { ink: "#0c110e", edge: "#24332a", green: "#3ddc84", head: "#d6ffe6", deep: "#1f8a50", paper: "#0f7a43", deep2: "#063f22", red: "#f86b5b", off: "#1a2820" };

/** Un « n » dont le jambage droit tombe : `#` allumé, `:` à moitié, `o` la tête de colonne. */
const N = ["#.##.", "##..#", "#...#", "#...#", "#...#", "....:", "....o"];
const E = [".###.", "#...#", "#####", "#....", ".####"];
const O = [".###.", "#...#", "#...#", "#...#", ".###."];

/** Une grille de signes en cellules : `pitch` d'une cellule à l'autre, `size` le côté dessiné. */
function cells(rows, x0, y0, pitch, size, color) {
  const r = +(size * 0.18).toFixed(2);
  let s = "";
  rows.forEach((row, y) =>
    [...row].forEach((ch, x) => {
      const c = color(ch);
      if (c) s += `<rect x="${+(x0 + x * pitch).toFixed(2)}" y="${+(y0 + y * pitch).toFixed(2)}" width="${size}" height="${size}" rx="${r}" ${c}/>`;
    }),
  );
  return s;
}
const paint = (on, head) => (ch) => ({ "#": `fill="${on}"`, ":": `fill="${on}" fill-opacity=".45"`, o: `fill="${head}"` })[ch];
const svg = (w, h, body) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${w} ${h}">${body}</svg>\n`;

/** Le signe seul, sur 120 × 120 (sans fond : lisible sur clair et sombre). */
const mark = (on, head) => svg(120, 120, cells(N, 21, 4.5, 16, 14, paint(on, head)));
/** La tuile : le signe sur l'encre, pour les icônes d'application. `pad` : la marge des icônes « maskable ». */
const tile = (rx, pad = 0) => {
  const p = (112 - pad * 2) / 7 / 1.14;
  const w = p * 4 + p * 0.92;
  return svg(120, 120, `<rect width="120" height="120" rx="${rx}" fill="${C.ink}"/>${rx ? `<rect x="1" y="1" width="118" height="118" rx="${rx - 1}" fill="none" stroke="${C.edge}" stroke-width="2"/>` : ""}${cells(N, (120 - w) / 2, 60 - p * 3.46, +p.toFixed(2), +(p * 0.92).toFixed(2), paint(C.green, C.head))}`);
};
/** Le mot « neo » : le n est le signe, sa goutte passe sous la ligne. */
function word(x, y, p, on, head) {
  const s = +(p * 0.88).toFixed(2);
  return cells(N, x, y, p, s, paint(on, head)) + cells(E, x + p * 6.2, y, p, s, paint(on, head)) + cells(O, x + p * 12.4, y, p, s, paint(on, head));
}
const logo = (on, head) => svg(284, 116, word(4, 4, 16, on, head));

// ---------------------------------------------------------------- mascotte
// Un petit écran : son visage est un panneau de LED de 11 × 9, ses états sont des images de ce panneau.
const FACES = {
  // . éteint, # allumé, o tête, r rouge, : à moitié
  idle: ["...........", "...........", "..##...##..", "..##...##..", "...........", "...........", "...#...#...", "....###....", "..........."],
  success: ["...........", "..........o", ".........#.", "........#..", ".o.....#...", "..#...#....", "...#.#.....", "....#......", "..........."],
  error: ["...........", ".r.r...r.r.", "..r.....r..", ".r.r...r.r.", "...........", "...........", "....rrr....", "...r...r...", "..........."],
  waiting: ["...........", "...........", "..##...##..", "..##...##..", "...........", "...........", "...........", "...:.#.o...", "..........."],
  sleeping: ["...........", "...........", "...........", "...........", ".:::...:::.", "...........", "...........", "....:::....", "..........."],
  tired: ["...........", "...........", ".:::...:::.", "..#.....#..", "...........", "...........", "....###....", "...:...:...", "..........."],
};
const COLS = 11;
const ROWS = 9;
const P = 19; // pas des LED
const FX = 150 - (COLS * P) / 2 + 1;
const FY = 120 - (ROWS * P) / 2 + 1;
const led = (x, y, fill, extra = "") => `<rect x="${FX + x * P}" y="${FY + y * P}" width="16.5" height="16.5" rx="3" fill="${fill}"${extra}/>`;

/** Une colonne de pluie : une traînée qui descend, tête claire ; la durée et le départ dépendent de la colonne. */
function rain(fast) {
  let s = "";
  for (let x = 0; x < COLS; x++) {
    const d = (fast ? 0.8 : 1.6) + ((x * 7) % 5) * (fast ? 0.1 : 0.22);
    const from = -(((x * 5) % 11) / 11) * d;
    for (let y = 0; y < ROWS; y++) {
      s += led(x, y, C.green, ` class="r" style="animation-duration:${d.toFixed(2)}s;animation-delay:${(from + (y / (ROWS + 4)) * d).toFixed(2)}s"`);
    }
  }
  return s;
}
const CSS = {
  // À l'arrivée, une averse d'une seconde, puis le visage se forme.
  idle: `${RAINCSS()}.in{animation:i 1.5s linear forwards}@keyframes i{0%,60%{opacity:1}100%{opacity:0}}.face{animation:o 1.5s linear}@keyframes o{0%,55%{opacity:0}100%{opacity:1}}` + ".eye{animation:b 5.2s infinite}@keyframes b{0%,94%,100%{transform:none}97%{transform:scaleY(.15)}}.eye{transform-box:fill-box;transform-origin:50% 100%}.body{animation:f 4.4s ease-in-out infinite}@keyframes f{50%{transform:translateY(-4px)}}",
  thinking: RAINCSS(),
  working: RAINCSS(),
  success: ".body{animation:p .5s cubic-bezier(.22,1,.36,1) 1}@keyframes p{0%{transform:translateY(5px)}}",
  error: ".body{animation:s .32s linear 1}@keyframes s{25%{transform:translateX(-5px)}75%{transform:translateX(5px)}}",
  waiting: ".d{animation:d 1.35s infinite}.d1{animation-delay:.2s}.d2{animation-delay:.4s}@keyframes d{0%,100%{opacity:.25}50%{opacity:1}}",
  sleeping: ".face{animation:z 4.8s ease-in-out infinite}@keyframes z{50%{opacity:.45}}",
  tired: ".body{animation:t 6s ease-in-out infinite}@keyframes t{50%{transform:rotate(-1.6deg)}}.body{transform-origin:150px 200px}",
};
function RAINCSS() {
  // Sans animation, l'image fixe montre une averse figée (opacités en dur), jamais un écran vide.
  return ".r{opacity:.08;animation-name:r;animation-timing-function:linear;animation-iteration-count:infinite}@keyframes r{0%{opacity:.08}4%{opacity:1;fill:#d6ffe6}12%{opacity:.95;fill:#3ddc84}55%{opacity:.08}100%{opacity:.08}}";
}
function mascot(state) {
  const wet = state === "thinking" || state === "working";
  let grid = "";
  for (let y = 0; y < ROWS; y++) for (let x = 0; x < COLS; x++) grid += led(x, y, C.off);
  let face;
  if (wet) face = rain(state === "working");
  else {
    let dots = 0;
    const eyes = state === "idle" ? 4 : -1;
    const put = (y) =>
      [...FACES[state][y]]
        .map((ch, x) => {
          const col = { "#": C.green, ":": C.green, o: C.head, r: C.red }[ch];
          if (!col) return "";
          const dim = ch === ":" ? ' opacity=".5"' : "";
          const dot = state === "waiting" && y === 7 ? ` class="d d${dots++}"` : "";
          return led(x, y, dot ? C.green : col, dot || dim);
        })
        .join("");
    const rows = [...Array(ROWS).keys()];
    face = `<g class="eye">${rows.filter((y) => y < eyes).map(put).join("")}</g>${rows.filter((y) => y >= eyes).map(put).join("")}`;
  }
  const body = `<g class="body"><rect x="28" y="18" width="244" height="204" rx="30" fill="${C.ink}" stroke="${state === "error" ? "#6b2f29" : "#2f4a3a"}" stroke-width="4"/>${grid}${state === "idle" ? `<g class="in">${rain(true)}</g>` : ""}<g class="face">${face}</g></g>`;
  return svg(300, 240, `<style>${CSS[state]}@media (prefers-reduced-motion:reduce){*{animation:none!important}${state === "idle" ? ".in{display:none}" : wet ? ".r:nth-child(5n+2){opacity:.9}.r:nth-child(7n+3){opacity:.4}" : ""}}</style>${body}`);
}

const files = {
  "docs/brand/logo.svg": logo("#22a45d", "#1b8a4d"), // lisible sur le blanc et sur le noir de GitHub
  "docs/brand/logo-dark.svg": logo(C.green, C.head),
  "docs/brand/logo-light.svg": logo(C.paper, C.deep2),
  "docs/brand/signe-dark.svg": mark(C.green, C.head),
  "docs/brand/signe-light.svg": mark(C.paper, C.deep2),
  "docs/brand/icone.svg": tile(28),
  "web/public/icon.svg": tile(28),
  "web/public/mark.svg": tile(28),
};
for (const s of ["idle", "thinking", "working", "success", "error", "waiting", "sleeping", "tired"]) files[`web/public/mascot/${s}.svg`] = mascot(s);

let stale = 0;
for (const [f, text] of Object.entries(files)) {
  const p = join(ROOT, f);
  if (CHECK) {
    let have = "";
    try { have = readFileSync(p, "utf8"); } catch { /* absent */ }
    if (have !== text) { stale++; console.error(`${f} : à régénérer (node scripts/brand/build.mjs)`); }
  } else {
    mkdirSync(dirname(p), { recursive: true });
    writeFileSync(p, text);
  }
}
if (CHECK) process.exit(stale ? 1 : 0);

const PNG = [
  ["web/public/icon-192.png", 192, tile(28)],
  ["web/public/icon-512.png", 512, tile(28)],
  ["web/public/icon-maskable-512.png", 512, tile(0, 20)],
  ["web/public/apple-touch-icon.png", 180, tile(0, 10)],
];
const { chromium } = createRequire(join(ROOT, "scripts/screenshots/"))("playwright");
const b = await chromium.launch();
for (const [f, size, src] of PNG) {
  const page = await b.newPage({ viewport: { width: size, height: size } });
  await page.setContent(`<style>*{margin:0}svg{display:block;width:${size}px;height:${size}px}</style>${src}`);
  await page.screenshot({ path: join(ROOT, f), omitBackground: true });
  await page.close();
}
await b.close();
console.log(`${Object.keys(files).length} SVG, ${PNG.length} PNG`);
