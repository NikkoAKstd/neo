import { tr } from "@/lib/i18n";
// « Commiter » depuis les fichiers modifiés par l'agent : le chemin d'un fichier relatif au dépôt, et ce qu'on demande
// au modèle pour rédiger le message. Pures, testées dans commitflow.test.ts.

/** Le chemin de `path` relatif à la racine `root` du dépôt ; `null` quand il n'est pas dessous. Un chemin déjà relatif reste tel quel. */
export function relativeTo(root: string, path: string): string | null {
  const r = root.replace(/\/+$/, "");
  if (!path.startsWith("/") && !path.startsWith("@")) return path.replace(/^\.\//, "") || null;
  if (path === r) return null;
  return path.startsWith(`${r}/`) ? path.slice(r.length + 1) : null;
}

/** Les fichiers à indexer : relatifs, sans doublon ; `skipped` : ceux qui sortent du dépôt. */
export function splitByRepo(root: string, paths: string[]): { rel: string[]; skipped: string[] } {
  const rel: string[] = [];
  const skipped: string[] = [];
  for (const p of paths) {
    const r = relativeTo(root, p);
    if (r === null) skipped.push(p);
    else if (!rel.includes(r)) rel.push(r);
  }
  return { rel, skipped };
}

/** Une première ligne de message à garder si le modèle n'a rien rendu d'utile. */
export const fallbackMessage = (rel: string[]): string => (rel.length === 1 ? `Modifie ${rel[0]}` : tr("Modifie {0} fichiers", rel.length));
