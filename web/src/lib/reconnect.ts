import { tr } from "@/lib/i18n";
// Libellés de la reconnexion. Pures, testées dans reconnect.test.ts.

/** Secondes restantes avant la prochaine tentative, au moins 0 ; null sans tentative prévue. */
export function secondsLeft(retryAt: number | null | undefined, now: number): number | null {
  if (retryAt == null) return null;
  return Math.max(0, Math.ceil((retryAt - now) / 1000));
}

export function reconnectLabel(conn: "open" | "connecting" | "closed", left: number | null): string {
  if (conn === "connecting") return tr("Reconnexion en cours…");
  if (left == null) return tr("Connexion au serveur perdue.");
  return left <= 0 ? tr("Nouvelle tentative…") : tr("Nouvelle tentative dans {0} s.", left);
}

const RAW = /^(typeerror: )?(failed to fetch|networkerror.*|load failed|network request failed)\.?$/i;

/** `fetch` a échoué sans réponse : le navigateur le dit en anglais, sans rien apprendre. */
export const isNetworkFailure = (detail: string): boolean => RAW.test(detail.trim());

/** Le serveur a refusé qui l'on est : il ne reviendra pas tout seul, rien ne sert d'attendre ni de réessayer. */
export const isRefused = (s: { conn: string; connDetail?: string; retryAt?: number | null }): boolean => s.conn === "closed" && !!s.connDetail && s.retryAt == null;

/** Les messages bruts du navigateur (« Failed to fetch ») n'apprennent rien : on les remplace par une phrase claire. */
export function friendlyDetail(detail: string | undefined): string {
  const d = (detail ?? "").trim();
  if (!d || /failed to fetch|networkerror|load failed|network request failed|websocket/i.test(d)) return tr("Connexion au serveur perdue.");
  return /[.!?]$/.test(d) ? d : `${d}.`;
}
