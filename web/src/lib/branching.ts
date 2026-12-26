// « Reprendre à partir d'ici » : trouver combien de messages (hors système) du serveur précèdent et incluent
// la réponse de l'assistant qu'on a sous les yeux. Pure, testée dans branching.test.ts.

import { tr } from "./i18n";

export type StoredRow = { role: string; content?: string | null };

/**
 * `ordinal` : rang (0, 1, 2…) de la réponse parmi les réponses non vides de l'assistant ; `text` : son texte
 * affiché. Rend le nombre de messages à garder, ou null si le message trouvé n'a pas ce texte (on ne bifurque jamais
 * au mauvais endroit).
 */
export function branchCount(rows: StoredRow[], ordinal: number, text: string): number | null {
  let seen = -1;
  let count = 0;
  for (const r of rows) {
    if (r.role === "system") continue;
    count++;
    if (r.role === "assistant" && (r.content ?? "").trim() !== "") {
      seen++;
      if (seen === ordinal) return (r.content ?? "").trim() === text.trim() ? count : null;
    }
  }
  return null;
}

/** Ce que le serveur dit des fichiers de la copie (`session.branch` avec `workspace: true`). */
export type BranchFiles = {
  status?: string;
  reason?: string;
  same_files?: boolean;
  host_folder?: boolean;
  uncertain?: string[];
  uncertain_total?: number;
  skipped?: string[];
  skipped_total?: number;
  truncated?: boolean;
};

const named = (names: string[] | undefined, total: number) => {
  const shown = (names ?? []).slice(0, 3).join(", ");
  return total > 3 ? `${shown}…` : shown;
};

/** Ce que la personne doit savoir des fichiers de la copie ; vide quand elle a exactement les siens. */
export function branchNotes(f: BranchFiles | null | undefined): string[] {
  if (!f) return [];
  if (f.status !== "forked") return f.same_files ? [tr("La copie travaille sur les mêmes fichiers que l'original : {0}", f.reason ?? "?")] : [];
  const out: string[] = [];
  if (f.host_folder) out.push(tr("Le dossier de la machine n'est pas copié : les deux conversations y travaillent."));
  if (f.uncertain_total) out.push(tr("{0} fichier(s) changé(s) depuis par une commande, copié(s) dans leur état actuel : {1}", f.uncertain_total, named(f.uncertain, f.uncertain_total)));
  if (f.skipped_total) out.push(tr("{0} fichier(s) non copié(s) : {1}", f.skipped_total, named(f.skipped, f.skipped_total)));
  if (f.truncated) out.push(tr("Trop de fichiers : une partie n'est pas copiée."));
  return out;
}
