import { tr } from "@/lib/i18n";
// Appels RPC hors conversation (projets, salons, actions de session) : attend que le socket soit
// ouvert, puis passe par le même `Gateway` que la conversation.

import { gateway } from "./gateway";
import { isNetworkFailure } from "./reconnect";

export async function rpc<T = Record<string, unknown>>(
  method: string,
  params: Record<string, unknown> = {},
): Promise<T> {
  const gw = gateway();
  const deadline = Date.now() + 15_000;
  while (gw.connection !== "open") {
    if (Date.now() > deadline) throw new Error(tr("Pas de connexion au serveur."));
    await new Promise((r) => setTimeout(r, 150));
  }
  return gw.call<T>(method, params);
}

export function errorText(e: unknown): string {
  const text = e instanceof Error ? e.message : String(e);
  return isNetworkFailure(text) ? tr("Le serveur ne répond pas.") : text;
}

/** Identifiant accepté par le serveur (`[A-Za-z0-9][A-Za-z0-9._:-]*`) et peu devinable. */
export function uid(prefix: string): string {
  const b = new Uint8Array(8);
  crypto.getRandomValues(b);
  return `${prefix}-${Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("")}`;
}
