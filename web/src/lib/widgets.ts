import { tr } from "@/lib/i18n";
// « Aujourd'hui » en widgets : la personne choisit lesquels afficher, leur ordre, leur largeur et leurs filtres. La
// disposition est gardée dans le navigateur. Ce module est le modèle : types de widgets, réglages valides, opérations
// sur la disposition, lecture tolérante. Pures, testées dans widgets.test.ts.

export type Size = 1 | 2;
export type Value = string | boolean | string[];
export type Config = Record<string, Value>;

export type WidgetType = "now" | "plan" | "upcoming" | "tasks" | "metrics" | "spend" | "recent" | "server" | "feed";

/** Un réglage : sa forme sert à valider ce qu'on relit du navigateur (jamais de confiance aveugle). */
export type Field =
  | { key: string; kind: "select"; options: string[]; def: string }
  | { key: string; kind: "text"; def: string }
  | { key: string; kind: "toggle"; def: boolean }
  | { key: string; kind: "list"; def: string[]; max?: number };

export type Spec = { type: WidgetType; label: string; description: string; size: Size; fields: Field[]; max?: number };

export const SPECS: Spec[] = [
  { type: "now", label: tr("Maintenant"), description: tr("Tours en cours, demandes qui attendent, connexions."), size: 1, fields: [], max: 1 },
  { type: "plan", label: tr("Plan en cours"), description: tr("Les étapes que l'agent suit dans la conversation ouverte."), size: 1, fields: [], max: 1 },
  {
    type: "upcoming",
    label: tr("À venir"),
    description: tr("Les prochaines tâches planifiées."),
    size: 1,
    fields: [
      { key: "limit", kind: "select", options: ["3", "5", "10"], def: "5" },
      { key: "hidePaused", kind: "toggle", def: true },
    ],
  },
  {
    type: "tasks",
    label: tr("Tâches"),
    description: tr("Le Kanban : colonnes au choix, tâches bloquées."),
    size: 1,
    fields: [
      { key: "board", kind: "text", def: "" },
      { key: "columns", kind: "list", def: ["blocked", "running", "ready", "review"] },
      { key: "showBlocked", kind: "toggle", def: true },
    ],
  },
  {
    type: "metrics",
    label: tr("Métriques"),
    description: tr("Jetons, coût, appels ou sessions, par jour ou par modèle, sur la période de votre choix."),
    size: 2,
    fields: [
      { key: "period", kind: "select", options: ["1", "7", "30", "90"], def: "7" },
      { key: "metric", kind: "select", options: ["tokens", "cost", "calls", "sessions"], def: "tokens" },
      { key: "view", kind: "select", options: ["days", "models"], def: "days" },
      { key: "models", kind: "list", def: [], max: 12 },
    ],
  },
  {
    type: "spend",
    label: tr("Dépenses"),
    description: tr("Les dollars dépensés aujourd'hui (face au plafond du jour) et sur la période, par jour, par modèle ou par profil."),
    size: 2,
    fields: [
      { key: "period", kind: "select", options: ["1", "7", "30", "90"], def: "7" },
      { key: "view", kind: "select", options: ["days", "models", "profiles"], def: "days" },
    ],
  },
  {
    type: "recent",
    label: tr("Reprendre"),
    description: tr("Vos dernières conversations."),
    size: 1,
    fields: [
      { key: "limit", kind: "select", options: ["3", "6", "10"], def: "6" },
      { key: "pinnedOnly", kind: "toggle", def: false },
      { key: "query", kind: "text", def: "" },
    ],
  },
  {
    type: "server",
    label: tr("Serveur"),
    description: tr("Mémoire, base de données, connexions."),
    size: 1,
    max: 1,
    fields: [
      { key: "memory", kind: "toggle", def: true },
      { key: "db", kind: "toggle", def: true },
      { key: "connections", kind: "toggle", def: true },
      { key: "fds", kind: "toggle", def: false },
    ],
  },
  {
    type: "feed",
    label: tr("Journal"),
    description: tr("Les derniers événements : fins de tâches planifiées, Kanban, tours en échec."),
    size: 1,
    max: 1,
    fields: [
      { key: "limit", kind: "select", options: ["5", "10", "20"], def: "5" },
      { key: "onlyProblems", kind: "toggle", def: false },
    ],
  },
];

export const specOf = (t: WidgetType): Spec => SPECS.find((s) => s.type === t)!;
const isType = (t: unknown): t is WidgetType => SPECS.some((s) => s.type === t);

export type Widget = { id: string; type: WidgetType; size: Size; config: Config };
export type Layout = { v: 1; widgets: Widget[] };

export const defaultConfig = (t: WidgetType): Config => Object.fromEntries(specOf(t).fields.map((f) => [f.key, Array.isArray(f.def) ? [...f.def] : f.def]));

