import { tr } from "@/lib/i18n";
import { effortRank } from "./models";
// L'animation de la barre d'effort : six scènes au choix, chacune avec ses trois couleurs modifiables, mémorisées
// dans le navigateur. Plus l'effort est élevé, plus la scène défile vite et se remplit ; la
// lumière, elle, reste douce. Le dessin est pur :
// tout vient des arguments, une même position redonne la même image.

export type FxStyle = "particles" | "chevrons" | "ridges" | "pixels" | "neurons" | "synthwave";
/** Trois teintes `#rrggbb`, de la plus sombre de la scène à la plus lumineuse. */
export type FxColors = [string, string, string];

// Des teintes moyennes, sans blanc pur : elles tiennent sur le fond sombre comme sur le clair, sans éblouir.
export const FX_STYLES: Array<{ id: FxStyle; label: string; colors: FxColors }> = [
  { id: "pixels", label: tr("Pixels"), colors: ["#2c6046", "#3db070", "#b2e8c6"] },
  { id: "particles", label: tr("Particules"), colors: ["#5a6796", "#6c9bd2", "#dfa656"] },
  { id: "chevrons", label: tr("Chevrons"), colors: ["#4f6b90", "#4c9ea3", "#dda24c"] },
  { id: "ridges", label: tr("Montagnes"), colors: ["#7f74ad", "#4a7898", "#dc9470"] },
  { id: "neurons", label: tr("Neurones"), colors: ["#5c6cab", "#a07cbd", "#78c6d6"] },
  { id: "synthwave", label: tr("Synthwave"), colors: ["#6b54a0", "#b9628f", "#dcab6a"] },
];
const DEFAULT: FxStyle = "pixels";
const KEY = "neo.effortFx";
const COLORS_KEY = "neo.effortFx.colors";
export const FX_EVENT = "neo:effort-fx";

export type FxPref = { style: FxStyle; custom: Partial<Record<FxStyle, FxColors>> };

