import { tr } from "@/lib/i18n";
// Jauge de contexte : seuils et conseils. Pures, testées dans context.test.ts.

export type ContextTone = "ok" | "warn" | "hot";

/** Sous 70 % tout va bien ; de 70 à 85 % le contexte se remplit ; au-delà, la compression automatique approche. */
export function contextTone(pct: number): ContextTone {
  if (pct >= 85) return "hot";
  if (pct >= 70) return "warn";
  return "ok";
}

export function contextAdvice(pct: number): string {
  switch (contextTone(pct)) {
    case "hot":
      return tr("Presque plein : le serveur va compresser l'historique tout seul. Compresser maintenant vous laisse choisir le moment.");
    case "warn":
      return tr("Le contexte se remplit. Compresser résume l'historique pour libérer de la place.");
    default:
      return tr("Assez de place pour continuer.");
  }
}

/** Longueur de l'arc d'un anneau de rayon `r` rempli à `pct` % (0..100). */
export function arcLength(pct: number, r: number): number {
  return (2 * Math.PI * r * Math.min(100, Math.max(0, pct))) / 100;
}
