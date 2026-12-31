import type { Owned } from "./taskOwner";
import { tr } from "@/lib/i18n";
// Tableau Kanban : REST /api/plugins/kanban/* (crates/server/src/rest/kanban.rs).

import { apiFetch, apiJson } from "./api";

export const COLUMNS = ["triage", "todo", "scheduled", "ready", "running", "blocked", "review", "done"] as const;
export const COLUMN_LABEL: Record<string, string> = {
  triage: tr("À trier"),
  todo: tr("À faire"),
  scheduled: tr("Programmé"),
  ready: tr("Prêt"),
  running: tr("En cours"),
  blocked: tr("Bloqué"),
  review: tr("À relire"),
  done: tr("Terminé"),
  archived: tr("Archivé"),
};

export type Task = Owned & {
  id: string;
  title: string;
  body: string | null;
  status: string;
  assignee: string | null;
  priority: number;
  created_at: number;
  latest_summary: string | null;
  comment_count: number;
  link_counts: { parents: number; children: number };
  progress?: { done: number; total: number };
  block_reason: string | null;
  last_failure_error: string | null;
  result: string | null;
  due?: number | null;
  labels?: string[];
};
export type Board = { slug: string; name: string; description?: string; icon?: string | null; archived?: boolean };
export type Column = { name: string; tasks: Task[] };
export type BoardView = { columns: Column[]; assignees: string[]; board: string };
export type TaskDetail = {
  task: Task;
  comments: Array<{ id: number; author: string; body: string; created_at: number }>;
  events: Array<{ id: number; kind: string; created_at: number }>;
  links: { parents: string[]; children: string[] };
  runs: Array<{ id: number; profile: string; status: string; outcome: string | null; summary: string | null; error: string | null }>;
};

const base = "/api/plugins/kanban";
const j = { "Content-Type": "application/json" };
const q = (board: string) => `board=${encodeURIComponent(board)}`;

export const listBoards = () => apiJson<{ boards: Board[]; current: string }>(`${base}/boards`);
export const loadBoard = (board: string) => apiJson<BoardView>(`${base}/board?${q(board)}`);
export const createTask = (board: string, b: { title: string; body?: string; assignee?: string; priority?: number; triage?: boolean; parents?: string[]; labels?: string[]; due?: number }) =>
  apiJson<{ task: Task; warning?: string }>(`${base}/tasks?${q(board)}`, { method: "POST", headers: j, body: JSON.stringify(b) });
export const patchTask = (id: string, b: Record<string, unknown>) =>
  apiJson<{ task: Task }>(`${base}/tasks/${encodeURIComponent(id)}`, { method: "PATCH", headers: j, body: JSON.stringify(b) });
export const deleteTask = (id: string) => apiJson(`${base}/tasks/${encodeURIComponent(id)}`, { method: "DELETE" });
export const reclaimTask = (id: string) => apiJson(`${base}/tasks/${encodeURIComponent(id)}/reclaim`, { method: "POST", headers: j, body: "{}" });
export const taskDetail = (id: string) => apiJson<TaskDetail>(`${base}/tasks/${encodeURIComponent(id)}`);
export const addComment = (id: string, body: string) =>
  apiJson(`${base}/tasks/${encodeURIComponent(id)}/comments`, { method: "POST", headers: j, body: JSON.stringify({ author: "web", body }) });
export const dispatchNow = () => apiJson(`${base}/dispatch`, { method: "POST", headers: j, body: "{}" });
export const createBoard = (slug: string, name: string) =>
  apiJson(`${base}/boards`, { method: "POST", headers: j, body: JSON.stringify({ slug, name, switch: true }) });

export const addLink = (parent: string, child: string) =>
  apiJson<{ ok: boolean; gated: boolean }>(`${base}/links`, { method: "POST", headers: j, body: JSON.stringify({ parent_id: parent, child_id: child }) });
export const removeLink = (parent: string, child: string) =>
  apiJson(`${base}/links?parent_id=${encodeURIComponent(parent)}&child_id=${encodeURIComponent(child)}`, { method: "DELETE" });

/** Les titres d'une liste à puces ou une ligne par tâche : sans puce ni doublon, vides écartées, vingt au plus. */
export function splitTitles(text: string): string[] {
  const out: string[] = [];
  for (const raw of text.split("\n")) {
    const t = raw.replace(/^\s*(?:[-*•]|\d+[.)])\s+/, "").trim().slice(0, 200);
    if (t && !out.includes(t)) out.push(t);
  }
  return out.slice(0, 20);
}

const DAYS = ["dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"];
/** Identifiant d'un tableau d'après son nom : « Équipe été » → `equipe-ete`. */
export const boardSlug = (name: string): string => strip(name).replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "tableau";
const strip = (w: string) => w.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();

/** Midi (heure locale) du jour donné, en secondes Unix : une échéance reste sur son jour quel que soit le fuseau du lecteur. */
export const noonOf = (d: Date): number => Math.floor(new Date(d.getFullYear(), d.getMonth(), d.getDate(), 12).getTime() / 1000);

