// Validation du plan : la carte que le serveur envoie (`clarify`, qid `plan_review`) quand la session a demandé à
// valider les plans, et la réponse (accepter, modifier, refuser). Le serveur normalise ce qu'on lui renvoie ; ici on
// ne fait que lire la carte, éditer une copie et bâtir la réponse. Pures, testées dans planreview.test.ts.

import { STATUSES, type Status, type Step } from "./plan";

export const REVIEW_QID = "plan_review";

export type Review = { steps: Step[]; first: boolean; total: number };

const isStatus = (s: unknown): s is Status => typeof s === "string" && (STATUSES as readonly string[]).includes(s);

/** Lit la question de la carte (le plan en JSON) ; null si ce n'est pas un plan lisible. */
export function parseReviewQuestion(text: string): Review | null {
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    return null;
  }
  const o = v && typeof v === "object" ? (v as Record<string, unknown>) : null;
  if (!o || !Array.isArray(o.steps)) return null;
  const steps: Step[] = [];
  for (const raw of o.steps) {
    if (!raw || typeof raw !== "object") continue;
    const r = raw as Record<string, unknown>;
    if (typeof r.id !== "string" || typeof r.content !== "string") continue;
    steps.push({ id: r.id, content: r.content, status: isStatus(r.status) ? r.status : "pending", ...(typeof r.parent === "string" && r.parent ? { parent: r.parent } : {}) });
  }
  if (steps.length === 0) return null;
  return { steps, first: o.first === true, total: typeof o.total === "number" ? o.total : steps.length };
}

export type Verdict = { decision: "accept" } | { decision: "edit"; steps: Step[] } | { decision: "reject"; comment?: string };

/** Le texte renvoyé au serveur (l'objet JSON que `parse_verdict` attend). */
export function buildAnswer(v: Verdict): string {
  if (v.decision === "reject") return JSON.stringify({ decision: "reject", ...(v.comment?.trim() ? { comment: v.comment.trim().slice(0, 1000) } : {}) });
  if (v.decision === "edit") return JSON.stringify({ decision: "edit", steps: v.steps.map(({ id, content, status, parent }) => ({ id, content, status, ...(parent ? { parent } : {}) })) });
  return JSON.stringify({ decision: "accept" });
}

// ---- édition d'une copie

export const sameSteps = (a: Step[], b: Step[]): boolean => a.length === b.length && a.every((s, i) => s.id === b[i]!.id && s.content === b[i]!.content && s.status === b[i]!.status && (s.parent ?? "") === (b[i]!.parent ?? ""));

export const editStep = (l: Step[], id: string, content: string): Step[] => l.map((s) => (s.id === id ? { ...s, content } : s));

/** Retire une étape ; ses sous-étapes remontent d'un cran (elles prennent le parent de l'étape retirée). */
export function removeStep(l: Step[], id: string): Step[] {
  const gone = l.find((s) => s.id === id);
  return l.filter((s) => s.id !== id).map((s) => (s.parent === id ? { ...s, ...(gone?.parent ? { parent: gone.parent } : { parent: undefined }) } : s)).map(({ parent, ...rest }) => (parent ? { ...rest, parent } : rest));
}

export function moveStep(l: Step[], id: string, delta: -1 | 1): Step[] {
  const i = l.findIndex((s) => s.id === id);
  const j = i + delta;
  if (i < 0 || j < 0 || j >= l.length) return l;
  const out = [...l];
  [out[i], out[j]] = [out[j]!, out[i]!];
  return out;
}

/** Ajoute une étape en fin de liste, avec un identifiant libre (`u1`, `u2`…) ; texte vide : rien. */
export function addStep(l: Step[], content: string): Step[] {
  const c = content.trim();
  if (!c || l.length >= 256) return l;
  let n = 1;
  while (l.some((s) => s.id === `u${n}`)) n++;
  return [...l, { id: `u${n}`, content: c, status: "pending" }];
}
