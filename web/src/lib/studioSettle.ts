// Les enregistrements automatiques du Studio encore en route. Fermer un éditeur attend qu'ils soient finis : le cadre
// de draw.io ou d'Excalidraw doit vivre assez longtemps pour rendre l'aperçu, et la page doit relire la bonne version.

const savers = new Set<() => Promise<void>>();

/** Inscrit un éditeur ouvert (sa fonction envoie ce qui attend et se résout quand plus rien n'est en route). */
export function registerSaver(flush: () => Promise<void>): () => void {
  savers.add(flush);
  return () => void savers.delete(flush);
}

/** Attend les enregistrements en cours, `maxMs` au plus (un serveur muet ne doit pas bloquer la fermeture). */
export async function settleStudio(maxMs = 6000): Promise<void> {
  if (!savers.size) return;
  let t: ReturnType<typeof setTimeout> | undefined;
  const limit = new Promise<void>((r) => (t = setTimeout(r, maxMs)));
  await Promise.race([Promise.all([...savers].map((f) => f().catch(() => undefined))), limit]);
  clearTimeout(t);
}
