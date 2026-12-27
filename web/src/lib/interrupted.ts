import { tr } from "@/lib/i18n";

/** Un appel d'outil d'un tour coupé, tel que `run.list` et `session.resume` le rendent (jamais ses arguments). */
export type RunStep = { step: number; tool: string; status: string; read_only: boolean; note?: string | null };

/** Le dernier tour d'une conversation, coupé par un redémarrage ou un plantage, qui attend une personne. */
export type InterruptedRun = { run_id: string; status: "interrupted" | "needs_reconciliation"; steps: RunStep[] };

export function interruptedRun(v: unknown): InterruptedRun | null {
  const o = v && typeof v === "object" ? (v as Record<string, unknown>) : {};
  if (typeof o.run_id !== "string" || (o.status !== "interrupted" && o.status !== "needs_reconciliation")) return null;
  return { run_id: o.run_id, status: o.status, steps: Array.isArray(o.steps) ? (o.steps as RunStep[]) : [] };
}

/** Des appels dont personne ne sait s'ils ont eu lieu : on ne reprend pas avant de l'avoir dit. */
export const unknownSteps = (run: InterruptedRun): RunStep[] => run.steps.filter((s) => s.status === "unknown_outcome");

export function stepLabel(status: string): string {
  switch (status) {
    case "succeeded":
      return tr("terminé");
    case "failed":
      return tr("en échec");
    case "not_run":
      return tr("jamais lancé");
    case "interrupted":
      return tr("coupé (lecture seule)");
    case "unknown_outcome":
      return tr("résultat inconnu");
    case "reconciled_done":
      return tr("a eu lieu, selon vous");
    case "reconciled_not_done":
      return tr("n'a pas eu lieu, selon vous");
    default:
      return status;
  }
}
