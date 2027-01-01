import { intlLocale, tr } from "./i18n";
import { apiJson, HttpError, httpOrigin } from "./api";

// Partager une conversation : un lien de lecture vers une copie figée, secrets masqués, qui expire.

export type Share = { id: string; path: string; created_at: number; expires_at: number; messages: number; views: number };
export type Shares = { max_days: number; shares: Share[] };
export type SharedMessage = { role: "user" | "assistant"; text: string; at: number };
export type Shared = { title: string; created_at: number; expires_at: number; messages: SharedMessage[] };

const of = (session: string) => `/api/sessions/${encodeURIComponent(session)}/shares`;

export const listShares = (session: string) => apiJson<Shares>(of(session));
export const createShare = (session: string, days: number) =>
  apiJson<Share & { masked: number }>(of(session), { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ days }) });
export const removeShare = (session: string, id: string) => apiJson<{ ok: true }>(`${of(session)}/${encodeURIComponent(id)}`, { method: "DELETE" });

/** Les durées proposées, dans la limite du serveur (toujours au moins une). */
export function durations(max: number): number[] {
  const all = [1, 7, 30].filter((d) => d < max);
  return max > 0 ? [...all, max].slice(-3) : [];
}

/** Le lien complet, tel qu'on l'envoie. */
export const linkOf = (s: Pick<Share, "path">, origin = window.location.origin): string => `${origin}${s.path}`;

/** Cette adresse ne marche que sur cet ordinateur. */
export const onlyHere = (host: string): boolean => host === "localhost" || host.endsWith(".localhost") || host === "[::1]" || /^127\./.test(host);

/** `#identifiant.secret` : ce qui suit le `#` n'est jamais envoyé au serveur par le navigateur. */
export function parseLink(hash: string): { id: string; secret: string } | null {
  const m = /^#?([0-9a-f]{8,64})\.(nhk_[0-9a-f]{64})$/.exec(hash.trim());
  return m ? { id: m[1]!, secret: m[2]! } : null;
}

/** Ce que montre un lien ; `null` : il est fini, retiré ou incomplet. Sans compte : le secret du lien suffit. */
export async function openShared(hash: string): Promise<Shared | null> {
  const link = parseLink(hash);
  if (!link) return null;
  const res = await fetch(`${httpOrigin()}/api/shares/${link.id}`, { headers: { Authorization: `Bearer ${link.secret}` }, credentials: "omit", cache: "no-store" });
  if (res.status === 404) return null;
  if (!res.ok) throw new HttpError(`HTTP ${res.status}`, res.status, null);
  return (await res.json()) as Shared;
}

/** La conversation que recevra la personne qui continue : les messages et les réponses du lien, rien d'autre. */
export function copyBody(shared: Shared, id: string) {
  return { sessions: [{ id, title: shared.title, messages: shared.messages.map((m) => ({ role: m.role, content: m.text, timestamp: m.at })) }] };
}

/** Crée, au nom de la personne connectée et avec ses droits, sa propre conversation à partir du lien ; rend son identifiant. */
export async function continueShared(shared: Shared): Promise<string> {
  const id = `copy-${Array.from(crypto.getRandomValues(new Uint8Array(12)), (b) => b.toString(16).padStart(2, "0")).join("")}`;
  await apiJson("/api/sessions/import", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(copyBody(shared, id)) });
  return id;
}

export const day = (s: number): string => new Date(s * 1000).toLocaleDateString(intlLocale(), { day: "numeric", month: "long" });

/** Le refus du serveur, dans la langue de la page. */
export function shareError(e: unknown): string {
  const m = e instanceof Error ? e.message : String(e);
  if (m.includes("too many links")) return tr("Trop de liens pour cette conversation : supprimez-en un.");
  if (m.includes("too long to share")) return tr("Cette conversation est trop longue pour être partagée.");
  if (m.includes("nothing to share")) return tr("Il n'y a encore rien à partager.");
  if (m.includes("may not make sharing links")) return tr("Vous ne pouvez pas créer de lien de partage : demandez à un administrateur.");
  if (m.includes("turned off")) return tr("Le partage est désactivé sur ce serveur.");
  return m;
}