/** Ne garde que les réglages connus, de la bonne forme ; le reste retombe sur la valeur par défaut. */
export function sanitizeConfig(t: WidgetType, raw: unknown): Config {
  const src = raw && typeof raw === "object" && !Array.isArray(raw) ? (raw as Record<string, unknown>) : {};
  const out: Config = {};
  for (const f of specOf(t).fields) {
    const v = src[f.key];
    if (f.kind === "select") out[f.key] = typeof v === "string" && f.options.includes(v) ? v : f.def;
    else if (f.kind === "toggle") out[f.key] = typeof v === "boolean" ? v : f.def;
    else if (f.kind === "text") out[f.key] = typeof v === "string" ? v.slice(0, 80) : f.def;
    else out[f.key] = Array.isArray(v) ? [...new Set(v.filter((x): x is string => typeof x === "string" && x.length <= 120))].slice(0, f.max ?? 20) : [...f.def];
  }
  return out;
}

export const DEFAULT_LAYOUT: Layout = {
  v: 1,
  widgets: (["now", "plan", "upcoming", "tasks", "metrics", "recent"] as WidgetType[]).map((t, i) => ({ id: `w${i + 1}`, type: t, size: specOf(t).size, config: defaultConfig(t) })),
};

export const freshDefault = (): Layout => JSON.parse(JSON.stringify(DEFAULT_LAYOUT)) as Layout;

/** Relit une disposition gardée : tout ce qui est inconnu ou mal formé est écarté ; illisible : la disposition par défaut. */
export function parseLayout(text: string | null | undefined): Layout {
  if (!text) return freshDefault();
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    return freshDefault();
  }
  const list = raw && typeof raw === "object" ? (raw as { widgets?: unknown }).widgets : null;
  if (!Array.isArray(list)) return freshDefault();
  const seen = new Set<string>();
  const widgets: Widget[] = [];
  for (const w of list.slice(0, 24)) {
    if (!w || typeof w !== "object") continue;
    const o = w as Record<string, unknown>;
    if (!isType(o.type) || typeof o.id !== "string" || !o.id || seen.has(o.id)) continue;
    const spec = specOf(o.type);
    if (spec.max && widgets.filter((x) => x.type === o.type).length >= spec.max) continue;
    seen.add(o.id);
    widgets.push({ id: o.id, type: o.type, size: o.size === 1 || o.size === 2 ? o.size : spec.size, config: sanitizeConfig(o.type, o.config) });
  }
  return { v: 1, widgets };
}

export const LAYOUT_KEY = "neo.today.layout";
export const serialize = (l: Layout): string => JSON.stringify(l);

// ---- opérations (immuables)

function nextId(l: Layout): string {
  let n = l.widgets.length + 1;
  while (l.widgets.some((w) => w.id === `w${n}`)) n++;
  return `w${n}`;
}

export function addWidget(l: Layout, t: WidgetType): Layout {
  const spec = specOf(t);
  if (spec.max && l.widgets.filter((w) => w.type === t).length >= spec.max) return l;
  if (l.widgets.length >= 24) return l;
  return { ...l, widgets: [...l.widgets, { id: nextId(l), type: t, size: spec.size, config: defaultConfig(t) }] };
}

export const removeWidget = (l: Layout, id: string): Layout => ({ ...l, widgets: l.widgets.filter((w) => w.id !== id) });

/** Déplace d'un rang (`-1` vers le haut, `1` vers le bas). */
export function moveWidget(l: Layout, id: string, delta: -1 | 1): Layout {
  const i = l.widgets.findIndex((w) => w.id === id);
  const j = i + delta;
  if (i < 0 || j < 0 || j >= l.widgets.length) return l;
  const w = [...l.widgets];
  [w[i], w[j]] = [w[j]!, w[i]!];
  return { ...l, widgets: w };
}

/** Glisser-déposer : `id` prend la place de `beforeId` (le widget visé et les suivants reculent d'un rang). */
export function moveBefore(l: Layout, id: string, beforeId: string): Layout {
  if (id === beforeId) return l;
  const from = l.widgets.find((w) => w.id === id);
  if (!from || !l.widgets.some((w) => w.id === beforeId)) return l;
  const rest = l.widgets.filter((w) => w.id !== id);
  const at = rest.findIndex((w) => w.id === beforeId);
  return { ...l, widgets: [...rest.slice(0, at), from, ...rest.slice(at)] };
}

export const resizeWidget = (l: Layout, id: string, size: Size): Layout => ({ ...l, widgets: l.widgets.map((w) => (w.id === id ? { ...w, size } : w)) });

export function setConfig(l: Layout, id: string, patch: Config): Layout {
  return { ...l, widgets: l.widgets.map((w) => (w.id === id ? { ...w, config: sanitizeConfig(w.type, { ...w.config, ...patch }) } : w)) };
}

/** Types encore ajoutables (ceux qui n'ont pas atteint leur maximum d'instances). */
export const addable = (l: Layout): Spec[] => SPECS.filter((s) => !s.max || l.widgets.filter((w) => w.type === s.type).length < s.max);

/** Les widgets d'une colonne qui seraient seuls sur leur rangée : ils la remplissent, plutôt que de laisser un trou. */
export function aloneOnRow(widgets: ReadonlyArray<{ size: number }>): boolean[] {
  const out = widgets.map(() => false);
  let open = -1; // le widget de gauche qui attend son voisin
  widgets.forEach((w, i) => {
    if (w.size === 2) {
      if (open >= 0) out[open] = true;
      open = -1;
    } else open = open >= 0 ? -1 : i;
  });
  if (open >= 0) out[open] = true;
  return out;
}
