// Le dossier de partage de la personne (`~/neo-share`) : quel agent peut utiliser quel sous-dossier
// (crates/server/src/methods/share.rs). Réservé à l'administrateur.

import { rpc } from "./rpc";

export type Access = "none" | "ro" | "rw";
export type SharedFolder = { name: string; agents: Record<string, "ro" | "rw"> };
export type Shares = { enabled: boolean; path?: string; folders: SharedFolder[] };

export const listShares = () => rpc<Shares>("share.list", {});
export const setShare = (folder: string, agent: string, access: Access) => rpc<Shares>("share.set", { folder, agent, access });
