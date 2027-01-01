import { foldText } from "./find";
import { intlLocale, tr } from "@/lib/i18n";
// Liste et gestion des sessions (REST).

import { apiFetch, apiJson } from "./api";
import type { SessionRow } from "./conversation";
import { splitAttachments } from "./attach";

type ListReply = { sessions: SessionRow[]; total: number };

/** Le serveur refuse au-delà de 500 et peut rendre moins de lignes que demandé : on avance par pages. */
const PAGE_MAX = 200;

/** Les sessions récentes, sans les runs automatiques (cron, kanban, outils) ; `archived` : seulement les archivées. */
export async function sessionPage(opts: { limit?: number; archived?: boolean } = {}): Promise<ListReply> {
  const want = opts.limit ?? 100;
  const byId = new Map<string, SessionRow>();
  let total = 0;
  let offset = 0;
  while (offset < want) {
    const q = new URLSearchParams({
      limit: String(Math.min(PAGE_MAX, want - offset)),
      offset: String(offset),
      min_messages: "1",
      archived: opts.archived ? "only" : "exclude",
      order: "recent",
      exclude_sources: "cron,kanban,tool,oneshot",
    });
    const page = await apiJson<ListReply>(`/api/profiles/sessions?${q}`);
    total = page.total;
    // Une conversation remontée entre deux pages peut revenir : une seule ligne.
    for (const r of page.sessions) if (!byId.has(r.id)) byId.set(r.id, r);
    offset += page.sessions.length;
    if (page.sessions.length === 0 || offset >= total) break;
  }
  return { sessions: [...byId.values()], total };
}

export const listSessions = async (opts: { limit?: number } = {}): Promise<SessionRow[]> => (await sessionPage(opts)).sessions;

async function mutate(id: string, init: RequestInit): Promise<void> {
  const res = await apiFetch(`/api/sessions/${encodeURIComponent(id)}`, {
    ...init,
    headers: { "Content-Type": "application/json" },
  });
  if (!res.ok) {
    let detail = `HTTP ${res.status}`;
    try {
      const b = (await res.json()) as { detail?: unknown };
      if (typeof b.detail === "string") detail = b.detail;
    } catch {
      /* statut seul */
    }
    throw new Error(detail);
  }
}

export const patchSession = (id: string, body: { title?: string; pinned?: boolean; archived?: boolean; discard?: boolean }) =>
  mutate(id, { method: "PATCH", body: JSON.stringify(body) });

export const deleteSession = (id: string) => mutate(id, { method: "DELETE" });

/** Titre à afficher : le titre, sinon le début du premier message. */
export function sessionLabel(s: SessionRow): string {
  // Les lignes techniques des pièces jointes ne sont jamais un titre.
  const clean = (x: string | null | undefined) => splitAttachments(x ?? "").body.replace(/\s*\[(?:Attached (?:image|file)|command|DEMONSTRATION|FILES FROM A CHAT):[\s\S]*$/, "").replace(/\s+/g, " ").trim();
  const t = clean(s.title);
  if (t) return t;
  const p = clean(s.preview);
  return p ? (p.length > 60 ? `${p.slice(0, 60)}…` : p) : s.id;
}

/** « il y a 3 min », « hier »… à partir d'un horodatage Unix en secondes. */
export function ago(unixSeconds: number, now = Date.now()): string {
  const d = Math.max(0, now / 1000 - unixSeconds);
  if (d < 60) return tr("à l'instant");
  if (d < 3600) return tr("il y a {0} min", Math.floor(d / 60));
  if (d < 86400) return tr("il y a {0} h", Math.floor(d / 3600));
  if (d < 172800) return tr("hier");
  return new Date(unixSeconds * 1000).toLocaleDateString(intlLocale(), { day: "numeric", month: "short" });
}

export type SessionGroup = { label: string; rows: SessionRow[] };

/**
 * Épinglées d'abord, puis par jour calendaire local : « Aujourd'hui » depuis minuit, « 7 derniers jours » depuis
 * minuit il y a sept jours, puis plus ancien. Une session de la veille à 9 h n'est pas d'aujourd'hui à 7 h : la
 * limite est minuit, pas 24 heures glissantes.
 */
export function groupRows(rows: SessionRow[], nowS = Date.now() / 1000): SessionGroup[] {
  const midnight = new Date(nowS * 1000);
  midnight.setHours(0, 0, 0, 0);
  const today = midnight.getTime() / 1000;
  midnight.setDate(midnight.getDate() - 7);
  const week = midnight.getTime() / 1000;
  const out: SessionGroup[] = [
    { label: tr("Épinglées"), rows: [] },
    { label: tr("Aujourd'hui"), rows: [] },
    { label: tr("7 derniers jours"), rows: [] },
    { label: tr("Plus ancien"), rows: [] },
  ];
  for (const r of rows) {
    out[r.pinned ? 0 : r.last_active >= today ? 1 : r.last_active >= week ? 2 : 3]!.rows.push(r);
  }
  return out.filter((g) => g.rows.length > 0);
}

export type SearchHit = {
  session_id: string;
  title: string | null;
  snippet: string;
  role: string;
  last_active: number;
};

/** `closest`: no conversation holds every word; these hold all but `missing`. */
export type SearchResults = { results: SearchHit[]; closest?: { missing: string; results: SearchHit[] } | null };

export type SearchSort = "relevance" | "date";

/** Recherche plein texte dans les messages (au moins deux caractères). */
export async function searchSessions(q: string, sort: SearchSort = "relevance"): Promise<SearchResults> {
  return apiJson<SearchResults>(`/api/sessions/search?${new URLSearchParams({ q, limit: "30", sort })}`);
}

/** Télécharge une session (JSON, avec ses messages) : réimportable par `importSessions`. */
export async function exportSession(id: string, label: string): Promise<void> {
  const res = await apiFetch(`/api/sessions/${encodeURIComponent(id)}/export`);
  if (!res.ok) throw new Error(tr("Export impossible (HTTP {0}).", res.status));
  const url = URL.createObjectURL(await res.blob());
  const a = document.createElement("a");
  a.href = url;
  a.download = `${label.replace(/[^A-Za-z0-9._-]+/g, "_").slice(0, 60) || id}.json`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 5_000);
}

/** Importe un fichier exporté (une session, ou `{sessions:[…]}`) ; rend le nombre de sessions ajoutées. */
export async function importSessions(file: File): Promise<{ imported: number; skipped: number }> {
  const doc = JSON.parse(await file.text()) as Record<string, unknown>;
  const body = Array.isArray(doc.sessions) ? doc : { sessions: [doc] };
  const r = await apiJson<{ imported: number; skipped: number }>("/api/sessions/import", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return r;
}

/** Ce qu'il faut chercher dans la conversation trouvée : la demande telle quelle si l'extrait la contient, sinon le mot trouvé. */
export function findTerm(query: string, snippet: string): string {
  const parts = snippetParts(snippet);
  const q = query.trim();
  if (foldText(parts.map((p) => p.text).join("")).includes(foldText(q))) return q;
  return parts.find((p) => p.hit)?.text ?? q;
}

/** « …>>>mot<<<… » du serveur : le mot trouvé est entouré de >>> <<<. */
export function snippetParts(s: string): Array<{ text: string; hit: boolean }> {
  return s
    .split(/(>>>.*?<<<)/g)
    .filter(Boolean)
    .map((t) => (t.startsWith(">>>") && t.endsWith("<<<") ? { text: t.slice(3, -3), hit: true } : { text: t, hit: false }));
}
