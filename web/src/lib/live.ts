import { tr } from "@/lib/i18n";
// Où en est chaque conversation, y compris celles qu'on ne regarde pas : un tour en cours, ou une demande qui attend une
// réponse (elle est refusée toute seule après quelques minutes : il faut le dire partout). Pures, testées dans live.test.ts.

export type LiveSession = { id: string; title: string; waiting: boolean; question: boolean; /** `oracle`… : d'où vient la conversation. */ source?: string; /** Le salon dont un membre travaille : c'est là qu'on lui répond. */ room?: { id: string; name: string } };

/** Les lignes de `session.active_list`. */
export function liveFromRows(rows: unknown): LiveSession[] {
  if (!Array.isArray(rows)) return [];
  const out: LiveSession[] = [];
  for (const raw of rows) {
    const r = (raw ?? {}) as Record<string, unknown>;
    if (typeof r.session_key !== "string" || !r.session_key) continue;
    const room = r.room as Record<string, unknown> | undefined;
    out.push({
      id: r.session_key,
      title: typeof room?.name === "string" ? room.name : typeof r.title === "string" ? r.title : "",
      waiting: r.status === "waiting",
      question: r.waiting_for === "clarify",
      ...(typeof r.source === "string" ? { source: r.source } : {}),
      ...(room && typeof room.id === "string" ? { room: { id: room.id, name: typeof room.name === "string" ? room.name : "" } } : {}),
    });
  }
  return out;
}

export const sameLive = (a: LiveSession[], b: LiveSession[]): boolean =>
  a.length === b.length && a.every((x, i) => x.id === b[i]!.id && x.title === b[i]!.title && x.waiting === b[i]!.waiting && x.question === b[i]!.question && x.source === b[i]!.source && x.room?.id === b[i]!.room?.id);

/** Les conversations qui attendent une réponse, sans celle que la personne a sous les yeux. */
export const waitingElsewhere = (all: LiveSession[], shown: string | null): LiveSession[] => all.filter((s) => s.waiting && s.id !== shown);

/** Cette conversation est-elle celle de la page ouverte (Oracle, un salon) ? Sa demande y est alors déjà affichée. */
export const onItsPage = (s: LiveSession, path: string, search: string): boolean =>
  s.room ? path.startsWith("/rooms") && new URLSearchParams(search).get("id") === s.room.id : s.source === "oracle" && path.startsWith("/oracle");

/** Ce que dit le bandeau d'une conversation qui attend. */
export function waitingText(s: LiveSession): string {
  // Une ligne sur un téléphone aussi.
  const title = s.title.trim();
  const name = title.length > 48 ? `${title.slice(0, 47).trimEnd()}…` : title || tr("Une conversation");
  if (s.room) return tr("Dans le salon « {0} », un agent attend votre accord", name);
  return s.question ? tr("« {0} » attend votre réponse", name) : tr("« {0} » attend votre accord", name);
}
