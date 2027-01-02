import { tr } from "@/lib/i18n";
// Mémoire de l'agent (MEMORY.md, USER.md) et âme (soul) d'un profil : crates/server/src/rest/memory.rs.
// Les chemins sont virtuels : `profiles/<profil>/memories/<fichier>`.

import { apiFetch, apiJson } from "./api";

export type MemoryFile = "MEMORY.md" | "USER.md";

const memPath = (profile: string, file: MemoryFile) => tr("profiles/{0}/memories/{1}", profile, file);

function decodeDataUrl(u: string): string {
  const b64 = u.slice(u.indexOf(",") + 1);
  const bin = atob(b64);
  return new TextDecoder().decode(Uint8Array.from(bin, (c) => c.charCodeAt(0)));
}
function encodeDataUrl(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return `data:text/markdown;base64,${btoa(bin)}`;
}

/** Contenu du fichier ; 404 = fichier vide (comme l'app). */
export async function readMemory(profile: string, file: MemoryFile): Promise<string> {
  const res = await apiFetch(`/api/files/read?${new URLSearchParams({ path: memPath(profile, file) })}`);
  if (res.status === 404) return "";
  if (!res.ok) throw new Error(tr("Lecture impossible (HTTP {0}).", res.status));
  return decodeDataUrl(((await res.json()) as { data_url: string }).data_url);
}

export async function writeMemory(profile: string, file: MemoryFile, text: string): Promise<void> {
  const res = await apiFetch("/api/files/upload", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ path: memPath(profile, file), data_url: encodeDataUrl(text), overwrite: true }),
  });
  if (!res.ok) {
    let d = `HTTP ${res.status}`;
    try {
      const b = (await res.json()) as { detail?: unknown };
      if (typeof b.detail === "string") d = b.detail;
    } catch {
      /* statut seul */
    }
    throw new Error(d);
  }
}

export const readSoul = async (profile: string) =>
  (await apiJson<{ content: string }>(`/api/profiles/${encodeURIComponent(profile)}/soul`)).content;

export const writeSoul = (profile: string, content: string, base?: string) =>
  apiJson(`/api/profiles/${encodeURIComponent(profile)}/soul`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ content, base }),
  });

export const memoryProvider = () => apiJson<{ active?: string | null; providers?: unknown }>("/api/memory");

/** Les entrées d'une mémoire sont séparées par « § » seul sur sa ligne. */
export const entriesOf = (text: string): string[] => text.split(/\n§\n/).map((e) => e.trim()).filter(Boolean);

/** Une consolidation proposée par la revue périodique (`memory.consolidation`) : à approuver ou rejeter. */
export type Consolidation = { profile: string; target: "memory" | "user"; created_at: number; before: string; after: string; summary: string; stale: boolean };

export const consolidations = () => apiJson<{ enabled: boolean; interval_days: number; proposals: Consolidation[] }>("/api/memory/consolidation");

export const runConsolidation = () => apiJson<{ reviewed: number; proposed: number; skipped?: string | null; error?: string | null }>("/api/memory/consolidation/run", { method: "POST" });

export const decideConsolidation = (c: Pick<Consolidation, "profile" | "target">, decision: "approve" | "reject") =>
  apiJson(`/api/memory/consolidation/${encodeURIComponent(c.profile)}/${c.target}/${decision}`, { method: "POST" });

/** Le fichier qu'une proposition vise : `MEMORY.md` ou `USER.md`. */
export const fileOfTarget = (t: Consolidation["target"]): MemoryFile => (t === "user" ? "USER.md" : "MEMORY.md");

export type EntryDiff = { text: string; kind: "same" | "removed" | "added" };

/** Ce que la consolidation change : les entrées gardées, retirées (absentes après) et ajoutées (réécrites ou fusionnées). */
export function entryDiff(before: string, after: string): EntryDiff[] {
  const b = entriesOf(before);
  const a = entriesOf(after);
  return [
    ...b.map((text): EntryDiff => ({ text, kind: a.includes(text) ? "same" : "removed" })),
    ...a.filter((text) => !b.includes(text)).map((text): EntryDiff => ({ text, kind: "added" })),
  ];
}