/** Une échéance écrite à la main : `aujourd'hui`, `demain`, un jour de la semaine (le prochain), `2026-12-20` ou `20/12[/2026]`. */
export function parseDue(word: string, now = new Date()): number | null {
  const w = strip(word.trim());
  const at = (y: number, m: number, d: number) => {
    const x = new Date(y, m, d);
    return x.getFullYear() === y && x.getMonth() === m && x.getDate() === d ? noonOf(x) : null;
  };
  if (w === "aujourd'hui" || w === "aujourdhui" || w === "auj") return noonOf(now);
  if (w === "demain") return noonOf(new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1));
  const day = DAYS.indexOf(w);
  if (day >= 0) {
    const ahead = (day - now.getDay() + 7) % 7 || 7;
    return noonOf(new Date(now.getFullYear(), now.getMonth(), now.getDate() + ahead));
  }
  let m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(w);
  if (m) return at(+m[1]!, +m[2]! - 1, +m[3]!);
  m = /^(\d{1,2})\/(\d{1,2})(?:\/(\d{4}))?$/.exec(w);
  if (m) {
    const y = m[3] ? +m[3] : now.getFullYear();
    const r = at(y, +m[2]! - 1, +m[1]!);
    // Sans année, une date déjà passée vise l'an prochain.
    if (r !== null && !m[3] && r < noonOf(now)) return at(y + 1, +m[2]! - 1, +m[1]!);
    return r;
  }
  return null;
}

