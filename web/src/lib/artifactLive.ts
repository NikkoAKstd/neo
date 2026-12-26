import { apiJson } from "./api";
import { tr } from "./i18n";

// Les chiffres d'un artefact vivant : le serveur interroge ses sources, la page isolée les reçoit par message.

export type Live = {
  /** Âge au-delà duquel les chiffres sont redemandés, en secondes. */
  every_s: number;
  /** Secondes ; 0 : jamais. */
  fresh_at: number;
  tried_at: number;
  data: Record<string, unknown>;
  errors: Record<string, string>;
  sources: { name: string; line: string }[];
};
export type LiveAnswer = { live: Live | null; can_edit?: boolean };

const at = (id: string) => `/api/artifacts/${encodeURIComponent(id)}/live`;
export const getLive = (id: string, fresh = false) => apiJson<LiveAnswer>(`${at(id)}${fresh ? "?fresh=1" : ""}`);
export const stopLive = (id: string) => apiJson<{ ok: true }>(at(id), { method: "DELETE" });

/**
 * Ce que toute page HTML trouve déjà posé : `window.neo` (`data`, `errors`, `at`), vide au départ, puis rempli à
 * chaque arrivée avec l'événement `neo:data`. Seule la page qui contient le cadre est écoutée.
 */
export const LIVE_PRELUDE =
  '<script>window.neo={data:{},errors:{},at:0};addEventListener("message",function(e){var m=e.data;if(e.source!==parent||!m||m.type!=="neo:data")return;window.neo={data:m.data||{},errors:m.errors||{},at:m.at||0};dispatchEvent(new CustomEvent("neo:data",{detail:window.neo}))})</script>';

/** Le message envoyé au cadre. */
export const liveMessage = (l: Live) => ({ type: "neo:data", data: l.data, errors: l.errors, at: l.fresh_at });

/** Le temps avant la prochaine question au serveur : quand les chiffres seront trop vieux, jamais plus souvent que toutes les 30 s. */
export const nextLook = (l: Live, now: number): number => Math.min(3600, Math.max(30, l.tried_at + l.every_s - now + 1)) * 1000;

/** L'échec d'une source, en clair. */
export function liveError(m: string): string {
  const status = /answered (\d+)$/.exec(m)?.[1];
  if (status) return tr("a répondu par une erreur ({0})", status);
  if (m.includes("changed since")) return tr("le script a changé depuis votre accord : redemandez les chiffres à l'agent");
  if (m.includes("network")) return tr("le réseau de cet agent ne l'autorise pas");
  if (m.startsWith("timed out")) return tr("n'a pas répondu à temps");
  return m;
}
