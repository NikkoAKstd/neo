// L'essai réel des comptes (« Essayer mes comptes », `neo doctor --live`) : la liste vient du serveur, chaque essai est
// une requête, quelques-unes à la fois.
import { apiJson } from "./api";
import { tr } from "./i18n";
import { formatUsd } from "./spend";

export type LiveItem = { id: string; kind: string; name: string };
export type LiveResult = { id: string; kind: string; level: "ok" | "warn" | "fail"; text: string; usd: number | null };

export const livePlan = () => apiJson<{ items: LiveItem[]; skipped: LiveItem[] }>("/api/doctor/live");
export const liveTry = (id: string) =>
  apiJson<LiveResult>("/api/doctor/live", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ id }) });

/** `work` sur chaque élément, `most` à la fois, dans l'ordre de départ de la liste. */
export async function inTurn<T>(all: T[], most: number, work: (t: T) => Promise<void>): Promise<void> {
  const left = all.values();
  const one = async () => {
    for (const t of left) await work(t);
  };
  await Promise.all(Array.from({ length: Math.min(most, all.length) }, one));
}

/** « 9 sur 10 marchent, 1 à voir · 0,02 $ » : une alerte marche, un échec non. */
export function trySummary(total: number, done: LiveResult[]): string {
  const works = done.filter((r) => r.level !== "fail").length;
  const odd = done.filter((r) => r.level === "warn").length;
  const all = works === total ? tr("Tout marche") : tr("{0} sur {1} marchent", works, total);
  const said = odd ? `${all}, ${tr("{0} à voir", odd)}` : all;
  const priced = done.filter((r) => r.usd !== null);
  return priced.length ? `${said} · ${formatUsd(priced.reduce((n, r) => n + (r.usd ?? 0), 0))}` : said;
}
