// Comparer des modèles : une question, deux ou trois réponses côte à côte (`compare.*` du serveur). Fonctions pures,
// testées dans compare.test.ts.
import { byScore, chatChoices } from "./modelChoices";
import type { ProviderOpt } from "./settings";

export const COMPARE_MIN = 2;
export const COMPARE_MAX = 3;

export type CompareAnswer = {
  model: string;
  text: string;
  status: "running" | "done" | "error";
  error: string | null;
  /** Incomplète : le modèle a atteint sa limite de sortie. */
  cut?: boolean;
  seconds: number;
  input_tokens: number;
  output_tokens: number;
  /** `null` : ni montant facturé, ni prix connu. */
  cost_usd: number | null;
};
export type Compare = { compare_id: string; question: string; answers: CompareAnswer[] };

/** L'état reçu, ou `null` si ce n'en est pas un. */
export function readCompare(p: unknown): Compare | null {
  const c = p as Partial<Compare> | null;
  return c && typeof c.compare_id === "string" && Array.isArray(c.answers) ? (c as Compare) : null;
}

/**
 * Un morceau de réponse. `at` est la longueur du texte qui le précède : un état lu entre-temps contient déjà les premiers
 * morceaux, qui ne sont pas ajoutés deux fois ; après un trou, l'état complet qui clôt la réponse remettra tout d'aplomb.
 */
export function addDelta(c: Compare | null | undefined, p: Record<string, unknown>): Compare | null {
  if (!c) return null;
  const i = Number(p.index);
  const a = c.answers[i];
  if (p.compare_id !== c.compare_id || !a || a.status !== "running" || p.at !== a.text.length) return c;
  return { ...c, answers: c.answers.map((x, k) => (k === i ? { ...x, text: x.text + String(p.text ?? "") } : x)) };
}

/** Une réponse terminée peut remplacer un état plus ancien, jamais l'inverse : un état en retard ne raccourcit rien. */
export function mergeCompare(now: Compare | null | undefined, next: Compare): Compare {
  if (!now || now.compare_id !== next.compare_id) return next;
  return {
    ...next,
    answers: next.answers.map((a, i) => {
      const had = now.answers[i];
      return had && a.status === "running" && (had.status !== "running" || had.text.length > a.text.length) ? had : a;
    }),
  };
}

/** Les modèles qu'on peut comparer : ceux du sélecteur, sans « Auto » (il choisit à votre place). */
export function comparable(providers: ProviderOpt[]): { value: string; label: string }[] {
  // Un modèle servi par un harnais externe ne répond qu'à travers ses propres outils : le serveur refuserait.
  const harness = new Set(providers.flatMap((p) => p.model_details ?? []).filter((d) => d.matrix?.some((m) => m.id === "background" && !m.supported)).map((d) => d.id));
  const all = providers.flatMap(chatChoices).filter((c) => !c.auto && !harness.has(c.value));
  const seen = new Set<string>();
  return byScore(all, (c) => c.score)
    .filter((c) => !seen.has(c.value) && !!seen.add(c.value))
    .map(({ value, label }) => ({ value, label }));
}

/** Les modèles proposés d'emblée : les derniers comparés s'ils existent encore, sinon le modèle courant et le meilleur autre. */
export function firstPicks(models: { value: string }[], current: string, last: string[]): string[] {
  const known = (v: string) => models.some((m) => m.value === v);
  const out = [...new Set(last)].filter(known).slice(0, COMPARE_MAX);
  if (out.length >= COMPARE_MIN) return out;
  return [...new Set([...(known(current) ? [current] : []), ...models.map((m) => m.value)])].slice(0, COMPARE_MIN);
}

/** Le modèle à proposer en plus : le premier qui n'est pas déjà choisi. */
export const nextPick = (models: { value: string }[], picks: string[]): string | undefined => models.find((m) => !picks.includes(m.value))?.value;

const KEY = "neo.compare";
export function lastPicks(store: Pick<Storage, "getItem">): string[] {
  try {
    const v: unknown = JSON.parse(store.getItem(KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}
export function rememberPicks(store: Pick<Storage, "setItem">, picks: string[]): void {
  try {
    store.setItem(KEY, JSON.stringify(picks));
  } catch {
    /* sans stockage, le choix ne survit pas à la page */
  }
}
