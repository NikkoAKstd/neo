// Le registre des saisies non enregistrées : chaque écran y déclare la sienne (`useUnsaved`), et tout ce qui le ferme
// sans passer par un lien (onglet, palette, bouton Fermer) demande `mayLeave()` d'abord. Pur, testé dans unsaved.test.ts.

const open = new Set<symbol>();

/** Déclare une saisie en cours ; rend la fonction qui la retire. */
export function holdUnsaved(): () => void {
  const id = Symbol("unsaved");
  open.add(id);
  return () => void open.delete(id);
}

export const hasUnsaved = (): boolean => open.size > 0;

/** Peut-on partir ? Oui s'il n'y a rien à perdre ; sinon, ce que répond `ask`. */
export async function mayLeaveWith(ask: () => Promise<boolean>): Promise<boolean> {
  return hasUnsaved() ? ask() : true;
}
