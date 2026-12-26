import { tr } from "@/lib/i18n";
// « Quoi de neuf » : les nouveautés de l'interface, chacune avec un bouton « Montre-moi » qui ouvre l'écran concerné
// et fait clignoter l'élément (`data-tour="…"`). Liste écrite à la main, ordonnée de la plus récente à la plus ancienne ;
// le navigateur retient jusqu'où on a lu (`neo.whatsnew.seen` = identifiant de la plus récente lue).

export type News = { id: string; title: string; what: string; href: string; tour: string };

export const NEWS: News[] = [
  { id: "show-task", title: tr("Montrez, neo apprend"), what: tr("Faites une tâche vous-même sur le bureau isolé : neo en fait un skill. Bouton +, si votre serveur a ce bureau."), href: "/", tour: "plus-menu" },
  { id: "office", title: tr("Le bureau"), what: tr("Vos agents en pixel art à bord d'un vaisseau : branchés quand ils travaillent, débranchés quand ils sont libres."), href: "/today/", tour: "office" },
  { id: "search-all", title: tr("Une seule recherche, partout"), what: tr("Conversations, documents, tâches, mémoire et artefacts, avec le passage trouvé."), href: "/today/", tour: "search" },
  { id: "offline", title: tr("Relisez sans réseau"), what: tr("Vos 20 dernières conversations, gardées sur cet appareil si vous le voulez."), href: "/settings/?tab=appearance", tour: "offline" },
  { id: "month-report", title: tr("Le bilan du mois"), what: tr("Ce qui a coûté cher, et où un modèle moins cher aurait pu suffire. Réglages, Usage."), href: "/settings/?tab=analytics", tour: "month-report" },
  { id: "live-tries", title: tr("Essayez vos comptes"), what: tr("Le Docteur se sert une fois de chaque modèle et de chaque compte, et dit ce qui marche."), href: "/settings/?tab=system", tour: "live-tries" },
  { id: "compare", title: tr("Comparez deux modèles"), what: tr("Posez une question à deux ou trois modèles, puis continuez avec la meilleure réponse."), href: "/", tour: "plus-menu" },
  { id: "voice-chat", title: tr("Parlez avec Neo"), what: tr("Le bouton du composeur ouvre une conversation vocale : vous parlez, il répond à voix haute, mains libres."), href: "/", tour: "voice-chat" },
  { id: "oracle-day", title: tr("Le brief connaît votre journée"), what: tr("Ajoutez un agenda et une boîte mail aux réglages d'Oracle : il les lit, sans rien envoyer."), href: "/oracle/", tour: "oracle" },
  { id: "review-pr", title: tr("Neo relit la PR d'un collègue"), what: tr("Il prépare des commentaires ligne par ligne ; vous les corrigez, puis vous les envoyez."), href: "/code/", tour: "review-pr" },
  { id: "neo", title: tr("Hermes-rust s'appelle neo"), what: tr("Nouveau nom, nouvelles couleurs, et Iris devient Oracle. Vos conversations et vos réglages sont là ; la commande est maintenant neo."), href: "/oracle/", tour: "oracle" },
  { id: "spaces-in-projects", title: tr("Les espaces partagés sont dans Projets"), what: tr("Qui a accès à un projet partagé, et pourquoi, se lit dans sa fiche ; « Nouvel espace partagé » est au-dessus de la liste."), href: "/projects/", tour: "new-space" },
  { id: "journal-actions", title: tr("Le Journal propose des actions"), what: tr("Relancer une tâche en échec, ouvrir la conversation, ajouter vos propres lignes avec la commande neo feed post."), href: "/today/", tour: "feed" },
  { id: "health", title: tr("Pastille de santé"), what: tr("Verte, ambre ou rouge au pied de la barre latérale : le résumé du docteur, un clic mène aux détails."), href: "/today/", tour: "health" },
  { id: "project-color", title: tr("Une couleur par projet"), what: tr("Huit teintes dans la fiche du projet, rappelées dans la liste."), href: "/projects/", tour: "proj-colors" },
  { id: "dictate", title: tr("Dictée vocale"), what: tr("Le bouton micro du composeur transcrit ce que vous dites dans le brouillon (si la transcription est configurée)."), href: "/", tour: "dictate" },
  { id: "avatar", title: tr("Agents en pixel art"), what: tr("Chaque agent a son personnage ; cliquez son visage dans Réglages pour le modifier."), href: "/settings/?tab=profiles", tour: "avatar" },
];

export const SEEN_KEY = "neo.whatsnew.seen";

/** Les nouveautés pas encore lues, d'après l'identifiant de la plus récente lue (tout est nouveau si rien n'est retenu). */
export function unread(seen: string | null, news: News[] = NEWS): News[] {
  if (!seen) return news;
  const i = news.findIndex((n) => n.id === seen);
  return i < 0 ? news : news.slice(0, i);
}

/** Le lien d'un « Montre-moi » : l'écran, puis l'élément à repérer en paramètre. */
export const tourHref = (n: News): string => `${n.href}${n.href.includes("?") ? "&" : "?"}tour=${encodeURIComponent(n.tour)}`;

/** Un nom d'élément valide (lettres, chiffres, tirets) : il finit dans un sélecteur CSS. */
export const tourName = (raw: string | null): string | null => (raw && /^[a-z0-9-]{1,40}$/.test(raw) ? raw : null);
