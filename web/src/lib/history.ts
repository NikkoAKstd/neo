// L'historique d'un éditeur : défaire, refaire, et une suite de petits gestes sur le même réglage qui ne compte que pour une étape.

type Step<T> = { doc: T; key: string };
export type History<T> = { past: Step<T>[]; cur: Step<T>; next: Step<T>[] };

/** Étapes gardées au plus. */
export const MAX_STEPS = 60;

export const start = <T>(doc: T): History<T> => ({ past: [], cur: { doc, key: "" }, next: [] });

/**
 * Ajoute une étape. Avec une `key` égale à celle de l'étape courante (un curseur que l'on fait glisser, un filtre que l'on
 * change pour un autre), l'étape courante est remplacée ; si l'on revient ainsi au point de départ (`same`), elle disparaît.
 */
export function push<T>(h: History<T>, doc: T, key = "", same: (a: T, b: T) => boolean = Object.is): History<T> {
  const before = key && h.cur.key === key ? h.past.at(-1) : undefined;
  if (before) {
    if (same(before.doc, doc)) return { past: h.past.slice(0, -1), cur: { ...before, key: "" }, next: [] };
    return { past: h.past, cur: { doc, key }, next: [] };
  }
  if (same(h.cur.doc, doc)) return h;
  return { past: [...h.past, h.cur].slice(-MAX_STEPS), cur: { doc, key }, next: [] };
}

/** L'état d'avant le réglage `key` en cours (l'état courant si ce réglage n'est pas la dernière étape). */
export const baseOf = <T>(h: History<T>, key: string): T => (h.cur.key === key && h.past.length ? h.past.at(-1)!.doc : h.cur.doc);

/** Défait une étape. L'étape retrouvée est close : le geste suivant en ouvre une nouvelle. */
export function undo<T>(h: History<T>): History<T> {
  const p = h.past.at(-1);
  return p ? { past: h.past.slice(0, -1), cur: { ...p, key: "" }, next: [h.cur, ...h.next] } : h;
}

export function redo<T>(h: History<T>): History<T> {
  const n = h.next[0];
  return n ? { past: [...h.past, h.cur], cur: { ...n, key: "" }, next: h.next.slice(1) } : h;
}

/** Oublie les étapes les plus anciennes tant que `cost` (mémoire des images qu'elles retiennent) dépasse `max`. */
export function trim<T>(h: History<T>, cost: (docs: T[]) => number, max: number): History<T> {
  let past = h.past;
  while (past.length > 1 && cost([...past, h.cur, ...h.next].map((s) => s.doc)) > max) past = past.slice(1);
  return past === h.past ? h : { ...h, past };
}