/** La clé `AAAA-MM-JJ` (heure locale) d'un instant en secondes ou d'une date. */
export function dayKey(t: number | Date): string {
  const d = typeof t === "number" ? new Date(t * 1000) : t;
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

/** Les sept jours (lundi → dimanche) de la semaine qui contient `d`. */
export function weekOf(d: Date): Date[] {
  const monday = new Date(d.getFullYear(), d.getMonth(), d.getDate() - ((d.getDay() + 6) % 7));
  return Array.from({ length: 7 }, (_, i) => new Date(monday.getFullYear(), monday.getMonth(), monday.getDate() + i));
}

/** Les 42 cases (six semaines, lundi en premier) de la grille du mois de `d`. */
export function monthGrid(d: Date): Date[] {
  const first = weekOf(new Date(d.getFullYear(), d.getMonth(), 1))[0]!;
  return Array.from({ length: 42 }, (_, i) => new Date(first.getFullYear(), first.getMonth(), first.getDate() + i));
}

/** Saisie rapide : `Titre !! @agent #étiquette ^vendredi`. `!` à `!!!` : priorité 1 à 3 ; `@nom` : l'agent s'il existe ;
 * `#mot` : une étiquette ; `^jour` : l'échéance (voir `parseDue`). Un mot non reconnu reste dans le titre. */
export function parseQuick(text: string, agents: string[], now = new Date()): { title: string; priority: number; assignee?: string; labels?: string[]; due?: number } {
  let priority = 0;
  let assignee: string | undefined;
  let due: number | undefined;
  const labels: string[] = [];
  const words = text.trim().split(/\s+/).filter((w) => {
    if (/^!{1,3}$/.test(w)) {
      priority = w.length;
      return false;
    }
    if (w.startsWith("@") && !assignee && agents.includes(w.slice(1))) {
      assignee = w.slice(1);
      return false;
    }
    if (/^#[^#\s,]{1,30}$/.test(w)) {
      const l = w.slice(1).toLowerCase();
      if (!labels.includes(l)) labels.push(l);
      return false;
    }
    if (w.startsWith("^") && due === undefined) {
      const d = parseDue(w.slice(1), now);
      if (d !== null) {
        due = d;
        return false;
      }
    }
    return true;
  });
  return { title: words.join(" "), priority, ...(assignee ? { assignee } : {}), ...(labels.length ? { labels } : {}), ...(due !== undefined ? { due } : {}) };
}

// ---- Outils d'une tâche : IA (spécifier, décomposer, estimer), réassignation, pièces jointes, journal, exécutions

export type AiOutcome = { ok: boolean; reason?: string | null; new_title?: string | null; fanout?: number; child_ids?: string[] };
const post = (path: string, b: unknown = {}) => apiJson<AiOutcome>(`${base}${path}`, { method: "POST", headers: j, body: JSON.stringify(b) });
/** Le modèle écrit le cahier des charges d'une tâche à trier. `ok: false` n'est pas une erreur HTTP : `reason` se montre tel quel. */
export const specifyTask = (id: string) => post(`/tasks/${encodeURIComponent(id)}/specify`, { author: "web" });
/** Le modèle découpe une tâche à trier en un graphe de tâches. */
export const decomposeTask = (id: string) => post(`/tasks/${encodeURIComponent(id)}/decompose`, { author: "web" });
export type Estimate = { ok: boolean; reason?: string | null; est_tokens?: number | null; complexity?: "S" | "M" | "L" | null; rationale?: string | null; model?: string | null };
export const estimateTask = (id: string) => apiJson<Estimate>(`${base}/tasks/${encodeURIComponent(id)}/estimate`, { method: "POST", headers: j, body: "{}" });
export const reassignTask = (id: string, profile: string, reclaimFirst: boolean) =>
  apiJson(`${base}/tasks/${encodeURIComponent(id)}/reassign`, { method: "POST", headers: j, body: JSON.stringify({ profile, reclaim_first: reclaimFirst }) });

export type Attachment = { id: number | string; filename: string; content_type: string | null; size: number; uploaded_by: string | null; created_at: number };
export const taskAttachments = async (id: string) => (await apiJson<{ attachments: Attachment[] }>(`${base}/tasks/${encodeURIComponent(id)}/attachments`)).attachments;
export const uploadAttachment = (id: string, file: File) =>
  apiJson(`${base}/tasks/${encodeURIComponent(id)}/attachments?filename=${encodeURIComponent(file.name)}`, { method: "POST", headers: { "Content-Type": file.type || "application/octet-stream" }, body: file });
export const removeAttachment = (id: number | string) => apiJson(`${base}/attachments/${encodeURIComponent(String(id))}`, { method: "DELETE" });
/** Télécharge une pièce jointe (récupérée avec le jeton, enregistrée sous son nom). */
export async function downloadAttachment(a: Attachment): Promise<void> {
  const res = await apiFetch(`${base}/attachments/${encodeURIComponent(String(a.id))}`);
  if (!res.ok) throw new Error(tr("Téléchargement impossible (HTTP {0}).", res.status));
  const url = URL.createObjectURL(await res.blob());
  const el = document.createElement("a");
  el.href = url;
  el.download = a.filename;
  document.body.appendChild(el);
  el.click();
  el.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
export const taskLog = (id: string, tail = 20000) => apiJson<{ exists: boolean; size_bytes: number; content: string; truncated: boolean }>(`${base}/tasks/${encodeURIComponent(id)}/log?tail=${tail}`);
export const runInspect = (run: number) => apiJson<{ run_id: number; alive: boolean; status?: string; reason?: string | null; last_heartbeat_at?: number | null }>(`${base}/runs/${run}/inspect`);
export const runTerminate = (run: number, reason?: string) => apiJson(`${base}/runs/${run}/terminate`, { method: "POST", headers: j, body: JSON.stringify({ reason }) });

// ---- Outils du tableau : chiffres, alertes, orchestration, archive, export / import

export type BoardStats = { by_status: Record<string, number>; by_assignee: Record<string, Record<string, number>>; oldest_ready_age_seconds: number | null };
export const boardStats = (board: string) => apiJson<BoardStats>(`${base}/stats?${q(board)}`);
export type Diagnostic = { kind: string; severity: string; title: string; detail: string };
export type DiagnosticRow = { task_id: string; task_title: string; task_status: string; task_assignee: string | null; diagnostics: Diagnostic[] };
export const boardDiagnostics = (board: string) => apiJson<{ diagnostics: DiagnosticRow[]; count: number }>(`${base}/diagnostics?${q(board)}`);
export type Worker = { run_id: number; task_id: string; task_title: string; profile: string; started_at: number; last_heartbeat_at: number | null };
export const activeWorkers = (board: string) => apiJson<{ workers: Worker[]; count: number }>(`${base}/workers/active?${q(board)}`);
export type Orchestration = { orchestrator_profile: string; default_assignee: string; auto_decompose: boolean; auto_promote_children: boolean; resolved_orchestrator_profile: string; resolved_default_assignee: string };
export const getOrchestration = () => apiJson<Orchestration>(`${base}/orchestration`);
export const putOrchestration = (b: Partial<Pick<Orchestration, "orchestrator_profile" | "default_assignee" | "auto_decompose" | "auto_promote_children">>) =>
  apiJson<Orchestration>(`${base}/orchestration`, { method: "PUT", headers: j, body: JSON.stringify(b) });
export const updateBoard = (slug: string, b: { name?: string; description?: string }) => apiJson(`${base}/boards/${encodeURIComponent(slug)}`, { method: "PATCH", headers: j, body: JSON.stringify(b) });
export const archiveBoard = (slug: string) => apiJson(`${base}/boards/${encodeURIComponent(slug)}`, { method: "DELETE" });
export const exportBoard = (slug: string) => apiJson<{ board: string; archive: string; size: number; data?: unknown }>(`${base}/boards/${encodeURIComponent(slug)}/export`, { method: "POST", headers: j, body: JSON.stringify({ inline: true }) });
export const importBoard = (data: unknown, slug?: string) => apiJson<{ board: string }>(`${base}/boards/import`, { method: "POST", headers: j, body: JSON.stringify({ data, slug, switch: true }) });
export const describeAuto = (profile: string, overwrite = false) => apiJson<{ ok: boolean; reason?: string | null; description?: string | null }>(`${base}/profiles/${encodeURIComponent(profile)}/describe-auto`, { method: "POST", headers: j, body: JSON.stringify({ overwrite }) });
export const setProfileDescription = (profile: string, description: string) => apiJson(`${base}/profiles/${encodeURIComponent(profile)}`, { method: "PATCH", headers: j, body: JSON.stringify({ description }) });
