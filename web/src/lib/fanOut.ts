// La dispersion en sous-agents (outil `fan_out`) : son nom, l'état d'une exécution tel que le serveur l'envoie, et la
// pluie de glyphes qui l'illustre. Fonctions pures (testées dans fanOut.test.ts).

/**
 * Le nom affiché. Pour le changer : cette ligne et `NAME` dans crates/core/src/fan_out.rs (un test vérifie qu'elles
 * disent la même chose). Tout le reste (libellés, commande `/…`, mot-clé) en découle ; les identifiants restent `fan_out`.
 */
export const FAN_NAME = "Matrix";

const fold = (s: string): string => s.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase();

/** La commande, sans le « / ». */
export const FAN_COMMAND = fold(FAN_NAME);

/** Le message demande-t-il le mode (« mode Matrix », « matrix mode ») ? Même règle que le serveur. */
export function mentionsFan(text: string): boolean {
  const words = fold(text).split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  return words.some((w, i) => (w === "mode" && words[i + 1] === FAN_COMMAND) || (w === FAN_COMMAND && words[i + 1] === "mode"));
}

export type FanStatus = "queued" | "running" | "completed" | "failed" | "error" | "timeout" | "interrupted" | "skipped";
export type FanAgent = { label: string; status: FanStatus; subagent_id: string | null; seconds: number; tool_count: number; last_tool: string | null; tokens: number; why: string | null };
export type FanRun = {
  run_id: string;
  title: string;
  status: "running" | "paused" | "completed" | "stopped" | "failed";
  seconds: number;
  phases: { name: string; agents: FanAgent[] }[];
  input_tokens: number;
  output_tokens: number;
  notes: string[];
};

/** L'exécution reçue, ou `null` si ce n'en est pas une. */
export function readRun(p: unknown): FanRun | null {
  const r = p as Partial<FanRun> | null;
  if (!r || typeof r.run_id !== "string" || !Array.isArray(r.phases)) return null;
  return r as FanRun;
}

export const fanActive = (r: FanRun): boolean => r.status === "running" || r.status === "paused";

/** Combien d'agents en tout, au travail, réussis, manqués. */
export function fanCounts(r: FanRun): { total: number; running: number; done: number; missed: number } {
  const all = r.phases.flatMap((p) => p.agents);
  const n = (f: (s: FanStatus) => boolean) => all.filter((a) => f(a.status)).length;
  return {
    total: all.length,
    running: n((s) => s === "running"),
    done: n((s) => s === "completed"),
    missed: n((s) => s !== "running" && s !== "queued" && s !== "completed"),
  };
}

// ---- La pluie

type Rgb = [number, number, number];
/** Le fil de la pluie, son éclat, la tête de chaque colonne : des verts doux, aucun blanc. */
const RAIN: Record<"dark" | "light", [Rgb, Rgb, Rgb]> = {
  dark: [[31, 92, 58], [61, 190, 118], [184, 238, 204]],
  light: [[150, 200, 172], [44, 146, 92], [11, 94, 52]],
};

const mix = (a: Rgb, b: Rgb, k: number): Rgb => [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k];
const css = (c: Rgb, a = 1): string => `rgba(${c[0] | 0},${c[1] | 0},${c[2] | 0},${a})`;
const clamp = (v: number): number => (v < 0 ? 0 : v > 1 ? 1 : v);
const mod = (a: number, n: number): number => ((a % n) + n) % n;
const rnd = (i: number, k: number): number => {
  let x = Math.imul((i | 0) ^ 0x9e3779b9, 0x85ebca6b) ^ Math.imul(k + 1, 0xc2b2ae35);
  x = Math.imul(x ^ (x >>> 13), 0x27d4eb2f);
  return ((x ^ (x >>> 15)) >>> 0) / 4294967296;
};

/** Points d'un glyphe, sur une grille de 5 × 7. */
const COLS = 5;
const ROWS = 7;

/** Un alphabet inventé : quelques traits droits par signe, toujours les mêmes pour un même numéro. */
const GLYPHS: ReadonlyArray<ReadonlyArray<readonly [number, number]>> = Array.from({ length: 48 }, (_, g) => {
  const on = new Set<number>();
  const bar = (x: number, y: number, dx: number, dy: number, n: number) => {
    for (let i = 0; i < n; i++) if (x + dx * i < COLS && y + dy * i < ROWS && x + dx * i >= 0) on.add((y + dy * i) * COLS + x + dx * i);
  };
  bar(0, Math.floor(rnd(g, 1) * 3), 1, 0, 3 + Math.floor(rnd(g, 2) * 3));
  bar(Math.floor(rnd(g, 3) * COLS), 0, 0, 1, 4 + Math.floor(rnd(g, 4) * 4));
  if (rnd(g, 5) > 0.35) bar(Math.floor(rnd(g, 6) * 2), 3 + Math.floor(rnd(g, 7) * 4), 1, 0, 3 + Math.floor(rnd(g, 8) * 2));
  if (rnd(g, 9) > 0.5) bar(COLS - 1, 2 + Math.floor(rnd(g, 10) * 2), -1, 1, 4);
  if (rnd(g, 11) > 0.6) bar(Math.floor(rnd(g, 12) * COLS), 4, 0, 1, 3);
  return [...on].map((i) => [i % COLS, Math.floor(i / COLS)] as const);
});

/** Un glyphe en pixels ; `px` : le pas de sa grille. */
export function drawGlyph(c: CanvasRenderingContext2D, n: number, x: number, y: number, px: number): void {
  const led = px * 0.84;
  for (const [gx, gy] of GLYPHS[mod(n, GLYPHS.length)]!) c.fillRect(x + gx * px, y + gy * px, led, led);
}

