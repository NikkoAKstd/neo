// Palette de commandes : filtrage par sous-séquence, classé par qualité de correspondance.
// Fonctions pures, testées dans palette.test.ts.

export type Entry = {
  id: string;
  label: string;
  /** Texte secondaire (le groupe, la date…) : cherché aussi, mais pesé moins. */
  hint?: string;
  group: string;
};

const fold = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/**
 * Note d'une requête sur un texte : 0 = pas de correspondance. Mieux vaut un préfixe de mot, puis une
 * sous-chaîne, puis une sous-séquence (« nvc » trouve « Nouvelle conversation »). Insensible aux accents.
 */
export function score(query: string, text: string): number {
  const q = fold(query).trim();
  if (!q) return 1;
  const t = fold(text);
  if (t === q) return 100;
  if (t.startsWith(q)) return 80;
  const at = t.indexOf(q);
  if (at >= 0) return t[at - 1] === " " || t[at - 1] === "-" || t[at - 1] === "/" ? 60 : 40;
  let i = 0;
  let gaps = 0;
  let last = -1;
  for (const c of q.replace(/\s+/g, "")) {
    i = t.indexOf(c, i);
    if (i < 0) return 0;
    if (last >= 0 && i > last + 1) gaps++;
    last = i++;
  }
  return Math.max(1, 20 - gaps);
}

function graded<T extends Entry>(entries: T[], query: string): { e: T; s: number }[] {
  return entries
    .map((e, i) => ({ e, i, s: Math.max(score(query, e.label), score(query, `${e.group} ${e.hint ?? ""} ${e.label}`) * 0.5) }))
    .filter((x) => x.s > 0)
    .sort((a, b) => b.s - a.s || a.i - b.i);
}

/** Entrées qui correspondent, meilleures d'abord ; à égalité, l'ordre d'origine (stable). */
export function rank<T extends Entry>(entries: T[], query: string): T[] {
  return query.trim() ? graded(entries, query).map((x) => x.e) : entries;
}

/** Une correspondance de lettres éparses vaut au plus cela (`score`). */
const LOOSE = 20;

/**
 * Les entrées et ce que la recherche a trouvé : d'abord les entrées qui contiennent la requête, puis les résultats, dans
 * leur ordre, puis les lettres éparses. Un élément trouvé des deux côtés ne sort qu'une fois, avec son extrait.
 */
export function withFound<T extends Entry>(entries: T[], found: T[], query: string, max = 40): T[] {
  if (!query.trim()) return entries.slice(0, max);
  const ids = new Set(found.map((f) => f.id));
  const own = graded(entries.filter((e) => !ids.has(e.id)), query).slice(0, max);
  const pick = (sure: boolean) => own.filter((x) => x.s > LOOSE === sure).map((x) => x.e);
  return [...byGroup(pick(true)), ...found, ...byGroup(pick(false))];
}

/** Chaque groupe d'un seul tenant (un seul titre), dans l'ordre de sa meilleure entrée ; l'ordre interne est gardé. */
export function byGroup<T extends Entry>(entries: T[]): T[] {
  const groups = new Map<string, T[]>();
  for (const e of entries) groups.set(e.group, [...(groups.get(e.group) ?? []), e]);
  return [...groups.values()].flat();
}
