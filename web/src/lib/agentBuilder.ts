// Éditeur d'agent (canevas) : REST de crates/server/src/rest/agent_builder.rs.

import { apiFetch, apiJson } from "./api";

const J = { "Content-Type": "application/json" };
const body = (o: unknown) => ({ headers: J, body: JSON.stringify(o) });
const base = (name: string) => `/api/profiles/${encodeURIComponent(name)}`;

export type SubAgent = { name: string; description: string; tools: string[] | null; model: string | null; text: string };
export type Policy = {
  approvals?: { mode?: string; deny?: string[]; allow?: string[]; cron_mode?: string };
  models?: { allowed?: string[] };
  tools?: {
    toolsets?: string[];
    network?: { mode: "deny" | "allowlist" | "open"; allow?: string[] };
    packages?: "deny" | "approve";
    roots?: { name: string; mode?: "ro" | "rw" }[];
    mcp_tools?: string[];
  } & Record<string, unknown>;
  hooks?: Record<string, unknown>;
};
export type HttpTool = {
  description: string;
  method: "GET" | "POST" | "DELETE";
  url: string;
  headers: Record<string, string>;
  params: { name: string; description: string; required: boolean }[];
  body?: string | null;
  timeout_s: number;
};
export type Builder = {
  name: string;
  is_default: boolean;
  display_name?: string | null;
  description?: string | null;
  model?: string | null;
  soul: string;
  /** Cas de test de l'agent (`tests.yaml`, comme `neo eval`), vide quand il n'en a pas. */
  tests: string;
  policy: Policy;
  policy_yaml: string;
  policy_error: string | null;
  toolsets: { name: string; label: string; tools: string[] }[];
  skills: { name: string; description: string; enabled: boolean }[];
  mcp: { global: string[]; own: string[] | null; error: string | null; catalog?: { server: string; tools: string[] }[]; ceiling?: string[] | null };
  memory: { per_profile: boolean; memory_enabled: boolean; user_enabled: boolean; memory_chars: number | null; user_chars: number | null; memory_limit: number; user_limit: number; review_interval: number };
  http_tools: Record<string, HttpTool>;
  global_roots: { name: string; mode: "ro" | "rw" }[];
  global_policy: { approvals_mode: string; network: string; packages: string };
  subagents: SubAgent[];
  subagent_problems: string[];
  global_subagents: string[];
  choices: { models: string[]; toolsets: string[]; max_rounds: number };
};

export const loadBuilder = (name: string) => apiJson<Builder>(`${base(name)}/builder`);
export const saveMeta = (name: string, m: { description?: string; model?: string }, from?: { description?: string | null; model?: string | null }) =>
  apiJson(`${base(name)}/builder`, { method: "PUT", ...body({ ...m, base: from && { description: from.description, model: from.model } }) });
export const savePolicy = (name: string, p: { yaml: string } | { policy: Policy }, dryRun = false, confirmWiden = false, from?: string) =>
  apiJson<{ before: string; after: string; widens: string[] }>(`${base(name)}/policy`, { method: "PUT", ...body({ ...p, dry_run: dryRun, confirm_widen: confirmWiden, base: from }) });
export const saveSkills = (name: string, disabled: string[], from?: string[]) =>
  apiJson(`${base(name)}/skills`, { method: "PUT", ...body({ disabled, base: from && [...from].sort() }) });
export const saveMcp = (name: string, servers: string[] | null, from?: string[] | null) =>
  apiJson(`${base(name)}/mcp`, { method: "PUT", ...body({ servers, base: from }) });
export const saveHttpTools = (name: string, tools: Record<string, HttpTool>, from?: Record<string, HttpTool>) =>
  apiJson(`${base(name)}/http-tools`, { method: "PUT", ...body({ tools, base: from }) });
export const emptyHttpTool = (): HttpTool => ({ description: "", method: "GET", url: "https://", headers: {}, params: [], body: null, timeout_s: 20 });
export const saveTests = (name: string, text: string, from?: string) =>
  apiJson(`${base(name)}/tests`, { method: "PUT", ...body({ text, base: from }) });
export const saveSubagent = (name: string, agent: string, text: string, from?: string) =>
  apiJson(`${base(name)}/subagents/${encodeURIComponent(agent)}`, { method: "PUT", ...body({ text, base: from }) });
export const deleteSubagent = (name: string, agent: string) =>
  apiJson(`${base(name)}/subagents/${encodeURIComponent(agent)}`, { method: "DELETE" });
export const validateSubagent = (name: string, agent: string, text: string) =>
  apiJson<{ ok: boolean; subagent?: { ok: boolean; error?: string } }>(`${base(name)}/builder/validate`, {
    method: "POST",
    ...body({ subagent: { name: agent, text } }),
  });

// ---- Sous-agent : formulaire <-> Markdown

export type SubForm = { description: string; tools: string[]; model: string; maxRounds: string; role: string };

export const emptySub = (): SubForm => ({ description: "", tools: [], model: "", maxRounds: "", role: "" });

