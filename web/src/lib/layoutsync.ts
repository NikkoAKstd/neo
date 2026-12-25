// Disposition de « Aujourd'hui » : gardée dans le document de réglages du profil par défaut (GET/PUT /api/config),
// sous `webui.today_layout` (texte JSON), pour la retrouver d'un navigateur à l'autre. Le navigateur en garde une
// copie (affichage immédiat, repli hors ligne). Fonctions pures, testées dans layoutsync.test.ts.

import { serialize, type Layout } from "./widgets";

/** La disposition du serveur dans un document de réglages ; `null` quand il n'y en a pas (ou qu'elle est illisible). */
export function layoutTextFromDoc(doc: unknown): string | null {
  if (!doc || typeof doc !== "object") return null;
  const ui = (doc as { webui?: unknown }).webui;
  if (!ui || typeof ui !== "object") return null;
  const text = (ui as { today_layout?: unknown }).today_layout;
  return typeof text === "string" && text.trim() !== "" ? text : null;
}

/** Le corps de `PUT /api/config` qui enregistre la disposition (fusion profonde : le reste du document est intact). */
export const layoutPatch = (l: Layout): { webui: { today_layout: string } } => ({ webui: { today_layout: serialize(l) } });

/** État de l'enregistrement, tel qu'on le dit à la personne. */
export type SyncState = "idle" | "saving" | "saved" | "local";
