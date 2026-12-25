// Conversation vocale, sans React : entendre la fin d'une phrase, et découper une réponse en phrases à dire pendant
// qu'elle s'écrit.

/** Entre deux mesures du micro (ms). */
export const TICK = 50;

/**
 * Entend quand la personne commence et finit de parler, d'après le niveau du micro (0 à 1). Le bruit de fond est suivi en
 * continu : une ventilation ou une voiture ne compte pas pour une voix.
 */
export class Ear {
  private floor = 0.005;
  private loud = 0;
  private quiet = 0;
  private spoke = 0;
  speaking = false;

  constructor(
    /** Silence qui clôt la phrase (ms). */
    private readonly pause = 1300,
    private readonly longest = 120_000,
  ) {}

  feed(level: number, ms = TICK): "start" | "end" | null {
    const voice = level > Math.max(0.012, this.floor * 3);
    if (!this.speaking) {
      // Le bruit monte lentement et redescend vite : le début d'une phrase ne le relève pas.
      this.floor += (level - this.floor) * (level > this.floor ? 0.02 : 0.2);
      this.loud = voice ? this.loud + ms : 0;
      if (this.loud < 150) return null;
      this.speaking = true;
      this.quiet = 0;
      this.spoke = this.loud;
      return "start";
    }
    this.quiet = voice ? 0 : this.quiet + ms;
    this.spoke += ms;
    if (this.quiet < this.pause && this.spoke < this.longest) return null;
    this.speaking = false;
    this.loud = 0;
    return "end";
  }
}

/** Le niveau (moyenne quadratique) d'un instant de son. */
export function level(samples: Float32Array): number {
  let sum = 0;
  for (const s of samples) sum += s * s;
  return samples.length ? Math.sqrt(sum / samples.length) : 0;
}

/** Ce qu'on dit d'un morceau de Markdown : sans signes, adresses, tableaux ni images. */
export function speakable(md: string): string {
  return md
    .replace(/!\[[^\]]*\]\([^)]*\)/g, " ")
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/https?:\/\/([^\s/)]+)[^\s)]*/g, "$1")
    .split("\n")
    .filter((l) => !/^\s*\|.*\|\s*$/.test(l) && !/^\s*([-*_]\s*){3,}$/.test(l))
    .map((l) => l.replace(/^\s*(#{1,6}|>|[-*+]|\d+[.)])\s+/, "").replace(/^\[[ xX]\]\s+/, ""))
    .join(" ")
    .replace(/[*_~`#|]+/g, "")
    .replace(/\p{Extended_Pictographic}/gu, "")
    .replace(/\s+/g, " ")
    .trim();
}

/** Longueur visée d'un morceau : assez pour une intonation naturelle, assez peu pour commencer vite. */
const PIECE = 60;

/**
 * Les phrases finies de `raw` à partir de `from`, prêtes à dire, et où reprendre. Un bloc de code n'est jamais dit ; tant
 * qu'il n'est pas fermé, on attend. `done` : plus rien ne viendra, le reste est dit aussi.
 */
export function sayable(raw: string, from: number, done: boolean): { say: string[]; at: number } {
  const say: string[] = [];
  let at = from;
  let start = from;
  const flush = (end: number) => {
    const t = speakable(raw.slice(start, end));
    if (/[\p{L}\p{N}]/u.test(t)) say.push(t);
    start = at = end;
  };
  let i = from;
  while (i < raw.length) {
    const lineStart = i === 0 || raw[i - 1] === "\n";
    const fence = lineStart ? /^[ \t]*(```+|~~~+)/.exec(raw.slice(i, i + 40)) : null;
    if (fence) {
      flush(i);
      const mark = fence[1]!;
      const close = new RegExp(`\\n[ \\t]*${mark[0] === "`" ? "`" : "~"}{${mark.length},}[ \\t]*(\\n|$)`).exec(raw.slice(i + fence[0].length));
      if (!close) {
        if (done) start = at = raw.length;
        return { say, at };
      }
      i += fence[0].length + close.index + close[0].length;
      start = at = i;
      continue;
    }
    const next = raw[i + 1];
    const c = raw[i]!;
    const stop = (/[.!?…]/.test(c) && next !== undefined && /\s/.test(next)) || c === "\n";
    // « 1. » en tête de ligne n'est pas une fin de phrase.
    const listed = c === "." && /(^|\n)\s*\d+$/.test(raw.slice(start, i));
    i++;
    if (stop && !listed && (i - start >= PIECE || (c === "\n" && next === "\n"))) flush(i);
  }
  if (done) flush(raw.length);
  return { say, at };
}
