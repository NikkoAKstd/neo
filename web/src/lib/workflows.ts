import { tr } from "@/lib/i18n";

/** Une tâche d'un graphe de sous-agents, telle que `workflow.list` la rend. */
export type WorkflowTask = { id: string; needs: string[]; status: string; attempts: number; verified: boolean; error: string | null };

export type Workflow = { run_id: string; title: string; status: string; seconds: number; tokens: number; note: string | null; tasks: WorkflowTask[] };

const obj = (v: unknown): Record<string, unknown> => (v && typeof v === "object" ? (v as Record<string, unknown>) : {});
const str = (v: unknown): string => (typeof v === "string" ? v : "");
const num = (v: unknown): number => (typeof v === "number" ? v : 0);

export function readWorkflow(v: unknown): Workflow | null {
  const o = obj(v);
  if (!str(o.run_id) || !str(o.status) || !Array.isArray(o.tasks)) return null;
  return {
    run_id: str(o.run_id),
    title: str(o.title),
    status: str(o.status),
    seconds: num(o.seconds),
    tokens: num(o.tokens),
    note: str(o.note) || null,
    tasks: o.tasks.map((t) => {
      const x = obj(t);
      return {
        id: str(x.id),
        needs: Array.isArray(x.needs) ? x.needs.map(str).filter(Boolean) : [],
        status: str(x.status),
        attempts: num(x.attempts),
        verified: x.verified === true,
        error: str(x.error) || null,
      };
    }),
  };
}

/** Un passage du graphe : ce qu'un même processus de neo en a fait, tel que `trace.timeline` le rend. */
export type Passage = { start: number; seconds: number | null; status: string; restarted: boolean; lost: string | null };

/** Les passages du graphe `run`, dans l'ordre ; vide : aucune trace n'en est connue. */
export function readPassages(v: unknown, run: string): Passage[] {
  const all = obj(v).segments;
  if (!Array.isArray(all)) return [];
  return all
    .map(obj)
    .filter((s) => s.kind === "workflow" && s.work_id === run)
    .map((s) => {
      const before = str(obj(s.before).state);
      return {
        start: num(s.start_us) / 1000,
        seconds: typeof s.duration_us === "number" ? s.duration_us / 1e6 : null,
        status: str(s.status),
        restarted: s.after_restart === true,
        lost: before && before !== "linked" ? before : null,
      };
    });
}

export function passageLabel(status: string): string {
  switch (status) {
    case "ok":
      return tr("terminé");
    case "error":
      return tr("en échec");
    default:
      return workflowStatusLabel(status);
  }
}

/** Les tâches par étage : chacune après tout ce qu'elle attend. */
export function stages(tasks: WorkflowTask[]): WorkflowTask[][] {
  const byId = new Map(tasks.map((t) => [t.id, t]));
  const depth = new Map<string, number>();
  const of = (t: WorkflowTask, seen: Set<string>): number => {
    const known = depth.get(t.id);
    if (known !== undefined) return known;
    if (seen.has(t.id)) return 0;
    seen.add(t.id);
    const d = t.needs.reduce((max, id) => {
      const before = byId.get(id);
      return before ? Math.max(max, of(before, seen) + 1) : max;
    }, 0);
    depth.set(t.id, d);
    return d;
  };
  const out: WorkflowTask[][] = [];
  for (const t of tasks) (out[of(t, new Set())] ??= []).push(t);
  return out.filter(Boolean);
}

/** Ce qui reste à faire peut repartir. */
export const resumable = (w: Workflow): boolean => w.status !== "running" && w.status !== "completed";

export function workflowStatusLabel(status: string): string {
  switch (status) {
    case "pending":
      return tr("en attente");
    case "running":
      return tr("en cours");
    case "completed":
      return tr("terminé");
    case "failed":
      return tr("en échec");
    case "skipped":
      return tr("pas lancé");
    case "cancelled":
      return tr("annulé");
    case "interrupted":
      return tr("interrompu");
    default:
      return status;
  }
}
