// Le visage des agents (profils côté serveur) : un personnage en pixel art (`pixels.ts`) dont la spécification est
// gardée dans le dossier de l'agent (`GET /api/profiles` → `avatar`, `PUT /api/profiles/{nom}/avatar`). Sans choix, un personnage
// tiré du nom de l'agent : chacun a un visage dès le départ. Les spécifications sont lues une fois (`/api/profiles`),
// puis gardées en mémoire ; en changer prévient les composants affichés (`AVATAR_EVENT`).

import { apiJson } from "./api";
import { cleanSpec, defaultSpec, type AvatarSpec } from "./pixels";

export const AVATAR_EVENT = "neo:avatars";

type Row = { name: string; avatar?: unknown };
let loaded: Promise<Record<string, AvatarSpec | null>> | null = null;

export function avatarSpecs(): Promise<Record<string, AvatarSpec | null>> {
  loaded ??= apiJson<{ profiles: Row[] }>("/api/profiles")
    .then((r) => Object.fromEntries(r.profiles.map((p) => [p.name, p.avatar ? cleanSpec(p.avatar) : null])))
    .catch(() => {
      loaded = null;
      return {};
    });
  return loaded;
}

/** La spécification d'un agent : son choix, sinon son personnage par défaut. */
export async function specOf(name: string): Promise<AvatarSpec> {
  return (await avatarSpecs())[name] ?? defaultSpec(name);
}

function changed(name: string): void {
  loaded = null;
  if (typeof window !== "undefined") window.dispatchEvent(new CustomEvent(AVATAR_EVENT, { detail: name }));
}

/** Enregistre le personnage choisi (`null` : revenir au personnage par défaut). */
export async function saveAvatar(name: string, spec: AvatarSpec | null): Promise<void> {
  await apiJson(`/api/profiles/${encodeURIComponent(name)}/avatar`, { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ avatar: spec }) });
  changed(name);
}

/** Initiale (accessibilité, secours). */
export function agentInitial(name: string, displayName?: string): string {
  return (Array.from((displayName || name || "?").trim())[0] ?? "?").toUpperCase();
}
