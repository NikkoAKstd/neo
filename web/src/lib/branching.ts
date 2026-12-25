// « Reprendre à partir d'ici » : trouver combien de messages (hors système) du serveur précèdent et incluent
// la réponse de l'assistant qu'on a sous les yeux. Pure, testée dans branching.test.ts.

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
