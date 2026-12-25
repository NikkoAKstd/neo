import { tr } from "@/lib/i18n";
// Les agents ont un visage en pixel art : une grille 16×16 peinte par couches (cheveux arrière, buste, tête,
// visage, cheveux, accessoire) à partir de petites cartes de caractères, puis cernée d'un trait sombre là où le
// personnage touche le vide. Aplats sans ombre : lisible à 16 px, calme à 96 px. Pures (testées dans pixels.test.ts) :
// aucune dépendance au DOM.
//
// Une rangée de carte de 8 caractères est la MOITIÉ GAUCHE, recopiée en miroir (les visages restent symétriques) ;
// `.` = rien, les autres lettres sont des rôles de couleur résolus par `colors()` :
//   s peau · c tenue · C tenue foncée · h cheveux · e traits du visage (encre) · m bouche · a accessoire · A accessoire foncé

export const GRID = 24;

export const OPTIONS = {
  outfit: ["amber", "sky", "rose", "mint", "violet", "clay", "indigo", "graphite", "cream", "green"],
  skin: ["pale", "light", "tan", "brown", "dark", "olive", "green", "blue"],
  hair: ["short", "spiky", "long", "curly", "bun", "afro", "mohawk", "bob", "buzz", "none"],
  hair_color: ["black", "brown", "blond", "red", "white", "grey", "pink", "blue"],
  face: ["smile", "happy", "focused", "calm", "surprised", "cool"],
  accessory: ["none", "glasses", "headphones", "cap", "crown", "antenna", "mustache"],
} as const;

export type AvatarPart = keyof typeof OPTIONS;
export const PARTS = Object.keys(OPTIONS) as AvatarPart[];
export type AvatarSpec = { [K in AvatarPart]: (typeof OPTIONS)[K][number] };

/** Noms français des choix (l'éditeur). */
export const LABELS: Record<AvatarPart, string> = { outfit: tr("Tenue"), skin: tr("Peau"), hair: tr("Coiffure"), hair_color: tr("Cheveux"), face: tr("Visage"), accessory: tr("Accessoire") };

export const OUTFIT: Record<string, string> = { amber: "#f2a93b", sky: "#3cb8f0", rose: "#ec5f7a", mint: "#2fc4a2", violet: "#8b6cf0", clay: "#d9694a", indigo: "#5f6cf2", graphite: "#5b6070", cream: "#e6dcc4", green: "#52b96a" };
export const SKIN: Record<string, string> = { pale: "#fff0e6", light: "#ffdcc2", tan: "#e8ad7e", brown: "#b0744a", dark: "#6f4429", olive: "#f2c196", green: "#8fd46e", blue: "#86b4f4" };
export const HAIR: Record<string, string> = { black: "#3a3444", brown: "#7c4a29", blond: "#ecc457", red: "#cc5a32", white: "#e6e6ee", grey: "#9a98a8", pink: "#f49ac4", blue: "#4f8ff7" };
const ACCESSORY: Record<string, string> = { glasses: "#7a6f8e", headphones: "#3c9dfa", cap: "#e0564a", crown: "#f5c542", antenna: "#9aa3b8", mustache: "" };
const INK = "#1d1924";

type Layer = { y: number; rows: string[] };
const L = (y: number, ...rows: string[]): Layer => ({ y, rows });
const rep = (n: number, row: string) => Array<string>(n).fill(row);

// Grille 24×24 : une demi-rangée fait 12 caractères (la colonne 11 est le centre, recopiée en miroir).
const HEAD = L(
  4,
  "........ssss",
  "......ssssss",
  ".....sssssss",
  ".....sssssss",
  ".....sssssss",
  "....ssssssss",
  "....sSssssss",
  "....ssssssss",
  ".....sssssss",
  ".....sssssss",
  ".....sssssss",
  "......ssssss",
  ".......sssss",
  "........ssss",
  "........SSSS",
  "........SSSS",
);
const BUST = L(
  19,
  ".....cccCSSS",
  "...cccccccCS",
  "..cccccccccc",
  ".Ccccccccccc",
  "CCcccccccccc",
);

