// Le redémarrage planifié et le message de l'administrateur (`GET /api/maintenance`).

import { apiJson } from "./api";

export type Budget = { period: "daily" | "monthly"; percent: number; used_tokens: number; used_usd: number; max_tokens: number; max_usd: number; group: string | null };

export type Maintenance = {
  draining: { since_ms: number; deadline_ms: number } | null;
  message: { text: string; until_ms: number } | null;
  /** Les budgets de la personne connectée (mode `enterprise`), quand elle a une limite. */
  budgets?: Budget[];
  /** Les conversations de la personne que la conservation supprime dans les 7 jours. */
  retention_due_week?: number;
  /** The person is under a hold and the administrator lets them know. */
  retention_held?: boolean;
  /** Pour les administrateurs seulement. */
  answers?: number;
  /** Les réponses qui retiennent le redémarrage (celles qui n'attendent pas une personne). */
  holding?: number;
  people?: number;
  oldest_s?: number | null;
};

export const maintenance = () => apiJson<Maintenance>("/api/maintenance");
export const restartNow = () => apiJson("/api/server/restart", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ now: true }) });
export const cancelRestart = () => apiJson("/api/server/restart", { method: "DELETE" });
export const announce = (text: string, hours: number) => apiJson("/api/server/message", { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ text, hours }) });

/**
 * Suit un redémarrage attendu jusqu'à ce qu'il parte. Rend `true` quand le serveur ne répond plus (il redémarre),
 * `false` s'il a été annulé.
 */
export async function followDrain(
  seen: (m: Maintenance) => void,
  probe: () => Promise<Maintenance> = maintenance,
  sleep: (ms: number) => Promise<void> = (ms) => new Promise((r) => setTimeout(r, ms)),
): Promise<boolean> {
  // La demande vient de partir : un serveur qui n'attend personne tombe avant le premier regard.
  for (;;) {
    const m = await probe().catch(() => null);
    if (!m) return true;
    if (!m.draining) return false;
    seen(m);
    await sleep(1000);
  }
}
