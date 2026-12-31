// Propriétaire d'une tâche (mode entreprise) : ce que le serveur en dit, et les routes `…/owner`.

import { apiJson } from "./api";

/** Champs présents en mode `enterprise` seulement. */
export type Owned = {
  owner?: string | null;
  results?: "owner" | "team";
  pending_owner?: string | null;
  /** La personne connectée ne peut pas lire ce que la tâche produit. */
  results_hidden?: boolean;
  mine?: boolean;
  offered?: boolean;
  /** Son propriétaire, ou un administrateur. */
  manage?: boolean;
  administers?: boolean;
};

/** `null` : le serveur n'a pas de propriétaires (mode personnel). */
export const hasOwners = (t: Owned): boolean => t.owner !== undefined;

export type OwnerAction = { owner?: string; results?: "owner" | "team" } | { accept: boolean };

export function ownerAction(base: string, action: OwnerAction) {
  const path = "accept" in action ? `${base}/owner/accept` : `${base}/owner`;
  return apiJson(path, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(action) });
}

export const cronOwnerBase = (id: string) => `/api/cron/jobs/${encodeURIComponent(id)}`;
export const kanbanOwnerBase = (id: string) => `/api/plugins/kanban/tasks/${encodeURIComponent(id)}`;
