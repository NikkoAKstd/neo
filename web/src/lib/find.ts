// Recherche dans la conversation : correspondances insensibles à la casse et aux accents, sur le texte tel qu'il
// s'affiche. Les indices rendus sont ceux du texte d'origine (la normalisation garde un caractère pour un
// caractère). Pures, testées dans find.test.ts.

const fold1 = (c: string): string => {
  const d = c.normalize("NFD");
  const base = d.length > 0 ? d[0]! : c;
  const low = base.toLowerCase();
  return low.length === 1 ? low : c.toLowerCase().slice(0, 1) || c;
};

export const foldText = (s: string): string => Array.from({ length: s.length }, (_, i) => fold1(s[i]!)).join("");

/** Débuts des occurrences de `query` dans `text` (chevauchements exclus). Requête vide ou trop courte : aucune. */
export function findMatches(text: string, query: string, min = 2): number[] {
  const q = foldText(query.trim());
  if (q.length < min) return [];
  const t = foldText(text);
  const out: number[] = [];
  for (let i = t.indexOf(q); i >= 0; i = t.indexOf(q, i + q.length)) out.push(i);
  return out;
}