const HAIR_BACK: Record<string, Layer | undefined> = {
  long: L(4, ".....hhhhhhh", ...rep(15, "...hhhhhhhhh")),
  bob: L(4, ".....hhhhhhh", ...rep(11, "...hhhhhhhhh")),
  afro: L(0, "......hhhhhh", ".....hhhhhhh", "....hhhhhhhh", "...hhhhhhhhh", ...rep(10, "..hhhhhhhhhh")),
  curly: L(2, "....hhhhhhhh", "...hhhhhhhhh", ...rep(8, "..hhhhhhhhhh")),
};
const HAIR_FRONT: Record<string, Layer | undefined> = {
  short: L(2, "........hhhh", ".....hhhhhhh", "....hhgghhhh", "....hhhhhhhh", "....hhhhhhhh", "....hhHhhh..", "....hh......", "....hh......"),
  spiky: L(0, ".....h...h.h", "....hh..hhhh", ".....hhhhhhh", "....hhgghhhh", "....hhhhhhhh", "....hhhhhhhh", "....hhHhhh..", "....hh......", "....hh......"),
  long: L(2, "........hhhh", ".....hhhhhhh", "....hhgghhhh", "....hhhhhhhh", "....hhhhhhhh", "....hhHhhh..", "....hhh.....", "....hhh....."),
  curly: L(2, "....hh.hh.hh", "...hhhhhhhhh", "...hhgghhhgh", "...hhhhhhhhh", "....hhhhhhhh", "....hhhhh...", "....hh......"),
  bun: L(0, ".........hhh", "........hhhh", "........hhgh", ".....hhhhhhh", "....hhgghhhh", "....hhhhhhhh", "....hhhhhhhh", "....hhhhh...", "....hh......", "....hh......"),
  afro: L(3, ".....hhhhhhh", "....hhgghhhh", "....hhhhhhhh", "....hhhhhh..", "....hh......"),
  mohawk: L(0, "..........hh", ".........hhh", ".........hgh", ".........hhh", ".........hhh", ".........hhh", "..........hh"),
  bob: L(2, "........hhhh", ".....hhhhhhh", "....hhgghhhh", "....hhhhhhhh", "....hhhhhhhh", "....hhHhhh..", "....hhh.....", "....hhh.....", "...hhhh.....", "...hhhh....."),
  buzz: L(3, "......hhhhhh", ".....hhhhhhh", "....hhhhhhhh", "....hhHHHHHH", "....h......."),
};
const EYES = ["......ee....", "......le....", "......ee...."];
const FACE: Record<string, Layer[]> = {
  smile: [L(10, ...EYES), L(13, ".....bb.....", "........m...", ".........mmm")],
  happy: [L(10, ...EYES), L(13, ".....bb.....", "........mmmm", ".........mMM")],
  focused: [L(9, "......eee...", "......ee....", "......ee...."), L(14, "...bb.......", ".........mmm")],
  calm: [L(11, "......eee..."), L(13, ".....bb.....", "", ".........mmm")],
  surprised: [L(9, "......ee....", "......le....", "......ee....", "......ee...."), L(14, ".........mmm", ".........mMM", ".........mmm")],
  // Lunettes noires : deux verres bleu nuit reliés par un pont d'un pixel, pas une barre.
  cool: [L(10, "......nnnnnn", "......nlnn..", ".......nn..."), L(14, "...bb.......", ".........mmm")],
};
const ACC: Record<string, { back?: Layer; front?: Layer }> = {
  none: {},
  glasses: { front: L(9, "......aaaa..", "......a..a..", "......a..aaa", "......a..a..", ".......aa...") },
  headphones: {
    front: L(2, "......aaaaaa", ".....aa.....", "....aa......", "....aa......", "............", "...aaaa.....", "...aAAa.....", "...aAAa.....", "...aAAa.....", "...aAAa.....", "...aAAa.....", "...aaaa....."),
  },
  cap: { front: L(1, ".......aaaaa", "....aaaaaaaa", "...aaaaaaaaa", "...aaaaaaaaa", "..AAAAAAAAAA", "...AAAAAAAAA") },
  crown: { front: L(1, "......a..a.a", "......aaaaaa", "......aAaAaA") },
  antenna: { front: L(0, "..........aa", "..........aa", "...........A", "...........A") },
  mustache: { front: L(13, "........uuuu") },
};

