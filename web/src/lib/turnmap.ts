import { tr } from "@/lib/i18n";
// Sommaire d'une longue conversation : un repère par message de la personne. Pures, testées dans turnmap.test.ts.

/** Au moins ce nombre de tours pour qu'un sommaire serve à quelque chose. */
export const MIN_TURNS = 4;

/** Le tour affiché : le dernier dont le haut est passé sous le bord supérieur (marge `offset`). 0 avant le premier. */
export function activeTurn(tops: number[], scrollTop: number, offset = 120): number {
  let a = 0;
  for (let i = 0; i < tops.length; i++) if (tops[i]! <= scrollTop + offset) a = i;
  return a;
}

/** Début lisible d'un message pour l'info-bulle d'un repère. */
export function turnLabel(text: string, n = 60): string {
  const t = text.replace(/\s+/g, " ").trim();
  return t.length > n ? `${t.slice(0, n - 1).trimEnd()}…` : t || tr("(message vide)");
}
