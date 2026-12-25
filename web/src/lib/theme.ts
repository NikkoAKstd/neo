import { tr } from "@/lib/i18n";
// L'habillage du mode CLI, repris de `crates/cli/src/ui.rs` : enseigne en dégradé de verts phosphore, glyphes,
// cartes à rail. Les repères du dégradé sont les mêmes que ceux du terminal.

export const STOPS: Array<[number, number, number]> = [
  [170, 245, 198], // la tête d'une colonne
  [61, 220, 132], // l'accent de la marque
  [47, 181, 108], // la mise en avant
  [31, 138, 80], // la traînée
];

/** Couleur CSS au point `t` (0 à 1) du dégradé. */
export function gradientAt(t: number): string {
  const n = STOPS.length - 1;
  const x = Math.min(1, Math.max(0, t)) * n;
  const i = Math.min(n - 1, Math.floor(x));
  const f = x - i;
  const a = STOPS[i] ?? [0, 0, 0];
  const b = STOPS[i + 1] ?? a;
  const c = (k: 0 | 1 | 2) => Math.round(a[k] + (b[k] - a[k]) * f);
  return `rgb(${c(0)}, ${c(1)}, ${c(2)})`;
}

/** Le nom en pixels (cellules de 2), comme `LOGO` dans `crates/cli/src/ui.rs` (dessin : `scripts/brand/build.mjs`). */
export const WORD = [
  "##..####......######......######..",
  "##..####......######......######..",
  "####....##..##......##..##......##",
  "####....##..##......##..##......##",
  "##......##..##########..##......##",
  "##......##..##########..##......##",
  "##......##..##..........##......##",
  "##......##..##..........##......##",
  "##......##....########....######..",
  "##......##....########....######..",
];

/** Le signe de neo en pixels (16 × 14), comme `MARK` dans `crates/cli/src/ui.rs` : tuile `k`, le « n » du mot en `g`
 * dont le jambage droit tombe (`d`, puis la tête de colonne `h`). Carré une fois les pixels à la proportion d'un demi-bloc
 * de terminal (`--py` dans globals.css) ; ses lignes 2 à 11 sont celles du mot. */
export const MARK = [
  " kkkkkkkkkkkkkk ",
  "kkkkkkkkkkkkkkkk",
  "kkkggkkggggkkkkk",
  "kkkggkkggggkkkkk",
  "kkkggggkkkkggkkk",
  "kkkggggkkkkggkkk",
  "kkkggkkkkkkggkkk",
  "kkkggkkkkkkggkkk",
  "kkkggkkkkkkddkkk",
  "kkkggkkkkkkddkkk",
  "kkkggkkkkkkhhkkk",
  "kkkggkkkkkkhhkkk",
  "kkkkkkkkkkkkkkkk",
  " kkkkkkkkkkkkkk ",
] as const;

const MARK_RGB: Record<string, [number, number, number]> = {
  k: [18, 38, 27],
  g: [61, 220, 132],
  d: [31, 110, 66],
  h: [214, 255, 230],
};

export type Pixel = { x: number; y: number; fill: string };

const css = (c: [number, number, number]) => `rgb(${c[0]}, ${c[1]}, ${c[2]})`;

/** Les pixels du signe (grille de 16 × 14). */
export function markPixels(): Pixel[] {
  const out: Pixel[] = [];
  MARK.forEach((row, y) => {
    for (let x = 0; x < row.length; x++) {
      const c = MARK_RGB[row[x] ?? ""];
      if (c) out.push({ x, y, fill: css(c) });
    }
  });
  return out;
}

/** Les pixels du nom, une teinte du dégradé par paire de lignes (comme une ligne de terminal). */
export function wordPixels(): Pixel[] {
  const out: Pixel[] = [];
  const lines = WORD.length / 2;
  WORD.forEach((row, y) => {
    const fill = gradientAt(Math.floor(y / 2) / (lines - 1));
    for (let x = 0; x < row.length; x++) if (row[x] === "#") out.push({ x, y, fill });
  });
  return out;
}

export const G = { ok: "✓", fail: "✗", warn: "!", head: "◆", tool: "◇", prompt: "❯", sep: "·" } as const;

/** Largeur des cartes, comme `ui::WIDTH`. */
export const CARD_WIDTH = 62;

/** Une carte à rail à gauche (une ligne très longue ne casse pas le cadre : on ne tronque jamais une commande). */
export function cardLines(title: string, body: string[]): { head: string; rail: string[]; foot: string } {
  const head = `╭─ ${G.head} `;
  const used = head.length + title.length + 1;
  return {
    head: `${head}${title} ${"─".repeat(Math.max(0, CARD_WIDTH - used))}`,
    rail: body,
    foot: `╰${"─".repeat(CARD_WIDTH - 1)}`,
  };
}

/** Thème de l'interface : sombre, clair, ou celui du système. Mémorisé dans le navigateur (sans lui, valable pour l'onglet). */
export type Theme = "dark" | "light" | "auto";
export const THEME_KEY = "neo.theme";
export const THEME_EVENT = "neo:theme";
export function applyTheme(t: Theme): void {
  document.documentElement.dataset.theme = t;
  try {
    localStorage.setItem(THEME_KEY, t);
  } catch {
    /* stockage indisponible : le choix vaut pour cet onglet */
  }
  window.dispatchEvent(new CustomEvent(THEME_EVENT, { detail: t }));
}
export function currentTheme(): Theme {
  if (typeof document === "undefined") return "dark";
  const t = document.documentElement.dataset.theme;
  return t === "light" || t === "auto" ? t : "dark";
}
