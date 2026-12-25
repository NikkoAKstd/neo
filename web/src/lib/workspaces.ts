// Workspaces partagés : un owner, des membres `ro` / `rw` (crates/server/src/methods/shared.rs).
// Un salon peut être créé depuis un workspace : ses membres y travaillent sur les mêmes fichiers.

import { rpc } from "./rpc";

export type Mode = "ro" | "rw";
export type SharedWorkspace = {
  name: string;
  owner: string;
  /** Rôle du profil qui interroge : « owner », « ro » ou « rw ». */
  role: string;
  members: Array<{ profile: string; mode: Mode }>;
  created_at?: number;
};

/** Nom accepté par le serveur : `[a-z0-9][a-z0-9_-]{0,31}`. */
export const WORKSPACE_NAME = /^[a-z0-9][a-z0-9_-]{0,31}$/;

export async function listWorkspaces(profile: string): Promise<SharedWorkspace[]> {
  const r = await rpc<{ workspaces: SharedWorkspace[] }>("workspaces.shared.list", { profile });
  return r.workspaces;
}
export const createWorkspace = (profile: string, name: string) => rpc("workspaces.shared.create", { profile, name });
export const inviteToWorkspace = (profile: string, name: string, member: string, mode: Mode) =>
  rpc("workspaces.shared.invite", { profile, name, member, mode });
export const kickFromWorkspace = (profile: string, name: string, member: string) =>
  rpc("workspaces.shared.kick", { profile, name, member });
export const leaveWorkspace = (profile: string, name: string) => rpc("workspaces.shared.leave", { profile, name });
export const deleteWorkspace = (profile: string, name: string) => rpc("workspaces.shared.delete", { profile, name });

/** Profils qui siégeront dans un salon créé depuis ce workspace : l'owner d'abord, puis les membres. */
export function roomSeats(w: SharedWorkspace): string[] {
  return [w.owner, ...w.members.map((m) => m.profile)];
}

/** Workspace à ouvrir à l'arrivée sur la page Workspaces (posé par un lien depuis un projet ou un salon). */
export const WORKSPACE_PICK_KEY = "neo.workspaces.pick";

/** Mémorise le workspace à présélectionner ; l'appelant navigue vers `/workspaces/`. */
export function pickWorkspace(name: string): void {
  try {
    sessionStorage.setItem(WORKSPACE_PICK_KEY, name);
  } catch {
    /* sans mémoire, la page s'ouvre sur le premier workspace */
  }
}

/** Une ligne de la liste « Qui a accès » : le propriétaire, puis les agents invités (l'accès est toujours explicite). */
export type AccessRow = {
  profile: string;
  origin: "owner" | "invited";
  /** Droit ; absent pour le propriétaire. */
  mode?: Mode;
};

/**
 * Tous les agents qui ont la main sur les fichiers d'un workspace. Depuis la migration 77, partager un projet relié ne
 * donne plus accès à ses fichiers : seules les invitations comptent (`Store::shared_role`).
 */
export function accessRows(w: SharedWorkspace): AccessRow[] {
  return [{ profile: w.owner, origin: "owner" }, ...w.members.map((m): AccessRow => ({ profile: m.profile, origin: "invited", mode: m.mode }))];
}

/** Droit d'un agent sur les fichiers d'un workspace : `""` = aucun. */
export type FileAccess = "" | Mode;

/** Fait passer les invitations d'un workspace de leur état actuel à celui voulu (propriétaire seulement). */
export async function applyFileAccess(owner: string, w: SharedWorkspace, wanted: Record<string, FileAccess>): Promise<void> {
  for (const [profile, mode] of Object.entries(wanted)) {
    const now = w.members.find((m) => m.profile === profile)?.mode ?? "";
    if (mode === now) continue;
    if (mode === "") await kickFromWorkspace(owner, w.name, profile);
    else await inviteToWorkspace(owner, w.name, profile, mode);
  }
}

/** Id de sélection d'un workspace sans projet dans la page Projets (`?id=ws:<nom>`). */
export const WS_PREFIX = "ws:";
export const wsId = (name: string) => `${WS_PREFIX}${name}`;
