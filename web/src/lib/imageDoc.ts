// Une image retouchée sans détruire l'original (sans DOM, testé à part) : l'image d'origine, une position (matrice), des
// réglages et des annotations. Rien n'est écrit dans les pixels avant l'enregistrement : tout se change ou se retire.

import { NO_ADJUST, adjustPixels, filterPixels, rotatedSize, type Adjust, type FilterKind, type Rect, type ShapeKind } from "./imageEdit";

/** Transformation affine, dans l'ordre du canvas : `x' = a·x + c·y + e`, `y' = b·x + d·y + f`. */
export type Mat = readonly [number, number, number, number, number, number];
export type Pt = { x: number; y: number };
export const ID: Mat = [1, 0, 0, 1, 0, 0];

/** `p` après `q`. */
export const mul = (p: Mat, q: Mat): Mat => [
  p[0] * q[0] + p[2] * q[1],
  p[1] * q[0] + p[3] * q[1],
  p[0] * q[2] + p[2] * q[3],
  p[1] * q[2] + p[3] * q[3],
  p[0] * q[4] + p[2] * q[5] + p[4],
  p[1] * q[4] + p[3] * q[5] + p[5],
];
export const at = (m: Mat, p: Pt): Pt => ({ x: m[0] * p.x + m[2] * p.y + m[4], y: m[1] * p.x + m[3] * p.y + m[5] });
export function invert(m: Mat): Mat {
  const d = m[0] * m[3] - m[1] * m[2] || 1;
  return [m[3] / d, -m[1] / d, -m[2] / d, m[0] / d, (m[2] * m[5] - m[3] * m[4]) / d, (m[1] * m[4] - m[0] * m[5]) / d];
}

/** Ce qui était hors du cadre avant une inclinaison le reste après. */
type Clip = { w: number; h: number; m: Mat };
type Placed = { m: Mat; clips: Clip[] };
export type Mark =
  | { kind: "stroke"; pts: Pt[]; color: string; width: number; /** Boucle : l'intérieur est rempli. */ filled?: boolean }
  | { kind: "shape"; shape: ShapeKind; a: Pt; b: Pt; color: string; width: number }
  | { kind: "text"; id: number; text: string; px: number; color: string };
export type Ink = Mark & Placed;

export type Filter = { kind: FilterKind; force: number };
export type ImageDoc<S> = {
  src: S;
  pose: Placed;
  w: number;
  h: number;
  adj: Adjust;
  filter: Filter | null;
  /** Taille du fichier enregistré, en pourcents de l'image. */
  scale: number;
  ink: Ink[];
  /** Degrés de la dernière inclinaison, pour que le curseur montre sa vraie valeur. */
  tilt?: number;
};

export const newDoc = <S>(src: S, w: number, h: number): ImageDoc<S> => ({ src, pose: { m: ID, clips: [] }, w, h, adj: NO_ADJUST, filter: null, scale: 100, ink: [] });

/** Déplace tout (image, annotations) ; `clip` fige d'abord le cadre actuel. */
function moved<S>(d: ImageDoc<S>, m: Mat, w: number, h: number, clip = false): ImageDoc<S> {
  const go = <P extends Placed>(p: P): P => ({ ...p, m: mul(m, p.m), clips: [...p.clips, ...(clip ? [{ w: d.w, h: d.h, m: ID }] : [])].map((c) => ({ ...c, m: mul(m, c.m) })) });
  return { ...d, pose: go(d.pose), ink: d.ink.map(go), w, h };
}

/** Un quart de tour : `1` vers la droite, `-1` vers la gauche. */
export const quarter = <S>(d: ImageDoc<S>, dir: 1 | -1): ImageDoc<S> => moved(d, dir === 1 ? [0, 1, -1, 0, d.h, 0] : [0, -1, 1, 0, 0, d.w], d.h, d.w);
export const mirror = <S>(d: ImageDoc<S>, horizontal: boolean): ImageDoc<S> => moved(d, horizontal ? [-1, 0, 0, 1, d.w, 0] : [1, 0, 0, -1, 0, d.h], d.w, d.h);
export const cropped = <S>(d: ImageDoc<S>, r: Rect): ImageDoc<S> => moved(d, [1, 0, 0, 1, -r.x, -r.y], r.w, r.h);

/** Le plus grand cadre de mêmes proportions sans coin vide, dans une image `w`×`h` inclinée de `deg`. */
export function innerSize(w: number, h: number, deg: number): { w: number; h: number } {
  const a = (Math.abs(deg) * Math.PI) / 180;
  const k = Math.min(w / (w * Math.cos(a) + h * Math.sin(a)), h / (w * Math.sin(a) + h * Math.cos(a)));
  return { w: Math.max(1, Math.floor(w * k)), h: Math.max(1, Math.floor(h * k)) };
}

