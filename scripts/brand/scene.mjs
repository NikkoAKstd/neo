// Le mot « neo » composé par la pluie du mode Matrix : les lettres, les signes, l'animation. Sert à la bannière du
// README (banner.mjs) et à l'accueil du site (site/.vitepress/theme/Rain.vue). Aucune dépendance, aucun hasard.

/** La boucle (s) et son nombre d'images. */
export const LOOP = 8.4;
export const FRAMES = 105;

// ---------------------------------------------------------------- lettrage
// Trois lettres, un seul geste : la même courbe (un coin de superellipse) fait l'épaule du n, le dos du E et le O.
// Le n est le signe de la marque : son jambage droit tombe en goutte.

export const CAP = 136; // hauteur des lettres
export const STEM = 28; // fûts verticaux : deux colonnes de pluie
const BAR = 24; // traverses, plus minces que les fûts pour paraître égales
const OVER = 2; // le O déborde un peu des lignes, sinon il paraît plus petit
const SOFT = 2.5; // les angles vifs sont adoucis comme les LED du signe

/** Un contour fermé : des sommets [x, y, rx, ry] à angles droits, arrondis en superellipse (`k` : tension). */
function outline(points, k = 0.7) {
  const n = points.length;
  let d = "";
  points.forEach(([x, y, rx = SOFT, ry = rx], i) => {
    const [px, py] = points[(i + n - 1) % n];
    const [qx, qy] = points[(i + 1) % n];
    // Un côté est horizontal, l'autre vertical : rx vaut sur le premier, ry sur le second.
    const a = [x + Math.sign(px - x) * rx, y + Math.sign(py - y) * ry];
    const b = [x + Math.sign(qx - x) * rx, y + Math.sign(qy - y) * ry];
    const pull = (p) => [p[0] + (x - p[0]) * k, p[1] + (y - p[1]) * k];
    d += `${i ? "L" : "M"}${a}C${pull(a)} ${pull(b)} ${b}`;
  });
  return `${d}Z`;
}

/** Le n : un fût à empattement vif, une épaule ronde, un jambage droit. */
function letterN(x, w) {
  const r = 60;
  const right = x + w;
  return outline([
    [x, 0], [right, 0, r, 66], [right, CAP], [right - STEM, CAP],
    [right - STEM, BAR, r - STEM + 5, 66 - BAR], [x + STEM, BAR], [x + STEM, CAP], [x, CAP],
  ]);
}

/** Le E : le dos arrondi, la barre du milieu un peu au-dessus du centre, plus mince et plus courte ; le bas dépasse. */
function letterE(x, w) {
  const r = 40;
  const ri = [r - STEM + 7, 44 - BAR];
  const mid = 55;
  return outline([
    [x, 0, r, 44], [x + w - 2, 0], [x + w - 2, BAR], [x + STEM, BAR, ...ri],
    [x + STEM, mid], [x + w - 13, mid], [x + w - 13, mid + BAR - 2], [x + STEM, mid + BAR - 2],
    [x + STEM, CAP - BAR, ...ri], [x + w, CAP - BAR], [x + w, CAP], [x, CAP, r, 44],
  ]);
}

/** Le O : une superellipse, ses flancs un rien plus gras que les fûts (une courbe paraît toujours plus maigre). */
function letterO(x, w) {
  const s = STEM + 1;
  const [t, b] = [-OVER, CAP + OVER];
  const ry = 68;
  const [i0, i1] = [x + s, x + w - s];
  const ix = (i1 - i0) / 2;
  const iy = ry - BAR - 1;
  return (
    outline([[x, t, w / 2, ry], [x + w, t, w / 2, ry], [x + w, b, w / 2, ry], [x, b, w / 2, ry]], 0.72) +
    outline([[i0, t + BAR + 1, ix, iy], [i1, t + BAR + 1, ix, iy], [i1, b - BAR - 1, ix, iy], [i0, b - BAR - 1, ix, iy]], 0.72)
  );
}

