// Projets : des dossiers de l'hôte qui regroupent des sessions (voir crates/server/src/methods/projects.rs).

import { rpc } from "./rpc";
import type { SessionRow } from "./conversation";

export type Project = {
  id: string;
  name: string;
  label: string;
  path: string | null;
  primary_path?: string | null;
  icon?: string | null;
  color?: string | null;
  isNoProject: boolean;
  folders: Array<{ path: string }>;
  session_count: number;
  preview_sessions: ProjectSession[];
  owner_profile?: string;
  shared?: boolean;
  read_only?: boolean;
  shared_with?: string[];
  /** Où est chaque dossier pour les outils (`@racine/…`), ou `null` : sous aucune racine déclarée (demandé par `check_folders`). */
  folder_roots?: Record<string, string | null>;
  /** Shared workspace name attached to this project (optional). */
  workspace?: string;
};

export type ProjectSession = {
  id: string;
  title: string;
  preview: string;
  last_active: number;
  message_count: number;
  cwd?: string | null;
  profile?: string;
};

export const asSessionRow = (s: ProjectSession): SessionRow => ({
  id: s.id,
  title: s.title || null,
  preview: s.preview,
  last_active: s.last_active,
  message_count: s.message_count,
});

/** `profile` : le profil dont on lit les projets (sans lui : le profil par défaut). */
const withProfile = (profile?: string): Record<string, unknown> => (profile ? { profile } : {});

export async function projectTree(profile?: string): Promise<Project[]> {
  const r = await rpc<{ projects: Project[] }>("projects.tree", { preview_limit: 5, check_folders: true, ...withProfile(profile) });
  return r.projects;
}

type Detail = { project: { repos?: Array<{ path?: string; label?: string; groups?: Array<{ sessions?: ProjectSession[] }> }> } };

/** Toutes les sessions d'un projet (le résumé de l'arbre n'en montre que cinq). */
export async function projectSessions(id: string, profile?: string): Promise<ProjectSession[]> {
  const r = await rpc<Detail>("projects.project_sessions", { project_id: id, ...withProfile(profile) });
  const seen = new Set<string>();
  const out: ProjectSession[] = [];
  for (const repo of r.project.repos ?? [])
    for (const g of repo.groups ?? [])
      for (const s of g.sessions ?? []) {
        if (!seen.has(s.id)) {
          seen.add(s.id);
          out.push(s);
        }
      }
  return out.sort((a, b) => b.last_active - a.last_active);
}

/** `workspace` (un espace partagé du profil) sans dossier : un projet *géré*, dont les fichiers vivent dans l'espace. */
export const createProject = (name: string, folders: string[], profile?: string, workspace?: string) =>
  rpc<{ project: Project }>("projects.create", {
    name,
    folders,
    ...(workspace ? { workspace } : {}),
    ...(folders[0] ? { primary_path: folders[0] } : {}),
    ...withProfile(profile),
  });

export const updateProject = (
  id: string,
  patch: { name?: string; color?: string; folders?: string[]; primary_path?: string; workspace?: string },
  profile?: string,
) => rpc<{ project: Project }>("projects.update", { id, ...patch, ...withProfile(profile) });

export const deleteProject = (id: string, profile?: string) => rpc("projects.delete", { id, ...withProfile(profile) });

/** `["*"]` : tous les profils ; `[]` : fin du partage. */
export const shareProject = (id: string, profiles: string[], profile?: string) =>
  rpc("projects.share", { id, profiles, ...withProfile(profile) });

/** Range une session dans un dossier : elle appartient alors au projet qui contient ce dossier. */
export const moveSession = (sessionKey: string, cwd: string) =>
  rpc<{ cwd: string }>("session.workspace.move", { session_key: sessionKey, cwd });

export type ProfileInfo = { name: string; display_name?: string; description?: string; examples?: string[]; is_default?: boolean; model?: string };

export async function listProfiles(): Promise<ProfileInfo[]> {
  const r = await rpc<{ profiles: ProfileInfo[] }>("profiles.list", { include_sessions: false });
  return r.profiles;
}

/** Les dossiers d'un projet, un par ligne → liste propre. */
export function parseFolders(text: string): string[] {
  return [...new Set(text.split("\n").map((l) => l.trim()).filter(Boolean))];
}

/** Dossier où ranger une nouvelle conversation de ce projet (null : projet sans dossier ni « Home »). */
/** Un projet sans dossier d'hôte, relié à un espace partagé : ses conversations lui appartiennent parce qu'elles travaillent dans l'espace. */
export const isManaged = (p: Project): boolean => !p.isNoProject && p.folders.length === 0 && !!p.workspace;

/** Brouillon d'une nouvelle conversation dans ce projet : son dossier d'hôte, ou, pour un projet géré, son espace. */
export const projectDraft = (p: Project): { project: { id: string; name: string; cwd: string }; workspace?: string; projectWorkspace?: string } => ({
  project: { id: p.id, name: p.name, cwd: projectCwd(p) ?? "" },
  ...(isManaged(p) ? { workspace: p.workspace, projectWorkspace: p.workspace } : {}),
});

/** Le nom technique d'un agent, tiré de ce que la personne tape : « Mon Agent » → `mon-agent` (64 caractères au plus). */
export const agentSlug = (name: string): string =>
  name.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^[-_]+|-+$/g, "").slice(0, 64);

/** Nom d'espace proposé pour un projet géré : minuscules, chiffres, `_` et `-`, 32 caractères au plus (même règle que le serveur). */
export function workspaceSlug(name: string): string {
  const s = name
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 32)
    .replace(/-+$/, "");
  return s;
}

export const projectCwd = (p: Project): string | null => p.primary_path || p.path || p.folders[0]?.path || null;

/** Couleurs proposées pour un projet (une teinte lisible sur fond clair et sombre). */
export const PROJECT_COLORS = ["#e5484d", "#f76b15", "#e8a50b", "#30a46c", "#12a594", "#3e63dd", "#8e4ec6", "#d6409f"];
/** Une couleur sûre à mettre dans un style : seulement `#rrggbb`. */
export const projectColor = (p: { color?: string | null }): string | undefined => (p.color && /^#[0-9a-fA-F]{6}$/.test(p.color) ? p.color : undefined);
