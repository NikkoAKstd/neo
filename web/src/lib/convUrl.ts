// L'adresse du chat dit quelle conversation est ouverte (`/?id=…`) : recharger la page, revenir en arrière ou ouvrir un
// lien ramène au même endroit. Pures, testées dans convUrl.test.ts ; branchées par `useConversationUrl`.

import { OPEN_PARAM } from "./webpush";

const PARAM = "id";

/** La conversation que demande une adresse (`?id=`, ou `?resume=` d'une notification), ou null. */
export function wantedFrom(search: string): string | null {
  const q = new URLSearchParams(search);
  return q.get(PARAM) || q.get(OPEN_PARAM) || null;
}

/** La même adresse, avec (ou sans) la conversation ouverte ; les autres paramètres restent. */
export function withConversation(href: string, storedId: string | null): string {
  const u = new URL(href);
  u.searchParams.delete(OPEN_PARAM);
  if (storedId) u.searchParams.set(PARAM, storedId);
  else u.searchParams.delete(PARAM);
  return u.href;
}

/**
 * Faut-il une nouvelle entrée d'historique ? Oui quand la personne passe d'une conversation à une autre (ou à un écran
 * vide) : « précédent » y revient. Non quand l'adresse ne fait que se compléter : premier message, retour au chat.
 */
export const isNavigation = (from: string | null, to: string | null, fromDraft: boolean): boolean => from !== to && !(fromDraft && !from) && !!(from || to);
