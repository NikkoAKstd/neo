// Édition d'image du Studio : les calculs sans DOM (géométrie, couleurs, noms de fichier), testés à part.
// L'image est retouchée dans un canvas du navigateur ; rien ne quitte la machine avant l'enregistrement.

/** Plus grand côté gardé au chargement (au-delà, on réduit : mémoire des téléphones). */
export const MAX_SIDE = 4096;

export type Rect = { x: number; y: number; w: number; h: number };
export type Adjust = { brightness: number; contrast: number; saturation: number };
export const NO_ADJUST: Adjust = { brightness: 0, contrast: 0, saturation: 0 };

/** Taille réduite pour que le plus grand côté tienne dans `max` (jamais agrandie). */
export function fitWithin(w: number, h: number, max = MAX_SIDE): { w: number; h: number } {
  const s = Math.min(1, max / Math.max(w, h));
  return { w: Math.max(1, Math.round(w * s)), h: Math.max(1, Math.round(h * s)) };
}

/** Une sélection trop petite (un simple appui) n'est pas un recadrage. */
export const usableCrop = (r: Rect | null, min = 8): r is Rect => !!r && r.w >= min && r.h >= min;

/** Où l'image `w`×`h` est dessinée dans une boîte `bw`×`bh` (comme `object-fit: contain`). */
export function containRect(w: number, h: number, bw: number, bh: number): { x: number; y: number; scale: number } {
  const scale = Math.min(bw / w, bh / h);
  return { x: (bw - w * scale) / 2, y: (bh - h * scale) / 2, scale };
}

/** Un point de la boîte (pixels de l'écran, depuis son coin) vers un point de l'image. */
export function toImagePoint(px: number, py: number, w: number, h: number, bw: number, bh: number): { x: number; y: number } {
  const c = containRect(w, h, bw, bh);
  return { x: (px - c.x) / c.scale, y: (py - c.y) / c.scale };
}

/** Luminosité, contraste et saturation (chacun de -100 à 100) appliqués aux pixels RGBA, en place. */
export function adjustPixels(data: Uint8ClampedArray, a: Adjust): void {
  const add = (a.brightness / 100) * 255;
  const c = (a.contrast / 100) * 255;
  const k = (259 * (c + 255)) / (255 * (259 - c));
  const sat = 1 + a.saturation / 100;
  for (let i = 0; i < data.length; i += 4) {
    let r = data[i]! + add;
    let g = data[i + 1]! + add;
    let b = data[i + 2]! + add;
    r = k * (r - 128) + 128;
    g = k * (g - 128) + 128;
    b = k * (b - 128) + 128;
    const gray = 0.299 * r + 0.587 * g + 0.114 * b;
    data[i] = gray + (r - gray) * sat;
    data[i + 1] = gray + (g - gray) * sat;
    data[i + 2] = gray + (b - gray) * sat;
  }
}

export type Format = { mime: "image/png" | "image/jpeg"; ext: "png" | "jpg" };

/** Le format de sortie : JPEG pour une photo JPEG, PNG pour le reste (transparence conservée). */
export function outputFormat(path: string): Format {
  return /\.jpe?g$/i.test(path) ? { mime: "image/jpeg", ext: "jpg" } : { mime: "image/png", ext: "png" };
}

/**
 * Le nom du fichier d'une version éditée, à côté de l'original : `/workspace/s/images/a.png` devient
 * `/workspace/s/images/a-edit-<repère>.png`. Un ancien suffixe `-edit-…` est remplacé, pas empilé.
 */
export function editedName(path: string, tag: string, now: number, ext: string): string {
  const slash = path.lastIndexOf("/");
  const dir = path.slice(0, slash + 1);
  const file = path.slice(slash + 1).replace(/\.[^.]*$/, "");
  const stem = file.replace(/-(edit|cut)-[a-z0-9]+$/, "") || "media";
  return `${dir}${stem}-${tag}-${now.toString(36)}.${ext}`;
}

/** Un temps en secondes affiché `m:ss.d`. */
export function clock(t: number): string {
  const s = Math.max(0, t);
  const m = Math.floor(s / 60);
  const rest = (s - m * 60).toFixed(1).padStart(4, "0");
  return `${m}:${rest}`;
}

/** Le premier format vidéo du navigateur parmi les préférés pour l'enregistrement (WebM, le seul que tous savent écrire). */
export function pickRecorderMime(supported: (mime: string) => boolean): string | null {
  return ["video/webm;codecs=vp9,opus", "video/webm;codecs=vp8,opus", "video/webm"].find(supported) ?? null;
}

export type FilterKind = "grayscale" | "sepia" | "vintage" | "invert" | "blur" | "sharpen" | "vignette";
export const FILTER_KINDS: FilterKind[] = ["grayscale", "sepia", "vintage", "invert", "blur", "sharpen", "vignette"];

/** Produit une matrice 3×3 de couleur appliquée à chaque pixel (lignes : R, G, B). */
const COLOR_MATRIX: Partial<Record<FilterKind, number[]>> = {
  grayscale: [0.299, 0.587, 0.114, 0.299, 0.587, 0.114, 0.299, 0.587, 0.114],
  sepia: [0.393, 0.769, 0.189, 0.349, 0.686, 0.168, 0.272, 0.534, 0.131],
  vintage: [0.6, 0.35, 0.1, 0.25, 0.6, 0.1, 0.2, 0.3, 0.4],
};