/** Toutes les cartes (pour les tests : chaque rangée fait 12 caractères, ou 24 si elle est entière). */
export const ALL_LAYERS: Layer[] = [
  HEAD,
  BUST,
  ...Object.values(HAIR_BACK),
  ...Object.values(HAIR_FRONT),
  ...Object.values(FACE).flat(),
  ...Object.values(ACC).flatMap((a) => [a.back, a.front]),
].filter((l): l is Layer => !!l);

const pick = <T extends string>(list: readonly T[], v: string | undefined, d: T): T => (list.includes(v as T) ? (v as T) : d);

/** Complète et corrige une spécification venue du serveur (clés absentes ou inconnues : le premier choix). */
export function cleanSpec(raw: unknown): AvatarSpec {
  const r = (raw && typeof raw === "object" ? raw : {}) as Record<string, string>;
  return {
    outfit: pick(OPTIONS.outfit, r.outfit, "amber"),
    skin: pick(OPTIONS.skin, r.skin, "light"),
    hair: pick(OPTIONS.hair, r.hair, "short"),
    hair_color: pick(OPTIONS.hair_color, r.hair_color, "brown"),
    face: pick(OPTIONS.face, r.face, "smile"),
    accessory: pick(OPTIONS.accessory, r.accessory, "none"),
  };
}