// Approches réglées à l'œil : le E, ouvert à droite, demande moins de blanc avant le O que le n avant le E.
const N_W = 126;
export const WORD = { path: letterN(0, N_W) + letterE(157, 98) + letterO(283, 136), w: 419, y: 48, leg: N_W - STEM };

// ---------------------------------------------------------------- scène
// Exécutée dans une page : `banner.mjs` l'y envoie sous forme de texte, elle ne se sert donc que de ses arguments.
// `frame` : les coins ronds et le filet de la bannière ; le site la dessine à fond perdu.

export function scene({ W, H, SCALE, LOOP, FRAMES, CAP, STEM, WORD, frame = true }) {
  const C = { ink: [12, 17, 14], edge: "#24332a", green: [61, 220, 132], head: [214, 255, 230], shade: [20, 62, 39] };
  // La pluie du mode Matrix (RAIN, web/src/lib/fanOut.ts) : son fil, son éclat, la tête d'une colonne.
  const [FAR, MID, CREST] = [[31, 92, 58], [61, 190, 118], [184, 238, 204]];
  const clamp = (v) => (v < 0 ? 0 : v > 1 ? 1 : v);
  const mod = (a, n) => ((a % n) + n) % n;
  const mix = (a, b, k) => a.map((v, i) => v + (b[i] - v) * k);
  const css = (c) => `rgb(${c.map(Math.round)})`;
  // Peu de paliers : une case ne change d'éclat que quelques fois, le GIF reste léger et la palette aussi.
  const step = (v, n) => Math.round(v * n) / n;
  const rnd = (i, k) => {
    let x = Math.imul((i | 0) ^ 0x9e3779b9, 0x85ebca6b) ^ Math.imul(k + 1, 0xc2b2ae35);
    x = Math.imul(x ^ (x >>> 13), 0x27d4eb2f);
    return ((x ^ (x >>> 15)) >>> 0) / 4294967296;
  };

  // L'alphabet inventé de la WebUI (GLYPHS, web/src/lib/fanOut.ts) : 48 signes de 5 × 7 points.
  const [GW, GH] = [5, 7];
  const GLYPHS = Array.from({ length: 48 }, (_, g) => {
    const on = new Set();
    const bar = (x, y, dx, dy, n) => {
      for (let i = 0; i < n; i++) if (x + dx * i < GW && y + dy * i < GH && x + dx * i >= 0) on.add((y + dy * i) * GW + x + dx * i);
    };
    bar(0, Math.floor(rnd(g, 1) * 3), 1, 0, 3 + Math.floor(rnd(g, 2) * 3));
    bar(Math.floor(rnd(g, 3) * GW), 0, 0, 1, 4 + Math.floor(rnd(g, 4) * 4));
    if (rnd(g, 5) > 0.35) bar(Math.floor(rnd(g, 6) * 2), 3 + Math.floor(rnd(g, 7) * 4), 1, 0, 3 + Math.floor(rnd(g, 8) * 2));
    if (rnd(g, 9) > 0.5) bar(GW - 1, 2 + Math.floor(rnd(g, 10) * 2), -1, 1, 4);
    if (rnd(g, 11) > 0.6) bar(Math.floor(rnd(g, 12) * GW), 4, 0, 1, 3);
    return [...on].map((i) => [i % GW, Math.floor(i / GW)]);
  });
  const glyph = (c, n, x, y, px, led) => {
    for (const [gx, gy] of GLYPHS[mod(n, 48)]) c.fillRect(x + gx * px, y + gy * px, led, led);
  };
  /** Le signe d'une case : il change `n` fois par boucle, chaque case à son heure, et retrouve le premier à la fin. */
  const signAt = (id, t, n) => Math.floor(rnd(id, 26) * 48) + 5 * mod(Math.floor((t / LOOP) * n + rnd(id, 27)), n);

  // Tout est posé sur la grille des pixels réels : des points nets, sans bavure à compresser.
  const NEAR = { px: 4, led: 3, cw: 28, ch: 34, x: (WORD.x * SCALE) % 28 - 28, y: (WORD.y * SCALE) % 34 - 34 };
  const DEEP = { px: 3, led: 2, cw: 21, ch: 27, x: -9, y: -13 };
  const cv = Object.assign(document.createElement("canvas"), { width: W * SCALE, height: H * SCALE });
  const c = cv.getContext("2d", { willReadFrequently: true });
  const layer = Object.assign(document.createElement("canvas"), { width: cv.width, height: cv.height });
  const l = layer.getContext("2d", { willReadFrequently: true });
  const letters = new Path2D();
  letters.addPath(new Path2D(WORD.path), new DOMMatrix([SCALE, 0, 0, SCALE, WORD.x * SCALE, WORD.y * SCALE]));
  const box = { x0: WORD.x * SCALE, x1: (WORD.x + WORD.w) * SCALE, y0: WORD.y * SCALE, y1: (WORD.y + CAP) * SCALE };

  const STILL = (LOOP / FRAMES) * 3; // le plan lointain, à peine visible, n'avance qu'une image sur trois

  /** La pluie de fond : elle s'efface autour du mot, pour qu'il se lise. */
  function ambient(g, near, t) {
    const cols = Math.ceil(cv.width / g.cw) + 2;
    const rows = Math.ceil(cv.height / g.ch) + 2;
    for (let i = 0; i < cols; i++) {
      const id = i * 2 + (near ? 1 : 0);
      if (rnd(id, 20) > 0.86) continue;
      const tail = 6 + rnd(id, 21) * 6;
      const laps = near ? 1 + Math.floor(rnd(id, 23) * 2) : 1; // un nombre entier de tours par boucle
      const lap = (rows + tail) * (laps > 1 ? 1 : 1.05 + rnd(id, 22) * 0.35);
      const at = mod((t / LOOP) * laps * lap + rnd(id, 24) * lap, lap);
      for (let r = 0; r < rows; r++) {
        const x = g.x + i * g.cw;
        const y = g.y + r * g.ch;
        const far = Math.hypot(Math.max(box.x0 - x - g.cw, 0, x - box.x1), Math.max(box.y0 - y - g.ch, 0, y - box.y1) * 1.5);
        const seen = 0.3 + 0.7 * clamp(far / 170);
        const behind = at - r;
        const on = behind > 0 && behind < tail ? (1 - behind / tail) ** 1.05 : 0;
        const rest = near && rnd(id * 31 + r, 25) > 0.7 ? 0.12 : 0;
        const lit = step(Math.max(on, rest) * seen * (near ? 1 : 0.5), near ? 6 : 8);
        if (!lit) continue;
        const crest = step(clamp(1 - Math.abs(behind - 0.7) / 0.7) * seen, 3);
        c.fillStyle = css(mix(C.ink, mix(mix(FAR, MID, step(on, 3)), CREST, crest), clamp(lit * 1.2)));
        glyph(c, signAt(id * 31 + r, t, 2), x, y, g.px, g.led);
      }
    }
  }

  // Le rideau : dans chaque colonne du mot, une première tête défait la lettre en signes, une seconde la recompose.
  const SPEED = 9.5; // cases par seconde
  const first = Math.round((box.x0 - NEAR.x) / NEAR.cw);
  const span = Math.round((box.x1 - box.x0) / NEAR.cw);
  const top = Math.round((box.y0 - NEAR.y) / NEAR.ch);
  const start = (i, from, k) => from + (0.95 * (i - first)) / span + rnd(i, k) * 0.55;
  const undo = (i, r) => start(i, 2.2, 41) + r / SPEED;
  const redo = (i, r) => start(i, 3.7, 42) + r / SPEED;
  /** La lumière qu'une tête laisse derrière elle, `rows` cases plus haut. */
  const trail = (behind, tail) => (behind > 0 && behind < tail ? 1 - behind / tail : 0);

  function curtain(t) {
    for (let i = first - 1; i <= first + span; i++)
      for (let r = 0; r < Math.ceil(cv.height / NEAR.ch) + 1; r++) {
        const a = (t - undo(i, r)) * SPEED;
        const b = (t - redo(i, r)) * SPEED;
        const on = step(Math.max(trail(a, 7), trail(b, 7)), 6);
        if (!on) continue;
        const [x, y] = [NEAR.x + i * NEAR.cw, NEAR.y + r * NEAR.ch];
        const head = (a > 0 && a < 1.2) || (b > 0 && b < 1.2);
        c.fillStyle = css(C.ink);
        c.fillRect(x, y, NEAR.cw, NEAR.ch);
        c.fillStyle = css(head ? CREST : mix(C.ink, mix(FAR, MID, on), clamp(0.15 + on)));
        glyph(c, signAt(i * 77 + r, t, 4), x + 4, y + 3, NEAR.px, NEAR.led);
      }
  }

  /** La couleur pleine d'une case du mot, ou `null` quand elle n'est plus que signes. */
  function solid(i, r, t) {
    if (t < undo(i, r)) return C.green;
    const since = t - redo(i, r);
    return since < 0 ? null : mix(C.head, C.green, step(clamp(since / 0.55), 5));
  }

  function word(t) {
    l.globalCompositeOperation = "source-over";
    l.clearRect(0, 0, cv.width, cv.height);
    for (let i = first; i < first + span; i++)
      for (let r = top - 1; r <= top + 8; r++) {
        const [x, y] = [NEAR.x + i * NEAR.cw, NEAR.y + r * NEAR.ch];
        const full = solid(i, r, t);
        l.fillStyle = css(full ?? C.shade);
        l.fillRect(x, y, NEAR.cw, NEAR.ch);
        if (full) continue;
        const a = trail((t - undo(i, r)) * SPEED, 9);
        l.fillStyle = css(mix(C.shade, mix(C.green, C.head, step(clamp(a * 2 - 1), 3)), 0.8 + 0.2 * step(a, 2)));
        glyph(l, signAt(i * 77 + r, t, 6), x + 4, y + 3, NEAR.px, NEAR.led);
      }
    l.globalCompositeOperation = "destination-in";
    l.fill(letters, "evenodd");
    c.drawImage(layer, 0, 0);
  }

  /** La goutte : la tête de colonne qui s'est arrêtée sous le jambage. Le rideau l'emporte, puis en laisse une autre. */
  function drop(t) {
    const i = first + Math.round((WORD.leg * SCALE) / NEAR.cw);
    const cell = (y, r, color) => {
      const away = t - undo(i, r);
      const back = t - redo(i, r);
      const k = away < 0 ? 1 : step(back < 0 ? clamp(1 - away / 0.3) : clamp(back / 0.3), 4);
      if (!k) return;
      c.fillStyle = css(C.ink);
      c.fillRect((WORD.x + WORD.leg) * SCALE, y * SCALE, STEM * SCALE, 23 * SCALE);
      c.fillStyle = css(k < 1 ? mix(C.ink, C.green, k * 0.8) : color); // elle s'éteint par le vert, comme une traîne
      c.beginPath();
      c.roundRect((WORD.x + WORD.leg) * SCALE, y * SCALE, STEM * SCALE, 21 * SCALE, 4 * SCALE);
      c.fill();
    };
    const base = WORD.y + CAP;
    cell(base + 6, top + 8, mix(C.ink, C.green, 0.45));
    cell(base + 33, top + 10, C.head);
  }

  return function draw(t) {
    c.clearRect(0, 0, cv.width, cv.height);
    c.save();
    c.beginPath();
    c.roundRect(0, 0, cv.width, cv.height, frame ? 18 * SCALE : 0);
    c.clip();
    c.fillStyle = css(C.ink);
    c.fillRect(0, 0, cv.width, cv.height);
    ambient(DEEP, false, Math.floor(t / STILL) * STILL);
    ambient(NEAR, true, t);
    curtain(t);
    word(t);
    drop(t);
    c.restore();
    if (!frame) return cv;
    c.strokeStyle = C.edge;
    c.lineWidth = SCALE;
    c.beginPath();
    c.roundRect(SCALE / 2, SCALE / 2, cv.width - SCALE, cv.height - SCALE, 17.5 * SCALE);
    c.stroke();
    return cv;
  };
}