/** Un passage de moyenne glissante de rayon `r` (bords répliqués), par lignes ou par colonnes ; l'alpha est conservé. */
function boxPass(src: Uint8ClampedArray, out: Uint8ClampedArray, w: number, h: number, r: number, rows: boolean): void {
  const [len, lines, step, jump] = rows ? [w, h, 4, w * 4] : [h, w, w * 4, 4];
  const n = 2 * r + 1;
  for (let l = 0; l < lines; l++) {
    const o = l * jump;
    const last = o + (len - 1) * step;
    for (let c = 0; c < 3; c++) {
      let sum = src[o + c]! * (r + 1);
      for (let k = 1; k <= r; k++) sum += src[Math.min(last, o + k * step) + c]!;
      for (let k = 0; k < len; k++) {
        const p = o + k * step;
        out[p + c] = sum / n;
        sum += src[Math.min(last, p + (r + 1) * step) + c]! - src[Math.max(o, p - r * step) + c]!;
      }
    }
    for (let k = 0; k < len; k++) out[o + k * step + 3] = src[o + k * step + 3]!;
  }
}

/** Flou proche d'un flou gaussien (trois moyennes), au coût indépendant du rayon. */
function blurred(data: Uint8ClampedArray, w: number, h: number, sigma: number): Uint8ClampedArray {
  const r = Math.max(1, Math.round((Math.sqrt(4 * sigma * sigma + 1) - 1) / 2));
  let a = new Uint8ClampedArray(data);
  let b = new Uint8ClampedArray(data.length);
  for (let i = 0; i < 3; i++) {
    boxPass(a, b, w, h, r, true);
    boxPass(b, a, w, h, r, false);
  }
  return a;
}

/**
 * Applique un filtre aux pixels RGBA `w`×`h`, en place. `force` va de 0 (rien) à 100. Flou et netteté suivent la taille
 * de l'image : l'aperçu réduit et le fichier en pleine résolution se ressemblent.
 */
export function filterPixels(data: Uint8ClampedArray, w: number, h: number, kind: FilterKind, force = 100): void {
  const t = Math.min(100, Math.max(0, force)) / 100;
  if (!t) return;
  const side = Math.max(w, h);
  const mix = (i: number, v: number) => {
    data[i] = data[i]! + (v - data[i]!) * t;
  };
  const m = COLOR_MATRIX[kind];
  if (m) {
    for (let i = 0; i < data.length; i += 4) {
      const r = data[i]!, g = data[i + 1]!, b = data[i + 2]!;
      mix(i, Math.min(255, m[0]! * r + m[1]! * g + m[2]! * b));
      mix(i + 1, Math.min(255, m[3]! * r + m[4]! * g + m[5]! * b));
      mix(i + 2, Math.min(255, m[6]! * r + m[7]! * g + m[8]! * b));
    }
    return;
  }
  if (kind === "invert") {
    for (let i = 0; i < data.length; i += 4) for (let c = 0; c < 3; c++) mix(i + c, 255 - data[i + c]!);
    return;
  }
  if (kind === "blur") {
    data.set(blurred(data, w, h, side * 0.012 * t));
    return;
  }
  if (kind === "sharpen") {
    const soft = blurred(data, w, h, side * 0.0015);
    for (let i = 0; i < data.length; i += 4) for (let c = 0; c < 3; c++) data[i + c] = data[i + c]! + 1.5 * t * (data[i + c]! - soft[i + c]!);
    return;
  }
  // vignette : assombrit vers les bords, de façon douce.
  const cx = (w - 1) / 2, cy = (h - 1) / 2;
  const maxd = Math.hypot(cx, cy) || 1;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const d = Math.hypot(x - cx, y - cy) / maxd;
      const s = 1 - t * Math.min(0.8, (0.75 * Math.max(0, d - 0.35) ** 2) / 0.4225);
      const i = (y * w + x) * 4;
      data[i] = data[i]! * s;
      data[i + 1] = data[i + 1]! * s;
      data[i + 2] = data[i + 2]! * s;
    }
  }
}

/** Taille du canvas qui contient l'image `w`×`h` tournée de `deg` degrés. */
export function rotatedSize(w: number, h: number, deg: number): { w: number; h: number } {
  const a = (deg * Math.PI) / 180;
  const c = Math.abs(Math.cos(a)), s = Math.abs(Math.sin(a));
  return { w: Math.max(1, Math.round(w * c + h * s)), h: Math.max(1, Math.round(w * s + h * c)) };
}

export type ShapeKind = "rect" | "ellipse" | "line" | "arrow";

/** Les deux pointes d'une flèche arrivant en `b` depuis `a` (longueur `len`, ouverture 28°). */
export function arrowHead(a: { x: number; y: number }, b: { x: number; y: number }, len: number): [{ x: number; y: number }, { x: number; y: number }] {
  const ang = Math.atan2(b.y - a.y, b.x - a.x);
  const spread = (28 * Math.PI) / 180;
  const at = (t: number) => ({ x: b.x - len * Math.cos(ang + t), y: b.y - len * Math.sin(ang + t) });
  return [at(spread), at(-spread)];
}
