import { tr } from "@/lib/i18n";
// Le plan d'une conversation : la liste d'étapes que l'agent tient avec l'outil `todo_list`. Le serveur la garde en
// base mais n'a ni route ni événement pour la lire : on la reconstruit ici, soit depuis le résultat de l'appel (qui
// rend toujours la liste entière), soit en rejouant les arguments (historique rouvert, où le résultat n'est pas rendu).
// Le rejeu suit `crates/server/src/agent_tools/todo.rs` (remplacement ou fusion par id, ordre, parents). Pures,
// testées dans plan.test.ts.

export const TODO_TOOL = "todo_list";
export const STATUSES = ["pending", "in_progress", "completed", "cancelled"] as const;
export type Status = (typeof STATUSES)[number];
export type Step = { id: string; content: string; status: Status; parent?: string };

const MAX_ITEMS = 256;
const MAX_CHARS = 4000;

const text = (v: unknown, k: string): string => {
  if (!v || typeof v !== "object") return "";
  const x = (v as Record<string, unknown>)[k];
  if (x == null) return "";
  return (typeof x === "string" ? x : String(x)).trim();
};
const cap = (s: string) => (s.length > MAX_CHARS ? tr("{0}… [truncated]", s.slice(0, MAX_CHARS - 13)) : s);
const isStatus = (s: string): s is Status => (STATUSES as readonly string[]).includes(s);

function validate(v: unknown): Step {
  if (!v || typeof v !== "object" || Array.isArray(v)) return { id: "?", content: tr("(invalid item)"), status: "pending" };
  const id = text(v, "id") || "?";
  const content = text(v, "content");
  const status = text(v, "status").toLowerCase();
  const parent = text(v, "parent");
  return { id, content: content ? cap(content) : tr("(no description)"), status: isStatus(status) ? status : "pending", ...(parent && parent !== id ? { parent } : {}) };
}

/** Les ids en double ne gardent que la dernière occurrence, à sa place. */
function dedupe(todos: unknown[]): unknown[] {
  const last = new Map<string, number>();
  todos.forEach((t, i) => {
    const key = t && typeof t === "object" && !Array.isArray(t) ? text(t, "id") || "?" : `__invalid_${i}`;
    last.set(key, i);
  });
  return [...last.values()].sort((a, b) => a - b).map((i) => todos[i]);
}

/** L'étape en cours passe devant la première étape en attente qui la précède (listes sans sous-étapes seulement). */
function normalizeOrder(items: Step[]): Step[] {
  if (items.some((i) => i.parent)) return items;
  const active = items.findIndex((i) => i.status === "in_progress");
  if (active < 0) return items;
  const firstPending = items.slice(0, active).findIndex((i) => i.status === "pending");
  if (firstPending < 0) return items;
  const out = [...items];
  const [it] = out.splice(active, 1);
  out.splice(firstPending, 0, it!);
  return out;
}

function sanitizeParents(items: Step[]): Step[] {
  const ids = new Set(items.map((i) => i.id));
  const out = items.map((i) => (i.parent && !ids.has(i.parent) ? { ...i, parent: undefined } : { ...i }));
  const parentOf = new Map(out.map((i) => [i.id, i.parent]));
  for (const it of out) {
    const seen = [it.id];
    let node = it.parent;
    while (node) {
      if (seen.includes(node)) {
        it.parent = undefined;
        break;
      }
      seen.push(node);
      node = parentOf.get(node);
    }
  }
  return out.map(({ parent, ...rest }) => (parent ? { ...rest, parent } : rest));
}

function merge(before: Step[], todos: unknown[]): Step[] {
  const items = before.map((s) => ({ ...s }));
  for (const t of dedupe(todos)) {
    if (!t || typeof t !== "object" || Array.isArray(t)) continue;
    const id = text(t, "id");
    if (!id) continue;
    const cur = items.find((i) => i.id === id);
    if (!cur) {
      items.push(validate(t));
      continue;
    }
    const content = text(t, "content");
    if (content) cur.content = cap(content);
    const status = text(t, "status").toLowerCase();
    if (isStatus(status)) cur.status = status;
    if ("parent" in (t as object)) {
      const p = text(t, "parent");
      if (p && p !== cur.id) cur.parent = p;
      else delete cur.parent;
    }
  }
  return normalizeOrder(items);
}

/** La liste après un appel à `todo_list` avec ces arguments (`todos` absent : simple lecture, rien ne change). */
export function applyArgs(before: Step[], args: unknown): Step[] {
  const a = args && typeof args === "object" ? (args as Record<string, unknown>) : {};
  if (!Array.isArray(a.todos)) return before;
  let items = a.merge === true ? merge(before, a.todos) : normalizeOrder(dedupe(a.todos).map(validate));
  items = items.slice(0, MAX_ITEMS);
  return sanitizeParents(items);
}

/** La liste rendue par le serveur (`{todos, revision, summary}`), que le résultat soit un texte JSON ou déjà un objet. */
export function parseResult(result: unknown): Step[] | null {
  let v: unknown = result;
  if (v && typeof v === "object" && typeof (v as { output?: unknown }).output === "string") v = (v as { output: string }).output;
  if (typeof v === "string") {
    try {
      v = JSON.parse(v);
    } catch {
      return null;
    }
  }
  const list = v && typeof v === "object" ? (v as { todos?: unknown }).todos : null;
  return Array.isArray(list) ? list.map(validate) : null;
}

type ToolLike = { id: number; kind: string; name?: string; args?: unknown; result?: unknown };

/** La liste après chaque appel `todo_list` de la conversation (par identifiant d'élément) et la liste finale. */
export function planOf(items: ToolLike[]): { current: Step[]; at: Map<number, Step[]> } {
  const at = new Map<number, Step[]>();
  let cur: Step[] = [];
  for (const it of items) {
    if (it.kind !== "tool" || it.name !== TODO_TOOL) continue;
    // Un appel en échec ne change pas la liste (« error » renseigné) ; un appel en cours est montré tel que demandé.
    const failed = !!it.result && typeof (it.result as { error?: unknown }).error === "string" && (it.result as { error: string }).error !== "";
    cur = failed ? cur : (parseResult(it.result) ?? applyArgs(cur, it.args));
    at.set(it.id, cur);
  }
  return { current: cur, at };
}

export type Progress = { done: number; total: number; cancelled: number; active: Step | null; finished: boolean };

export function progress(steps: Step[]): Progress {
  const cancelled = steps.filter((s) => s.status === "cancelled").length;
  const live = steps.filter((s) => s.status !== "cancelled");
  const done = live.filter((s) => s.status === "completed").length;
  const active = steps.find((s) => s.status === "in_progress") ?? steps.find((s) => s.status === "pending") ?? null;
  return { done, total: live.length, cancelled, active, finished: steps.length > 0 && !steps.some((s) => s.status === "pending" || s.status === "in_progress") };
}

export type Node = Step & { children: Node[] };

/** Les étapes en arbre (sous-étapes sous leur parent), dans l'ordre de la liste. */
export function tree(steps: Step[]): Node[] {
  const nodes = new Map(steps.map((s) => [s.id, { ...s, children: [] as Node[] }]));
  const roots: Node[] = [];
  for (const s of steps) {
    const n = nodes.get(s.id)!;
    const p = s.parent ? nodes.get(s.parent) : undefined;
    (p && p !== n ? p.children : roots).push(n);
  }
  return roots;
}
