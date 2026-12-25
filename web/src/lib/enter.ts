import type { KeyboardEvent } from "react";

/**
 * Entrée envoie-t-elle ? Au clavier, oui (Maj + Entrée va à la ligne). Au doigt, non : le clavier d'un téléphone n'a pas
 * de Maj + Entrée, Entrée y va donc à la ligne et le bouton envoie (Ctrl/⌘ + Entrée envoie toujours).
 */
export const sendsOnEnter = (e: KeyboardEvent, touch: boolean): boolean =>
  e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && (!touch || e.ctrlKey || e.metaKey);
