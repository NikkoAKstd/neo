// Les sous-agents que l'agent lance avec `delegate_task` : ce que le serveur en dit (`subagent.tasks`, les événements
// `subagent.*`) et ce que chacun fait (`subagent.steps`). Fonctions pures, testées dans subagents.test.ts.

import type { Item } from "./conversation";

export type SubStatus = "running" | "completed" | "failed" | "error" | "timeout" | "interrupted";
export type SubTask = {
  id: string;
  goal: string;
  status: SubStatus;
  toolCount: number;
  lastTool?: string;
  /** Millisecondes. */
  startedAt: number;
  endedAt?: number;
  /** Son compte rendu, une fois terminé. */
  summary?: string;
};
export type SubStep =
  | { kind: "text"; text: string }
  | { kind: "told"; text: string }
  | { kind: "tool"; id: string; name: string; context?: string; args?: unknown; status: "running" | "done" | "lost"; result?: unknown; seconds?: number };
export type StepsPage = { found: boolean; task?: unknown; epoch: string; from: number; total: number; steps: SubStep[] };

const KNOWN: SubStatus[] = ["running", "completed", "failed", "error", "timeout", "interrupted"];
const status = (v: unknown): SubStatus => (KNOWN.includes(v as SubStatus) ? (v as SubStatus) : "error");
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined);
const text = (v: unknown): string | undefined => (typeof v === "string" && v !== "" ? v : undefined);
type Raw = Record<string, unknown>;

/** Les agents d'une dispersion ou d'un graphe ont déjà leur propre panneau. */
const elsewhere = (delegation: unknown): boolean => typeof delegation === "string" && /^(fan|wf)_/.test(delegation);

/** Une tâche de `subagent.tasks` ou de `subagent.steps`, ou `null` si elle n'est pas à montrer ici. */
export function readTask(v: unknown): SubTask | null {
  const r = (v ?? {}) as Raw;
  const id = text(r.subagent_id);
  if (!id || elsewhere(r.delegation_id)) return null;
  return { id, goal: text(r.goal) ?? "", status: status(r.status), toolCount: num(r.tool_count) ?? 0, startedAt: num(r.started_at) ?? 0, endedAt: num(r.ended_at), summary: text(r.summary) };
}

/** Les tâches relues : celles qui ont bougé depuis gardent leur dernier outil. */
export function mergeTasks(before: SubTask[], read: SubTask[]): SubTask[] {
  const old = new Map(before.map((t) => [t.id, t]));
  const merged = read.map((t) => ({ ...t, lastTool: old.get(t.id)?.lastTool }));
  const seen = new Set(read.map((t) => t.id));
  return [...before.filter((t) => !seen.has(t.id)), ...merged].sort((a, b) => b.startedAt - a.startedAt);
}

/** Ce qu'un événement `subagent.*` change à la liste ; la liste elle-même s'il ne change rien. */
export function onSubagentEvent(tasks: SubTask[], type: string, p: Raw, now: number): SubTask[] {
  const id = text(p.subagent_id);
  if (!id || elsewhere(p.delegation_id)) return tasks;
  const i = tasks.findIndex((t) => t.id === id);
  const known = tasks[i];
  const put = (t: SubTask) => (i < 0 ? [t, ...tasks] : tasks.map((x, j) => (j === i ? t : x)));
  const base: SubTask = known ?? { id, goal: text(p.goal) ?? "", status: "running", toolCount: 0, startedAt: now };
  const toolCount = num(p.tool_count) ?? base.toolCount;
  switch (type) {
    case "subagent.start":
      return known ? tasks : put(base);
    case "subagent.tool":
      return put({ ...base, toolCount, lastTool: text(p.tool_name) ?? base.lastTool });
    case "subagent.complete":
      return put({ ...base, toolCount, status: status(p.status), endedAt: now, summary: text(p.summary) });
    default:
      return tasks;
  }
}

/** Les étapes lues jusqu'ici, avec la page reçue à la suite (ou à la place, si le travail est reparti de zéro). */
export function addPage(steps: SubStep[], page: StepsPage): SubStep[] {
  return [...steps.slice(0, page.from), ...page.steps];
}

/** D'où relire : le premier appel encore en cours (son résultat manque), sinon la fin. */
export function nextFrom(steps: SubStep[]): number {
  const i = steps.findIndex((s) => s.kind === "tool" && s.status === "running");
  return i < 0 ? steps.length : i;
}

const failed = (r: unknown): boolean => {
  const o = (r ?? {}) as Raw;
  return !!text(o.error) || (typeof o.exit_code === "number" && o.exit_code !== 0);
};

/** Les étapes, comme les lignes d'une conversation : mêmes textes, mêmes cartes d'outils. */
export function stepItems(steps: SubStep[]): Item[] {
  return steps.map((s, i): Item => {
    const id = i + 1;
    if (s.kind === "told") return { kind: "user", id, text: s.text };
    if (s.kind === "text") return { kind: "assistant", id, text: s.text, reasoning: "", streaming: false };
    return {
      kind: "tool",
      id,
      toolId: s.id,
      name: s.name || "tool",
      context: s.context ?? "",
      args: s.args,
      status: s.status === "running" ? "running" : s.status === "lost" || failed(s.result) ? "error" : "ok",
      result: s.result,
      durationS: s.seconds,
    };
  });
}
