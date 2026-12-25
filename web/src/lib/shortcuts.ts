import { tr } from "@/lib/i18n";
// Les raccourcis clavier de la WebUI, en un seul endroit : la feuille d'aide les affiche. Pures, testées dans
// shortcuts.test.ts (chaque raccourci a un libellé et au moins une touche).

export type Shortcut = { keys: string[][]; label: string };
export type ShortcutGroup = { title: string; items: Shortcut[] };

/** Le raccourci de la palette, comme il se tape ici. */
export const paletteKey = (): string => (isMac() ? "⌘ K" : "Ctrl K");

/** `mac` : ⌘ à la place de Ctrl. Chaque entrée de `keys` est une alternative (« Ctrl K » ou « ⌘ K »). */
export function shortcutGroups(mac: boolean): ShortcutGroup[] {
  const mod = mac ? "⌘" : "Ctrl";
  return [
    {
      title: tr("Partout"),
      items: [
        { keys: [[mod, "K"]], label: tr("Ouvrir la palette de commandes") },
        { keys: [["?"]], label: tr("Afficher cette aide") },
        { keys: [[tr("Échap")]], label: tr("Fermer un menu, une fenêtre ou la recherche") },
      ],
    },
    {
      title: tr("Conversation"),
      items: [
        { keys: [[tr("Entrée")]], label: tr("Envoyer (pendant un tour : mettre en file d'attente)") },
        { keys: [[tr("Maj"), tr("Entrée")]], label: tr("Aller à la ligne") },
        { keys: [["↑"], ["↓"]], label: tr("Champ vide : reprendre un message déjà envoyé") },
        { keys: [[tr("Échap")]], label: tr("Pendant un tour, depuis le champ : arrêter") },
        { keys: [[mod, "F"]], label: tr("Rechercher dans la conversation") },
        { keys: [["Alt", "L"]], label: tr("Mode lecture (masque le rail et la liste)") },
        { keys: [[tr("Entrée")], [tr("Maj"), tr("Entrée")]], label: tr("Dans la recherche : résultat suivant ou précédent") },
      ],
    },
    {
      title: tr("Approbations"),
      items: [
        { keys: [["O"], ["S"], ["A"]], label: tr("Une fois, pour la session, toujours") },
        { keys: [["N"]], label: tr("Refuser") },
        { keys: [["Alt", "lettre"]], label: tr("Les mêmes depuis le champ de saisie") },
      ],
    },
    {
      title: tr("Volet des fichiers"),
      items: [{ keys: [[tr("Échap")]], label: tr("Fermer le fichier ouvert, puis réduire le volet") }],
    },
  ];
}

export const isMac = (): boolean => typeof navigator !== "undefined" && /mac|iphone|ipad/i.test(navigator.platform || navigator.userAgent);