/** Incline l'image. `keep` garde l'image entière (coins vides) au lieu de recadrer dedans. */
export function tilted<S>(d: ImageDoc<S>, deg: number, keep: boolean): ImageDoc<S> {
  if (!deg) return d;
  const a = (deg * Math.PI) / 180;
  const [c, s] = [Math.cos(a), Math.sin(a)];
  const n = keep ? rotatedSize(d.w, d.h, deg) : innerSize(d.w, d.h, deg);
  return { ...moved(d, [c, s, -s, c, n.w / 2 - (c * d.w - s * d.h) / 2, n.h / 2 - (s * d.w + c * d.h) / 2], n.w, n.h, true), tilt: deg };
}

export const withInk = <S>(d: ImageDoc<S>, mark: Mark, m: Mat = ID): ImageDoc<S> => ({ ...d, ink: [...d.ink, { ...mark, m, clips: [] }] });
export const outSize = (d: Pick<ImageDoc<unknown>, "w" | "h" | "scale">) => ({ w: Math.max(1, Math.round((d.w * d.scale) / 100)), h: Math.max(1, Math.round((d.h * d.scale) / 100)) });

const adjusted = (a: Adjust) => a.brightness !== 0 || a.contrast !== 0 || a.saturation !== 0;
export const hasLook = (d: Pick<ImageDoc<unknown>, "adj" | "filter">) => adjusted(d.adj) || !!d.filter;
/** Lumière et couleurs, puis le filtre (un seul à la fois). */
export function applyLook(data: Uint8ClampedArray, w: number, h: number, d: Pick<ImageDoc<unknown>, "adj" | "filter">): void {
  if (adjusted(d.adj)) adjustPixels(data, d.adj);
  if (d.filter) filterPixels(data, w, h, d.filter.kind, d.filter.force);
}

/** Même image à l'écran et dans le fichier. */
export const sameDoc = <S>(a: ImageDoc<S>, b: ImageDoc<S>): boolean =>
  a === b ||
  (a.src === b.src && a.pose === b.pose && a.w === b.w && a.h === b.h && a.scale === b.scale && a.ink === b.ink && a.filter?.kind === b.filter?.kind && a.filter?.force === b.filter?.force && a.adj.brightness === b.adj.brightness && a.adj.contrast === b.adj.contrast && a.adj.saturation === b.adj.saturation);

/** Un trait qui revient près de son départ entoure une zone (un aller simple ou un simple point, non). */
export function isLoop(pts: Pt[], width: number): boolean {
  let len = 0;
  for (let i = 1; i < pts.length; i++) len += Math.hypot(pts[i]!.x - pts[i - 1]!.x, pts[i]!.y - pts[i - 1]!.y);
  if (len < width * 4) return false;
  const [a, b] = [pts[0]!, pts.at(-1)!];
  return Math.hypot(a.x - b.x, a.y - b.y) <= Math.max(width * 1.5, len * 0.12);
}

export type Grip = "nw" | "ne" | "sw" | "se" | "move" | "new";
/** Ce qu'on attrape en touchant `p` : un coin (à `reach` pixels près), le cadre, ou rien (un nouveau cadre). */
export function gripAt(r: Rect, p: Pt, reach: number, whole: boolean): Grip {
  const near = (x: number, y: number) => Math.hypot(p.x - x, p.y - y) <= reach;
  if (near(r.x, r.y)) return "nw";
  if (near(r.x + r.w, r.y)) return "ne";
  if (near(r.x, r.y + r.h)) return "sw";
  if (near(r.x + r.w, r.y + r.h)) return "se";
  const inside = p.x > r.x && p.x < r.x + r.w && p.y > r.y && p.y < r.y + r.h;
  return inside && !whole ? "move" : "new";
}
/** Le cadre `r` après un glissement du point `from` au point `to`, gardé dans l'image. */
export function dragCrop(r: Rect, grip: Grip, from: Pt, to: Pt, w: number, h: number, min = 8): Rect {
  const cl = (v: number, lo: number, hi: number) => Math.round(Math.min(hi, Math.max(lo, v)));
  const [dx, dy] = [to.x - from.x, to.y - from.y];
  if (grip === "move") return { ...r, x: cl(r.x + dx, 0, w - r.w), y: cl(r.y + dy, 0, h - r.h) };
  if (grip === "new") {
    const [x0, x1] = [cl(Math.min(from.x, to.x), 0, w), cl(Math.max(from.x, to.x), 0, w)];
    const [y0, y1] = [cl(Math.min(from.y, to.y), 0, h), cl(Math.max(from.y, to.y), 0, h)];
    return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
  }
  let [x0, y0, x1, y1] = [r.x, r.y, r.x + r.w, r.y + r.h];
  if (grip === "nw" || grip === "sw") x0 = cl(x0 + dx, 0, x1 - min);
  else x1 = cl(x1 + dx, x0 + min, w);
  if (grip === "nw" || grip === "ne") y0 = cl(y0 + dy, 0, y1 - min);
  else y1 = cl(y1 + dy, y0 + min, h);
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}