export type Rain = {
  w: number;
  h: number;
  /** Temps de la scène, en secondes. */
  t: number;
  /** 0 : presque rien, quelques glyphes éteints ; 1 : il pleut. */
  power: number;
  dark: boolean;
  /** Ce qui se voit en chaque point (0..1) ; absent : tout. */
  mask?: (x: number, y: number) => number;
};

/**
 * La pluie, sur deux plans qui glissent aussi de côté à des vitesses différentes. Une colonne s'allume par la tête et
 * s'éteint par la queue ; ses glyphes changent rarement, l'un après l'autre : rien ne clignote.
 */
export function drawRain(c: CanvasRenderingContext2D, { w, h, t, power, dark, mask }: Rain): void {
  const [far, mid, head] = RAIN[dark ? "dark" : "light"];
  for (const near of [false, true]) {
    const px = near ? 1.75 : 1.15;
    const cw = px * (COLS + 2);
    const ch = px * (ROWS + 1.6);
    const drift = t * (near ? 7 : 3);
    const rows = Math.ceil(h / ch) + 1;
    const first = Math.floor(-drift / cw) - 1;
    for (let i = first; i < first + w / cw + 3; i++) {
      const id = i * 2 + (near ? 1 : 0);
      const x = i * cw + drift;
      const wet = rnd(id, 20) < 0.25 + power * 0.7;
      const tail = 4 + rnd(id, 21) * 6 + power * 4;
      const lap = rows + tail + 1 + rnd(id, 22) * (8 - power * 5);
      const at = mod(t * (near ? 6.5 : 4) * (0.6 + rnd(id, 23) * 0.8) + rnd(id, 24) * lap, lap);
      for (let r = 0; r < rows; r++) {
        const behind = at - r;
        const on = wet && behind > 0 && behind < tail ? (1 - behind / tail) ** 1.3 : 0;
        const rest = rnd(id * 31 + r, 25) > 0.72 ? 0.1 : 0;
        const y = r * ch + px;
        const seen = mask ? clamp(mask(x + cw / 2, y + ch / 2)) : 1;
        const lit = Math.max(on * (0.25 + power * 0.75), rest) * (near ? 1 : 0.5) * seen;
        if (lit < 0.03) continue;
        // La tête s'éclaire puis se calme en passant d'une case à l'autre, sans saut.
        const crest = wet ? clamp(1 - Math.abs(behind - 0.7) / 0.7) : 0;
        const color = mix(mix(far, mid, on), head, crest);
        c.fillStyle = css(color, clamp(lit * 1.15));
        // Chaque case change de signe à son heure, toutes les quelques secondes.
        drawGlyph(c, Math.floor(rnd(id * 31 + r, 26) * 48 + Math.floor(t * 0.35 + rnd(id * 31 + r, 27))), x, y, px);
      }
    }
  }
}

const ORDER: Record<FanStatus, number> = { running: 0, failed: 1, error: 1, timeout: 1, interrupted: 1, skipped: 2, queued: 3, completed: 4 };

/** Les agents à lire d'abord : au travail, puis manqués ; à égalité, l'ordre du lancement. */
export const fanList = (r: FanRun): FanAgent[] => r.phases.flatMap((p) => p.agents).sort((a, b) => ORDER[a.status] - ORDER[b.status]);

/** Les cases d'une phase, un agent par case : l'espace qu'il leur faut sur `w` pixels de large. */
export const CELL = { w: 15, h: 20 } as const;
export const cellRows = (n: number, w: number): number => Math.max(1, Math.ceil(n / Math.max(1, Math.floor(w / CELL.w))));

const CROSS = [[0, 1], [4, 1], [1, 2], [3, 2], [2, 3], [1, 4], [3, 4], [0, 5], [4, 5]] as const;

/**
 * Une phase en matrice : un agent en attente est un signe éteint ; au travail, son signe change et une lueur le
 * parcourt ; réussi, il se fige, allumé ; manqué, il devient une croix.
 */
export function drawCells(c: CanvasRenderingContext2D, o: { w: number; agents: readonly FanStatus[]; seed: number; t: number; dark: boolean; danger: Rgb }): void {
  const [far, mid, head] = RAIN[o.dark ? "dark" : "light"];
  const per = Math.max(1, Math.floor(o.w / CELL.w));
  const px = 2.1;
  o.agents.forEach((status, i) => {
    const x = (i % per) * CELL.w + 1;
    const y = Math.floor(i / per) * CELL.h + 1;
    const id = o.seed * 997 + i;
    if (status === "queued" || status === "running" || status === "completed") {
      const work = status === "running";
      const glyph = Math.floor(rnd(id, 30) * 48) + (work ? Math.floor(o.t * 1.6 + rnd(id, 31)) : 0);
      if (!work) {
        c.fillStyle = status === "queued" ? css(far, 0.45) : css(mid);
        return drawGlyph(c, glyph, x, y, px);
      }
      const sweep = mod(o.t * 0.9 + rnd(id, 32), 1.4) * ROWS;
      for (const [gx, gy] of GLYPHS[mod(glyph, GLYPHS.length)]!) {
        const glow = clamp(1 - Math.abs(gy - sweep) / 2.2);
        c.fillStyle = css(mix(mid, head, glow), 0.65 + glow * 0.35);
        c.fillRect(x + gx * px, y + gy * px, px * 0.84, px * 0.84);
      }
      return;
    }
    c.fillStyle = css(o.danger, status === "skipped" ? 0.4 : 1);
    for (const [gx, gy] of CROSS) c.fillRect(x + gx * px, y + gy * px, px * 0.84, px * 0.84);
  });
}