function hash(name: string): number {
  let h = 2166136261;
  for (let i = 0; i < name.length; i++) h = Math.imul(h ^ name.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** Un personnage par défaut, toujours le même pour un nom : chaque agent a un visage avant d'en choisir un. */
export function defaultSpec(name: string): AvatarSpec {
  let h = hash(name || "default");
  const next = (n: number) => {
    h = Math.imul(h ^ (h >>> 15), 2246822519) >>> 0;
    return h % n;
  };
  const spec = {} as Record<string, string>;
  for (const k of PARTS) {
    const list = OPTIONS[k] as readonly string[];
    // Peaux vertes/bleues et accessoires : rares par défaut (on peut les choisir).
    const pool = k === "skin" ? list.slice(0, 6) : k === "accessory" ? [...list.slice(0, 1), ...list] : list;
    spec[k] = pool[next(pool.length)]!;
  }
  return cleanSpec(spec);
}

/** Un personnage au hasard (bouton « Aléatoire »). */
export function randomSpec(rand: () => number = Math.random): AvatarSpec {
  const spec = {} as Record<string, string>;
  for (const k of PARTS) {
    const list = OPTIONS[k] as readonly string[];
    const pool = k === "skin" ? list.slice(0, 6) : list;
    spec[k] = pool[Math.floor(rand() * pool.length)]!;
  }
  return cleanSpec(spec);
}

function shade(hex: string, k: number): string {
  const n = parseInt(hex.slice(1), 16);
  const ch = (sh: number) => Math.max(0, Math.min(255, Math.round(((n >> sh) & 255) * k)));
  return `#${[16, 8, 0].map((sh) => ch(sh).toString(16).padStart(2, "0")).join("")}`;
}
const darker = (hex: string) => shade(hex, 0.72);
const lighter = (hex: string) => {
  const n = parseInt(hex.slice(1), 16);
  const ch = (sh: number) => Math.round(((n >> sh) & 255) + (255 - ((n >> sh) & 255)) * 0.28);
  return `#${[16, 8, 0].map((sh) => ch(sh).toString(16).padStart(2, "0")).join("")}`;
};
const mix = (a: string, b: string, t: number) => {
  const x = parseInt(a.slice(1), 16);
  const y = parseInt(b.slice(1), 16);
  const ch = (sh: number) => Math.round(((x >> sh) & 255) * (1 - t) + ((y >> sh) & 255) * t);
  return `#${[16, 8, 0].map((sh) => ch(sh).toString(16).padStart(2, "0")).join("")}`;
};

export type Pixel = { x: number; y: number; c: string };

/** Le fond doux d'un avatar : la couleur de la tenue, à l'aplat (posée en transparence par le composant). */
export const backdrop = (spec: AvatarSpec): string => OUTFIT[spec.outfit]!;

/** Les pixels peints (hors vide), dans l'ordre de lecture. */
export function pixels(spec: AvatarSpec): Pixel[] {
  const grid: string[][] = Array.from({ length: GRID }, () => Array<string>(GRID).fill("."));
  const paint = (l: Layer | undefined) => {
    if (!l) return;
    l.rows.forEach((row, i) => {
      const y = l.y + i;
      if (y < 0 || y >= GRID || !row) return;
      const full = row.length === GRID / 2 ? row + [...row].reverse().join("") : row;
      for (let x = 0; x < GRID; x++) if (full[x] && full[x] !== ".") grid[y]![x] = full[x]!;
    });
  };
  paint(HAIR_BACK[spec.hair]);
  paint(BUST);
  paint(HEAD);
  for (const f of FACE[spec.face] ?? []) paint(f);
  paint(HAIR_FRONT[spec.hair]);
  const acc = ACC[spec.accessory];
  paint(acc?.back);
  paint(acc?.front);

  const outfit = OUTFIT[spec.outfit]!;
  const skin = SKIN[spec.skin]!;
  const hair = spec.hair === "none" ? skin : HAIR[spec.hair_color]!;
  const accent = ACCESSORY[spec.accessory] ?? "";
  const colors: Record<string, string> = {
    s: skin,
    S: shade(skin, 0.86),
    b: mix(skin, "#ff6f8f", 0.38),
    c: outfit,
    C: darker(outfit),
    h: hair,
    H: shade(hair, 0.76),
    g: lighter(hair),
    u: HAIR[spec.hair_color]!,
    e: INK,
    m: INK,
    n: "#2f3a5c",
    l: "#ffffff",
    M: "#e0566a",
    a: accent || INK,
    A: accent ? darker(accent) : INK,
  };
  const at = (x: number, y: number) => (x >= 0 && y >= 0 && x < GRID && y < GRID ? grid[y]![x]! : ".");
  const filled = (x: number, y: number) => at(x, y) !== ".";
  const out: Pixel[] = [];
  for (let y = 0; y < GRID; y++) {
    for (let x = 0; x < GRID; x++) {
      const r = at(x, y);
      if (r !== ".") {
        // Le bord latéral de la peau et de la tenue est un ton plus sombre : un volume, sans lumière d'un côté.
        const edge = !filled(x - 1, y) || !filled(x + 1, y);
        const c = edge && r === "s" ? colors.S! : edge && r === "c" ? colors.C! : (colors[r] ?? INK);
        out.push({ x, y, c });
        continue;
      }
      // Le contour prend la teinte sombre du pixel voisin (et non un trait noir uniforme) : plus doux.
      const nb = [at(x, y + 1), at(x, y - 1), at(x - 1, y), at(x + 1, y)].find((n) => n !== ".");
      if (nb) out.push({ x, y, c: shade(nb === "e" || nb === "m" || nb === "l" || nb === "n" ? INK : (colors[nb] ?? INK), 0.42) });
    }
  }
  return out;
}