const isStyle = (v: unknown): v is FxStyle => FX_STYLES.some((s) => s.id === v);
const isColors = (v: unknown): v is FxColors => Array.isArray(v) && v.length === 3 && v.every((c) => typeof c === "string" && /^#[0-9a-f]{6}$/i.test(c));

/** Ce qui est mémorisé, sans ce qui n'est pas valable (un style retiré redevient celui d'origine). */
export function normalizeFx(style: unknown, colors: unknown): FxPref {
  const custom: FxPref["custom"] = {};
  for (const [k, v] of Object.entries((colors ?? {}) as Record<string, unknown>)) if (isStyle(k) && isColors(v)) custom[k] = v;
  return { style: isStyle(style) ? style : DEFAULT, custom };
}
export const DEFAULT_FX: FxPref = { style: DEFAULT, custom: {} };

// Stockage indisponible : le choix vaut au moins pour cet onglet.
let unsaved: FxPref | null = null;
export function currentFx(): FxPref {
  if (unsaved) return unsaved;
  try {
    return normalizeFx(localStorage.getItem(KEY), JSON.parse(localStorage.getItem(COLORS_KEY) ?? "{}"));
  } catch {
    return DEFAULT_FX;
  }
}
export function applyFx(p: FxPref): void {
  try {
    localStorage.setItem(KEY, p.style);
    localStorage.setItem(COLORS_KEY, JSON.stringify(p.custom));
    unsaved = null;
  } catch {
    unsaved = p;
  }
  window.dispatchEvent(new Event(FX_EVENT));
}
export const originalColors = (s: FxStyle): FxColors => (FX_STYLES.find((x) => x.id === s) ?? FX_STYLES[0]!).colors;
export const fxColors = (p: FxPref, s: FxStyle = p.style): FxColors => p.custom[s] ?? originalColors(s);

/**
 * Vitesse de la scène pour chaque rang, de « aucun » à « maximal » (1 = une unité de mouvement par seconde). Les deux
 * derniers rangs filent franchement : c'est là que le modèle réfléchit le plus.
 */
const SPEED = [0, 0.18, 0.34, 0.6, 1, 2.2, 4];
export const fxSpeed = (level: string): number => SPEED[effortRank(level)] ?? 0;

type Rgb = [number, number, number];
const rgb = (hex: string): Rgb => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as Rgb;
const mix = (a: Rgb, b: Rgb, k: number): Rgb => [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k];
const css = (c: Rgb, a = 1): string => `rgba(${c[0] | 0},${c[1] | 0},${c[2] | 0},${a})`;
const clamp = (v: number): number => (v < 0 ? 0 : v > 1 ? 1 : v);
const mod = (a: number, n: number): number => ((a % n) + n) % n;

/** Un nombre stable entre 0 et 1 pour (i, k). */
const rnd = (i: number, k: number): number => {
  let n = Math.imul(i | 0, 374761393) + Math.imul(k | 0, 668265263);
  n = Math.imul(n ^ (n >>> 13), 1274126177);
  return ((n ^ (n >>> 16)) >>> 0) / 4294967296;
};
/** Bruit continu, entre 0 et 1. */
const noise = (x: number, y: number): number => {
  const xi = Math.floor(x);
  const yi = Math.floor(y);
  const fx = x - xi;
  const fy = y - yi;
  const u = fx * fx * (3 - 2 * fx);
  const v = fy * fy * (3 - 2 * fy);
  const a = rnd(xi, yi) * (1 - u) + rnd(xi + 1, yi) * u;
  const b = rnd(xi, yi + 1) * (1 - u) + rnd(xi + 1, yi + 1) * u;
  return a * (1 - v) + b * v;
};

/** Une scène à dessiner : `w` × `h`, dont seuls les `fill` premiers pixels se voient ; `base` : le fond du thème. */
type Scene = { c: CanvasRenderingContext2D; w: number; h: number; fill: number; t: number; power: number; base: Rgb; k: [Rgb, Rgb, Rgb] };

const dot = (c: CanvasRenderingContext2D, x: number, y: number, r: number): void => {
  c.beginPath();
  c.arc(x, y, r, 0, Math.PI * 2);
  c.fill();
};
const line = (c: CanvasRenderingContext2D, ...p: number[]): void => {
  c.beginPath();
  c.moveTo(p[0]!, p[1]!);
  for (let i = 2; i < p.length; i += 2) c.lineTo(p[i]!, p[i + 1]!);
  c.stroke();
};

/** Des grains sur quatre plans : au loin petits, pâles et lents ; tout près, gros, rapides et suivis d'une traînée. */
function particles({ c, w, h, t, power, base, k }: Scene): void {
  const span = w + 80;
  for (let l = 0; l < 4; l++) {
    const d = l / 3;
    const n = Math.round((w / 100) * (11 - l * 3) * (0.5 + power * 0.9));
    const move = t * 60 * (0.18 + d * d * 1.5);
    for (let i = 0; i < n; i++) {
      const id = i * 4 + l;
      const x = mod(rnd(id, 1) * span + move * (0.9 + rnd(id, 5) * 0.2), span) - 20;
      const y = 5 + rnd(id, 2) * (h - 10) + Math.sin(t * 0.5 + id) * d * 1.5;
      const r = 0.7 + d * 1.5 + rnd(id, 3) * 0.4;
      const color = mix(base, l === 3 ? k[2] : l === 2 ? k[1] : k[0], 0.55 + d * 0.4);
      const tail = d * (4 + power * 46);
      if (tail > 1) {
        c.fillStyle = css(color, 0.28);
        c.beginPath();
        c.moveTo(x - tail, y);
        c.lineTo(x, y - r);
        c.lineTo(x, y + r);
        c.fill();
      }
      c.fillStyle = css(color);
      dot(c, x, y, r);
    }
  }
}

/** Trois plans de chevrons, du semis lointain au grand chevron de premier plan suivi de ses échos. */
function chevrons({ c, w, h, t, power, base, k }: Scene): void {
  c.lineJoin = "round";
  const row = (gap: number, size: number, y: number, speed: number, width: number, color: Rgb, seen: number, shift = 0) => {
    c.lineWidth = width;
    c.strokeStyle = css(color, seen);
    for (let x = mod(t * 60 * speed + shift, gap) - gap; x < w + gap; x += gap) line(c, x - size / 2, y - size, x + size / 2, y, x - size / 2, y + size);
  };
  for (let r = 0; r < 3; r++) row(17, h * 0.07, (h * (r + 0.5)) / 3, 0.25, 1.2, mix(base, k[0], 0.6), 0.75, r * 6);
  row(46, h * 0.2, h / 2, 0.7, 2.4, mix(base, k[1], 0.85), 0.55 + power * 0.35);
  const echoes = Math.round(power * 4);
  for (let e = echoes; e >= 0; e--) row(118, h * 0.33, h / 2, 1.5, 4.5 - e * 0.6, mix(base, k[2], 0.92), 0.95 * 0.45 ** e, -e * 9);
}

/** Un paysage qui défile : l'astre immobile, des crêtes de plus en plus proches, une forêt au premier plan. */
function ridges({ c, w, h, t, power, base, k }: Scene): void {
  const sky = c.createLinearGradient(0, 0, 0, h);
  sky.addColorStop(0, css(mix(base, k[0], 0.12)));
  sky.addColorStop(1, css(mix(base, k[2], 0.34)));
  c.fillStyle = sky;
  c.fillRect(0, 0, w, h);
  const sun = Math.min(w * 0.12, h * 0.6);
  c.fillStyle = css(k[2], 0.16);
  dot(c, sun, h * 0.36, h * 0.27);
  c.fillStyle = css(mix(base, k[2], 0.85));
  dot(c, sun, h * 0.36, h * 0.18);
  // Le vent : des traits fins, plus nombreux avec l'effort.
  c.lineWidth = 1;
  for (let i = 0; i < Math.round((w / 100) * power * 5); i++) {
    const len = 14 + 26 * power;
    const x = w + len - mod(rnd(i, 1) * (w + 90) + t * 60 * (1.6 + rnd(i, 3)), w + 90);
    const y = h * (0.08 + rnd(i, 2) * 0.5);
    c.strokeStyle = css(k[0], 0.35);
    line(c, x, y, x + len, y);
  }
  for (let l = 0; l < 4; l++) {
    const d = l / 3;
    const move = t * 60 * (0.1 + d * d * 1.25);
    const scale = 0.032 - d * 0.008;
    c.fillStyle = css(l < 2 ? mix(base, k[0], 0.4 + l * 0.22) : mix(base, k[1], l === 2 ? 0.42 : 0.72));
    c.beginPath();
    c.moveTo(0, h);
    const top = (x: number) => h * (0.4 + d * 0.32) + (0.5 - noise(x * scale + l * 31, l) * 0.75 - noise(x * scale * 2.7, l + 9) * 0.25) * h * (0.62 - d * 0.3);
    for (let x = 0; x <= w + 2; x += 2) c.lineTo(x, top(x + move));
    c.lineTo(w, h);
    c.fill();
    if (l < 3) continue;
    for (let i = Math.floor(move / 9); i * 9 < move + w + 9; i++) {
      if (rnd(i, 71) < 0.3) continue;
      const x = i * 9 + rnd(i, 72) * 5;
      const y = top(x) + 2;
      const size = h * (0.1 + rnd(i, 73) * 0.14);
      c.beginPath();
      c.moveTo(x - move - size * 0.32, y);
      c.lineTo(x - move, y - size);
      c.lineTo(x - move + size * 0.32, y);
      c.fill();
    }
  }
}

/**
 * Un panneau de LED : les diodes éteintes restent visibles, le motif saute de l'une à l'autre en fondu. Au fond,
 * des barres d'égaliseur défilent lentement ; devant, des traits lumineux filent, sur deux vitesses.
 */
function pixels({ c, w, h, t, power, base, k }: Scene): void {
  const pitch = 5;
  const rows = Math.floor(h / pitch);
  const cols = Math.ceil(w / pitch);
  const top = (h - rows * pitch + pitch) / 2;
  const off = mix(base, k[0], 0.16);
  // Allumage (0 à 1) de la barre qui passe en colonne `n`, `up` rangées au-dessus du bas.
  const bar = (n: number, up: number): number => {
    if (mod(n, 3) === 2) return 0;
    return clamp(1 + noise(Math.floor(n / 3) * 0.55, t * 0.45) * rows * (0.35 + power * 0.6) - up - 1);
  };
  const slide = (t * 60 * 0.3) / pitch;
  const lap = 30;
  const tail = 3 + power * 11;
  for (let q = 0; q < cols; q++) {
    const n = Math.floor(q - slide);
    const part = q - slide - n;
    for (let r = 0; r < rows; r++) {
      const up = rows - 1 - r;
      const back = bar(n, up) * (1 - part) + bar(n + 1, up) * part;
      let color = mix(off, mix(k[0], k[1], up / rows), back * 0.6);
      if (rnd(r, 41) < 0.3 + power * 0.55) {
        const near = rnd(r, 42) > 0.55;
        const behind = mod(rnd(r, 43) * lap + (t * 60 * (near ? 1.5 : 0.8)) / pitch - q, lap);
        const lit = behind < tail ? (1 - behind / tail) ** 1.4 : clamp(behind - lap + 1);
        color = mix(color, near ? k[2] : k[1], lit * 0.95);
      }
      c.fillStyle = css(color);
      dot(c, (q + 0.5) * pitch, top + r * pitch, 1.8);
    }
  }
}

/**
 * Un cerveau en signes, sans anatomie : des cellules rondes à noyau clair, chacune étirée en un filament effilé
 * vers la suivante, sur trois plans. L'influx y court en petit éclair, laisse le filament allumé derrière lui et
 * réveille la cellule qui le reçoit.
 */
function neurons({ c, w, h, t, power, base, k }: Scene): void {
  c.lineJoin = "round";
  c.lineCap = "round";
  for (let l = 0; l < 3; l++) {
    const gap = [46, 66, 104][l]!;
    const rows = [3, 3, 2][l]!;
    const flesh = [0.2, 0.46, 0.92][l]!;
    const body = [1.4, 2.5, 4.6][l]!;
    const move = t * 60 * [0.12, 0.35, 0.8][l]!;
    const key = (i: number, r: number) => (i * 4 + r) * 3 + l;
    const at = (i: number, r: number): [number, number] => [
      (i + (r % 2) * 0.5) * gap + move + (rnd(key(i, r), 51) - 0.5) * gap * 0.4,
      (h * (r + 0.5)) / rows + (rnd(key(i, r), 52) - 0.5) * (h / rows) * 0.55,
    ];
    const first = Math.floor(-move / gap) - 2;
    const last = first + Math.ceil(w / gap) + 4;
    // Chaque cellule envoie un filament principal, parfois un second plus fin, en pointe vers la suivante.
    const target = (i: number, r: number, n: number) => (n ? mod(r + 1, rows) : Math.floor(rnd(key(i, r), 53) * rows));
    // L'influx met 60 % du cycle à courir, puis la cellule se repose.
    const pulse = (i: number, r: number) => {
      if (!l || rnd(key(i, r), 54) > 0.3 + power * 0.6) return -1;
      const p = mod(t * (0.26 + rnd(key(i, r), 55) * 0.14) + rnd(key(i, r), 56), 1) / 0.6;
      return p < 1.25 ? p : -1;
    };
    const sparks: Array<() => void> = [];
    for (let i = first; i <= last; i++)
      for (let r = 0; r < rows; r++) {
        const id = key(i, r);
        const [x1, y1] = at(i, r);
        for (let n = 0; n < (rnd(id, 57) > 0.55 ? 2 : 1); n++) {
          const [x2, y2] = at(i + 1, target(i, r, n));
          const bow = (rnd(id, 58 + n) - 0.5) * h * 0.55;
          const reach = (x2 - x1) * 0.5;
          const on = (q: number): [number, number] => {
            const o = 1 - q;
            const a = 3 * o * o * q;
            const b = 3 * o * q * q;
            return [o ** 3 * x1 + a * (x1 + reach) + b * (x2 - reach) + q ** 3 * x2, o ** 3 * y1 + a * (y1 + bow) + b * (y2 + bow) + q ** 3 * y2];
          };
          // Un filament effilé : épais à la cellule, fin à l'arrivée.
          const thick = body * (n ? 0.24 : 0.42 + rnd(id, 63) * 0.3);
          const upper: number[] = [];
          const lower: number[] = [];
          for (let m = 0; m <= 14; m++) {
            const [x, y] = on(m / 14);
            const half = Math.max(0.3, thick * (1 - m / 14) ** 1.5 + 0.35 * (0.5 + l * 0.25));
            upper.push(x, y - half);
            lower.unshift(x, y + half);
          }
          c.fillStyle = css(mix(base, k[rnd(id, 60 + n) > 0.62 ? 1 : 0], flesh * (n ? 0.5 : 0.6 + 0.4 * rnd(id, 62))));
          c.beginPath();
          c.moveTo(upper[0]!, upper[1]!);
          for (const side of [upper, lower]) for (let m = 0; m < side.length; m += 2) c.lineTo(side[m]!, side[m + 1]!);
          c.fill();
          const p = n ? -1 : pulse(i, r);
          if (p < 0) continue;
          sparks.push(() => {
            const near = l === 2;
            const head = Math.min(1, p);
            const from = Math.max(0, p - 0.45 - power * 0.2);
            const seen = near ? 1 : 0.6;
            // La traîne : le filament reste allumé derrière l'influx, de plus en plus faible.
            const parts = 7;
            for (let m = 0; m < parts; m++) {
              const a = from + ((head - from) * m) / parts;
              const b = from + ((head - from) * (m + 1)) / parts;
              c.strokeStyle = css(k[2], 0.6 * seen * ((m + 1) / parts) ** 1.6 * clamp((1.25 - p) * 5));
              c.lineWidth = (near ? 2.2 : 1.3) * (0.5 + (0.5 * m) / parts);
              line(c, ...on(a), ...on((a + b) / 2), ...on(b));
            }
            if (p >= 1) return;
            // L'arc : quelques angles inégaux, ancrés au filament, qui s'ouvrent en avançant ; parfois une fourche.
            const teeth = near ? 13 : 8;
            const swing = (near ? 5.5 : 3) * (0.65 + power * 0.55);
            const joint = (m: number): [number, number] => {
              const [x, y] = on(clamp((m + (rnd(id + m, 67) - 0.5) * 0.7) / teeth));
              return [x, y + (m % 2 ? 1 : -1) * swing * (0.15 + rnd(id + m, 64) * 0.95)];
            };
            const tail = Math.max(0, p - 0.3 - power * 0.15);
            const pts: number[] = [...on(tail)];
            for (let m = Math.ceil(tail * teeth + 0.4); m < p * teeth - 0.4; m++) pts.push(...joint(m));
            const [hx, hy] = on(p);
            pts.push(hx, hy);
            const show = clamp(Math.min(p, 1 - p) * 7) * seen;
            c.strokeStyle = css(k[2], 0.95 * show);
            c.lineWidth = near ? 1.5 : 0.9;
            line(c, ...pts);
            const fork = Math.floor(p * teeth - 0.4);
            if (power > 0.3 && fork > 0 && rnd(id + fork, 68) > 0.45) {
              const [fx, fy] = joint(fork);
              const up = fy < h / 2 ? 1 : -1;
              c.strokeStyle = css(k[2], 0.6 * show);
              c.lineWidth = near ? 1 : 0.7;
              line(c, fx, fy, fx + swing * 0.9, fy + up * swing * 1.1, fx + swing * 2.1, fy + up * swing * 1.3);
            }
            c.fillStyle = css(k[2], show);
            dot(c, hx, hy, near ? 1.9 : 1.2);
          });
        }
      }
    for (const spark of sparks) spark();
    for (let i = first; i <= last; i++)
      for (let r = 0; r < rows; r++) {
        const id = key(i, r);
        const [x, y] = at(i, r);
        const size = body * (0.8 + rnd(id, 65) * 0.45);
        let lit = 0;
        for (let from = 0; from < rows; from++) {
          const got = target(i - 1, from, 0) === r ? pulse(i - 1, from) : -1;
          if (got >= 1) lit = Math.max(lit, 1 - (got - 1) / 0.25);
        }
        const own = pulse(i, r);
        if (own >= 0) lit = Math.max(lit, Math.exp(-own * 6));
        c.fillStyle = css(mix(mix(base, k[rnd(id, 66) > 0.5 ? 1 : 0], flesh), k[2], lit * 0.75));
        dot(c, x, y, size);
        if (!l) continue;
        // Le noyau, clair comme le fond ; l'influx le remplit.
        c.fillStyle = css(mix(base, k[2], lit));
        dot(c, x, y, size * 0.42);
        if (lit < 0.05) continue;
        // À l'arrivée, de petits traits partent de la cellule et s'effacent.
        c.strokeStyle = css(k[2], lit * (l === 2 ? 0.8 : 0.5));
        c.lineWidth = l === 2 ? 1.3 : 0.9;
        for (let a = 0; a < 5; a++) {
          const dir = rnd(id, 69) * 6.28 + a * 1.257;
          const from = size * (1.35 + (1 - lit) * 0.8);
          const to = from + size * (0.35 + rnd(id + a, 70) * 0.5);
          line(c, x + Math.cos(dir) * from, y + Math.sin(dir) * from, x + Math.cos(dir) * to, y + Math.sin(dir) * to);
        }
      }
  }
}

/** Les palmes d'un côté, en part de la hauteur : la pointe, puis le point qui la courbe. */
const FRONDS = [
  [0.17, -0.3, 0.03, -0.24],
  [0.4, -0.16, 0.2, -0.3],
  [0.48, 0.1, 0.32, -0.2],
  [0.33, 0.3, 0.3, -0.06],
] as const;

/** Un palmier en ombre : tronc courbé, palmes retombantes. `x`, `y` : son pied. */
function palm(c: CanvasRenderingContext2D, x: number, y: number, size: number, lean: number): void {
  const tx = x + lean * size;
  const ty = y - size;
  c.lineWidth = Math.max(1.2, size * 0.06);
  c.beginPath();
  c.moveTo(x, y);
  c.quadraticCurveTo(x + lean * size * 0.2, y - size * 0.55, tx, ty);
  c.stroke();
  for (const [ex, ey, mx, my] of FRONDS)
    for (const side of [-1, 1]) {
      c.beginPath();
      c.moveTo(tx, ty);
      c.quadraticCurveTo(tx + side * mx * size, ty + my * size, tx + side * ex * size, ty + ey * size);
      c.quadraticCurveTo(tx + side * mx * size * 0.9, ty + (my + 0.13) * size, tx, ty + size * 0.03);
      c.fill();
    }
}

/**
 * Une route de bord de mer au couchant, vue de côté : le soleil ne bouge pas, les montagnes à facettes glissent
 * lentement, la grille suit en perspective et les palmiers passent au premier plan.
 */
function synthwave({ c, w, h, fill, t, power, base, k }: Scene): void {
  const hz = h * 0.68;
  const cx = fill / 2;
  const move = t * 60 * 1.3;
  const sky = c.createLinearGradient(0, 0, 0, hz);
  sky.addColorStop(0, css(mix(base, k[0], 0.16)));
  sky.addColorStop(0.6, css(mix(base, k[0], 0.42)));
  sky.addColorStop(1, css(mix(base, k[1], 0.5)));
  c.fillStyle = sky;
  c.fillRect(0, 0, w, hz);
  for (let i = 0; i < w / 14; i++) {
    c.fillStyle = css(k[2], 0.25 + 0.35 * rnd(i, 3));
    dot(c, mod(rnd(i, 1) * w - move * 0.02, w), rnd(i, 2) * hz * 0.55, 0.6);
  }
  // Le soleil : un disque presque levé, coupé de bandes régulières qui s'épaississent.
  const r = Math.min(h * 0.38, fill * 0.36);
  const cy = hz - r * 0.72;
  c.save();
  c.beginPath();
  c.rect(0, 0, w, hz);
  c.clip();
  c.fillStyle = css(k[2], 0.1);
  dot(c, cx, cy, r * 1.35);
  c.beginPath();
  for (let y = cy - r, gap = 0; y < hz; ) {
    const thick = gap === 0 ? r * 0.82 : Math.max(1.2, r * (0.21 - gap * 0.025));
    c.rect(cx - r, y, r * 2, thick);
    gap++;
    y += thick + r * (0.035 + gap * 0.018);
  }
  c.clip();
  const sun = c.createLinearGradient(0, cy - r, 0, hz);
  sun.addColorStop(0, css(mix(base, k[2], 0.95)));
  sun.addColorStop(1, css(mix(base, k[1], 0.95)));
  c.fillStyle = sun;
  dot(c, cx, cy, r);
  c.restore();
  // Deux chaînes de montagnes : une face éclairée, une face à l'ombre.
  for (let l = 0; l < 2; l++) {
    const gap = l ? 34 : 46;
    const shift = move * (l ? 0.2 : 0.08);
    for (let i = Math.floor(shift / gap) - 1; i * gap < shift + w + gap; i++) {
      const x = i * gap - shift + rnd(i, 80 + l) * gap * 0.4;
      const top = hz - h * (l ? 0.07 + rnd(i, 82) * 0.1 : 0.12 + rnd(i, 81) * 0.13);
      const half = gap * (0.7 + rnd(i, 84 + l) * 0.25);
      for (const side of [-1, 1]) {
        c.fillStyle = css(mix(base, side < 0 ? k[0] : mix(k[0], k[1], 0.45), 0.5 + l * 0.22));
        c.beginPath();
        c.moveTo(x, top);
        c.lineTo(x + side * half, hz);
        c.lineTo(x + side * half * 0.12, hz);
        c.lineTo(x - half * 0.08, top + (hz - top) * 0.5);
        c.fill();
      }
    }
  }
  // Le sol : la grille s'efface vers l'horizon, là où ses lignes se serreraient.
  const ground = h - hz;
  c.fillStyle = css(mix(base, k[0], 0.24));
  c.fillRect(0, hz, w, ground);
  const fade = c.createLinearGradient(0, hz, 0, h);
  fade.addColorStop(0, css(k[1], 0.12));
  fade.addColorStop(1, css(k[1], 0.75));
  c.strokeStyle = fade;
  c.lineWidth = 1;
  const reach = Math.max(cx, w - cx) * 5 + 60;
  for (let i = Math.floor((move - reach) / 52); i * 52 < move + reach; i++) {
    const x = i * 52 - move;
    line(c, cx + x * 0.2, hz, cx + x, h);
  }
  for (let i = 1; i < 4; i++) line(c, 0, hz + ground * (i / 4) ** 1.6, w, hz + ground * (i / 4) ** 1.6);
  c.strokeStyle = css(mix(base, k[2], 0.75), 0.8);
  line(c, 0, hz, w, hz);
  // Des feux filent sur la route, plus nombreux et plus longs avec l'effort.
  const n = Math.round((w / 100) * power * 3);
  for (let i = 0; i < n; i++) {
    const len = 8 + 34 * power;
    const x = w + 10 - mod(rnd(i, 90) * (w + 80) + move * (1.25 + rnd(i, 91) * 0.4), w + 80);
    const y = hz + ground * (0.35 + rnd(i, 92) * 0.55);
    c.fillStyle = css(k[2], 0.4);
    c.beginPath();
    c.moveTo(x + len, y);
    c.lineTo(x, y - 1.1);
    c.lineTo(x, y + 1.1);
    c.fill();
    c.fillStyle = css(k[2], 0.9);
    dot(c, x, y, 1.2);
  }
  const shade = css(mix(k[0], [14, 9, 26], 0.8));
  c.fillStyle = shade;
  c.strokeStyle = shade;
  for (let i = Math.floor(move / 84) - 1; i * 84 < move + w + 84; i++) {
    if (rnd(i, 95) < 0.2) continue;
    palm(c, i * 84 - move + rnd(i, 96) * 46, h + 1, h * (0.6 + rnd(i, 97) * 0.16), (rnd(i, 98) - 0.5) * 0.4);
  }
}

const DRAW: Record<FxStyle, (s: Scene) => void> = { particles, chevrons, ridges, pixels, neurons, synthwave };

/**
 * Dessine une image de la scène sur `w` × `h`, dont `fill` pixels seront visibles. `t` : position dans le
 * mouvement ; `power` : effort de 0 à 1 ; `ground` : la couleur de fond du thème.
 */
export function drawFx(c: CanvasRenderingContext2D, style: FxStyle, w: number, h: number, fill: number, t: number, power: number, colors: FxColors, ground: [number, number, number]): void {
  if (fill <= 0 || h <= 0 || power <= 0) return;
  const k = colors.map(rgb) as Scene["k"];
  const base = mix(ground, k[0], 0.1);
  c.lineCap = "round";
  c.fillStyle = css(base);
  c.fillRect(0, 0, w, h);
  DRAW[style]({ c, w, h, fill, t, power, base, k });
}