export function buildSubagent(f: SubForm): string {
  const head: string[] = [];
  if (f.description.trim()) head.push(`description: ${f.description.replace(/\s+/g, " ").trim()}`);
  if (f.tools.length) head.push(`tools: [${f.tools.join(", ")}]`);
  if (f.model) head.push(`model: ${f.model}`);
  if (f.maxRounds.trim()) head.push(`max_rounds: ${f.maxRounds.trim()}`);
  return `---\n${head.join("\n")}${head.length ? "\n" : ""}---\n${f.role.trim()}\n`;
}

/** Lit un fichier d'agent ; `null` s'il a des clés que le formulaire ne sait pas rendre (vue source). */
export function parseSubagent(text: string): SubForm | null {
  const m = /^---\r?\n([\s\S]*?)\r?\n?---\r?\n?([\s\S]*)$/.exec(text);
  if (!m) return { ...emptySub(), role: text.trim() };
  const f = emptySub();
  f.role = (m[2] ?? "").trim();
  for (const raw of (m[1] ?? "").split(/\r?\n/)) {
    const line = raw.replace(/\s+#.*$/, "");
    if (!line.trim()) continue;
    const kv = /^([a-z_]+):\s*(.*)$/.exec(line);
    if (!kv) return null;
    const k = kv[1] ?? "";
    const v = kv[2] ?? "";
    if (k === "description") f.description = v.trim();
    else if (k === "model") f.model = v.trim();
    else if (k === "max_rounds") f.maxRounds = v.trim();
    else if (k === "tools") f.tools = v.replace(/^\[|\]$/g, "").split(",").map((s) => s.trim()).filter(Boolean);
    else if (k !== "name") return null;
  }
  return f;
}

// ---- Différences ligne à ligne (avant d'enregistrer)

export type DiffLine = { t: "+" | "-" | " "; s: string };

export function lineDiff(a: string, b: string): DiffLine[] {
  const x = a.split("\n");
  const y = b.split("\n");
  const n = x.length;
  const m = y.length;
  const w = m + 1;
  const l = new Array<number>((n + 1) * w).fill(0);
  const at = (i: number, j: number) => l[i * w + j] ?? 0;
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) l[i * w + j] = x[i] === y[j] ? at(i + 1, j + 1) + 1 : Math.max(at(i + 1, j), at(i, j + 1));
  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (x[i] === y[j]) {
      out.push({ t: " ", s: x[i] ?? "" });
      i++;
      j++;
    }
    else if (at(i + 1, j) >= at(i, j + 1)) out.push({ t: "-", s: x[i++] ?? "" });
    else out.push({ t: "+", s: y[j++] ?? "" });
  }
  while (i < n) out.push({ t: "-", s: x[i++] ?? "" });
  while (j < m) out.push({ t: "+", s: y[j++] ?? "" });
  return out;
}

export const changed = (d: DiffLine[]) => d.some((l) => l.t !== " ");

// ---- Disposition du canevas : décalage (x, y) de chaque boîte, retenu par navigateur et par agent.

export type Offsets = Record<string, { x: number; y: number }>;
const posKey = (name: string) => `neo.ab.pos.${name}`;

/** Relit les décalages ; tout ce qui n'est pas un nombre fini (stockage trafiqué) est ignoré. */
export function parseOffsets(raw: string | null): Offsets {
  if (!raw) return {};
  try {
    const v: unknown = JSON.parse(raw);
    if (!v || typeof v !== "object") return {};
    const out: Offsets = {};
    for (const [k, o] of Object.entries(v as Record<string, unknown>)) {
      const p = o as { x?: unknown; y?: unknown } | null;
      if (p && typeof p.x === "number" && typeof p.y === "number" && Number.isFinite(p.x) && Number.isFinite(p.y)) out[k] = { x: Math.round(p.x), y: Math.round(p.y) };
    }
    return out;
  } catch {
    return {};
  }
}
export const loadOffsets = (name: string): Offsets => {
  try { return parseOffsets(window.localStorage.getItem(posKey(name))); } catch { return {}; }
};
export const saveOffsets = (name: string, o: Offsets): void => {
  try {
    if (Object.keys(o).length) window.localStorage.setItem(posKey(name), JSON.stringify(o));
    else window.localStorage.removeItem(posKey(name));
  } catch { /* stockage indisponible : la disposition n'est pas retenue */ }
};
/** Garde un décalage tel que la boîte (largeur w, position naturelle nx) reste dans la zone [lo, hi]. */
export const clampOffset = (v: number, natural: number, size: number, lo: number, hi: number): number =>
  Math.min(Math.max(v, lo - natural), Math.max(hi - natural - size, lo - natural));

/** Télécharge l'archive de l'agent ; un refus (secret trouvé…) est rendu avec les mots du serveur. */
export async function exportAgent(name: string): Promise<void> {
  const res = await apiFetch(`${base(name)}/export`);
  if (!res.ok) {
    const body = (await res.json().catch(() => null)) as { detail?: string } | null;
    throw new Error(body?.detail ?? `HTTP ${res.status}`);
  }
  const url = URL.createObjectURL(await res.blob());
  const a = document.createElement("a");
  a.href = url;
  a.download = `${name}.neo-agent.tar`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 5_000);
}
