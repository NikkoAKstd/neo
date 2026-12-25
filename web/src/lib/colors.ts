// Couleurs personnalisées de l'interface, une palette par thème (sombre, clair). Sept couleurs se règlent ;
// les teintes voisines (survol, bulle, code, relief du bouton…) en sont déduites. Rien ne part au serveur :
// le choix reste dans ce navigateur, sous forme d'une feuille de style posée avant le premier affichage.

export type Scheme = "dark" | "light";
export type ColorKey = "accent" | "bg" | "panel" | "raised" | "text" | "muted" | "line";
export type Palette = Partial<Record<ColorKey, string>>;
export type Custom = Partial<Record<Scheme, Palette>>;

export const COLOR_KEYS: ColorKey[] = ["accent", "bg", "panel", "raised", "text", "muted", "line"];
export const SCHEMES: Scheme[] = ["dark", "light"];

/** Les valeurs de `globals.css` : ce que l'on voit sans personnalisation. */
export const DEFAULTS: Record<Scheme, Record<ColorKey, string>> = {
  dark: { accent: "#3ddc84", bg: "#0c110e", panel: "#080c0a", raised: "#141b17", text: "#e4eae6", muted: "#9aa69f", line: "#26312b" },
  light: { accent: "#0f7a43", bg: "#edf1ee", panel: "#e2e8e4", raised: "#ffffff", text: "#111a15", muted: "#54615a", line: "#c9d3cd" },
};

/** Quelques accents tout prêts (le premier de chaque liste est celui de la marque). */
export const ACCENTS: Record<Scheme, string[]> = {
  dark: ["#3ddc84", "#f7a501", "#ff7a45", "#5fa8ff", "#b58cff", "#ff6fa5"],
  light: ["#0f7a43", "#c94200", "#b3261e", "#2a55c9", "#7a2fb0", "#b0276a"],
};

export const COLORS_KEY = "neo.colors";
export const COLORS_CSS_KEY = "neo.colors.css";
export const COLORS_EVENT = "neo:colors";
export const STYLE_ID = "neo-colors";

const HEX = /^#[0-9a-f]{6}$/i;
export const isHex = (s: unknown): s is string => typeof s === "string" && HEX.test(s);

/** Ne garde que les couleurs `#rrggbb` des clés connues (ce qui vient du stockage n'est jamais pris tel quel). */
export function sanitize(raw: unknown): Custom {
  const out: Custom = {};
  if (!raw || typeof raw !== "object") return out;
  for (const s of SCHEMES) {
    const p = (raw as Record<string, unknown>)[s];
    if (!p || typeof p !== "object") continue;
    const clean: Palette = {};
    for (const k of COLOR_KEYS) {
      const v = (p as Record<string, unknown>)[k];
      if (isHex(v)) clean[k] = v.toLowerCase();
    }
    if (Object.keys(clean).length) out[s] = clean;
  }
  return out;
}

type RGB = [number, number, number];
const rgb = (hex: string): RGB => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as RGB;
const hex = (c: RGB) => "#" + c.map((x) => Math.round(Math.min(255, Math.max(0, x))).toString(16).padStart(2, "0")).join("");

/** `a` vers `b` de `t` (0 à 1). */
export function mix(a: string, b: string, t: number): string {
  const x = rgb(a);
  const y = rgb(b);
  return hex([0, 1, 2].map((i) => x[i]! + (y[i]! - x[i]!) * t) as RGB);
}

function luminance(h: string): number {
  const [r, g, b] = rgb(h).map((v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  }) as RGB;
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** Rapport de contraste WCAG entre deux couleurs (1 à 21) ; le texte courant en demande 4,5. */
export function contrast(a: string, b: string): number {
  const la = luminance(a);
  const lb = luminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

/** Blanc ou encre sombre, selon ce qui se lit le mieux sur `bg`. */
export const readableOn = (bg: string): string => (contrast(bg, "#ffffff") >= contrast(bg, "#07130c") ? "#ffffff" : "#07130c");

const rgba = (h: string, a: number) => `rgb(${rgb(h).join(" ")} / ${a})`;

/**
 * Les variables CSS d'un thème pour les couleurs données, plus celles qui s'en déduisent. Une couleur absente
 * ne produit rien : la valeur de `globals.css` reste en vigueur (sauf en passant les `DEFAULTS`, pour un aperçu complet).
 */
export function schemeVars(scheme: Scheme, p: Palette): Record<string, string> {
  const d = DEFAULTS[scheme];
  const e = (k: ColorKey) => p[k] ?? d[k];
  const dark = scheme === "dark";
  const v: Record<string, string> = {};
  if (p.accent) {
    v["--accent"] = p.accent;
    v["--accent-ink"] = dark ? p.accent : mix(p.accent, "#000000", 0.12);
    v["--accent-text"] = readableOn(p.accent);
    v["--accent-deep"] = mix(p.accent, "#000000", 0.3);
    v["--accent-soft"] = rgba(p.accent, dark ? 0.14 : 0.12);
    v["--accent-ring"] = rgba(p.accent, 0.45);
  }
  if (p.bg) {
    v["--bg"] = p.bg;
    v["--field"] = dark ? mix(p.bg, e("text"), 0.03) : mix(p.bg, "#ffffff", 0.7);
    v["--code-bg"] = dark ? mix(p.bg, "#000000", 0.2) : mix(p.bg, "#ffffff", 0.55);
  }
  if (p.panel) {
    v["--panel"] = p.panel;
    const p2 = mix(p.panel, e("text"), dark ? 0.08 : 0.04);
    v["--panel-2"] = p2;
    v["--user-bubble"] = dark ? p2 : p.panel;
  }
  if (p.raised) v["--raised"] = p.raised;
  if (p.text) v["--text"] = p.text;
  if (p.muted) {
    v["--muted"] = p.muted;
    v["--faint"] = mix(p.muted, e("bg"), 0.1);
  }
  if (p.line) {
    v["--line"] = p.line;
    v["--line-strong"] = mix(p.line, e("text"), 0.12);
  }
  return v;
}

/** Les variables d'un aperçu complet : palette par défaut du thème, surchargée par `p`. */
export const previewVars = (scheme: Scheme, p: Palette): Record<string, string> => schemeVars(scheme, { ...DEFAULTS[scheme], ...p });

const decl = (v: Record<string, string>) => Object.entries(v).map(([k, x]) => `${k}:${x}`).join(";");

/** La feuille de style des personnalisations ; vide s'il n'y en a pas. Elle suit `globals.css` dans le document. */
export function buildCss(c: Custom): string {
  const dark = schemeVars("dark", c.dark ?? {});
  const light = schemeVars("light", c.light ?? {});
  const out: string[] = [];
  if (Object.keys(dark).length) {
    out.push(`html:root[data-theme="dark"]{${decl(dark)}}`, `@media (prefers-color-scheme: dark){html:root[data-theme="auto"]{${decl(dark)}}}`);
  }
  if (Object.keys(light).length) {
    out.push(`html:root[data-theme="light"]{${decl(light)}}`, `@media (prefers-color-scheme: light){html:root[data-theme="auto"]{${decl(light)}}}`);
  }
  return out.join("\n");
}

export function loadColors(): Custom {
  try {
    return sanitize(JSON.parse(localStorage.getItem(COLORS_KEY) ?? "null"));
  } catch {
    return {};
  }
}

/** Applique et retient les couleurs (la feuille est aussi gardée toute faite pour la poser avant le premier affichage). */
export function applyColors(c: Custom): void {
  const clean = sanitize(c);
  const css = buildCss(clean);
  let el = document.getElementById(STYLE_ID);
  if (css && !el) {
    el = document.createElement("style");
    el.id = STYLE_ID;
    document.head.appendChild(el);
  }
  if (el) el.textContent = css;
  try {
    if (css) {
      localStorage.setItem(COLORS_KEY, JSON.stringify(clean));
      localStorage.setItem(COLORS_CSS_KEY, css);
    } else {
      localStorage.removeItem(COLORS_KEY);
      localStorage.removeItem(COLORS_CSS_KEY);
    }
  } catch {
    /* stockage indisponible : le choix vaut pour cet onglet */
  }
  window.dispatchEvent(new CustomEvent(COLORS_EVENT));
}
