# Sur téléphone

[Toutes les pages sur l'interface](../web.md).

<img src="../../assets/screenshots/web/chat-mobile.png" alt="Chat sur téléphone" width="320">

- **La barre du bas** montre quatre modes (Dashboard, Chat, Projets, Tâches), avec un point sur Chat quand une demande vous attend, plus **Plus** : les autres modes, la recherche, l'état de connexion et le thème.
- **Salons, Projets, Espaces partagés** : la liste puis le détail, jamais empilés, avec un retour ‹.
- **Le flux est suivi** au fil de la réponse ; remonter arrête le suivi, descendre à moins de 120 px du bas le reprend.
- **Application sur l'écran d'accueil (iPhone)** : Partager › Sur l'écran d'accueil, « Ouvrir comme app web » activé. Elle s'ouvre alors plein écran. iOS lit le manifeste à l'ajout : après une mise à jour, **supprimez l'ancien raccourci** et recréez-le.

<details>
<summary>En détail : tailles et mise en page</summary>

- Écran de 760 px au plus. Les champs de saisie font 16 px (sinon iOS zoome la page). Code : 13,5 px en bloc et 0,9 em en ligne, `text-size-adjust: 100%`. Cibles d'au moins 36 px ; les onglets des Réglages défilent au lieu de déborder.
- Les réglages du message tiennent sur une rangée qui défile sur le côté ; l'envoi reste visible à droite. Le suivi du flux s'adapte au clavier virtuel, à la coloration du code et au champ qui grandit.
- Écran d'accueil : manifeste `/manifest.webmanifest` (`display: standalone`), `apple-touch-icon.png`, `apple-mobile-web-app-capable`. Le contenu commence sous la barre d'état (`env(safe-area-inset-top)`, avec `viewport-fit: cover`), et les volets plein écran lui laissent la place (`--safe-top`). Le service worker (`/sw.js`) sert aux notifications push et, si vous l'activez, à la lecture hors connexion.

</details>

## Lecture hors connexion

Réglages › Apparence › *Lecture hors connexion* garde sur cet appareil le texte de vos 20 dernières conversations. Sans réseau, ou si le serveur est arrêté, neo ouvre alors la liste de ces copies au lieu d'une page d'erreur ; quand le serveur répond de nouveau, **Revenir à neo** ramène à la page que vous ouvriez. On lit, on n'écrit pas : pas d'image, pas de fichier, pas d'envoi. Les copies se mettent à jour à la connexion et après chaque réponse.

![Sans réseau : les dernières conversations, gardées sur le téléphone](../../assets/screenshots/web/offline-mobile.png)

- **À savoir avant d'activer** : neo ne chiffre pas ces copies. Qui ouvre ce navigateur peut les lire ; les secrets reconnus y sont masqués.
- Désactiver efface tout, et un accès retiré les efface à la connexion suivante. Il faut une page en https.
- Un navigateur peut effacer les données d'un site peu visité (Safari : au bout de 7 jours). Ajoutée à l'écran d'accueil, l'application les garde.

## Notifications

Réglages › Apparence › *Notifications sur ce téléphone*. Une notification arrive **application fermée** quand un tour de plus de 10 s se termine, qu'il échoue, ou qu'une approbation ou une question attend ; la toucher rouvre la conversation. *Envoyer un essai* vérifie la chaîne complète.

- **Répondre sans ouvrir neo** : la notification d'une approbation a deux boutons, **Autoriser une fois** et **Refuser**. Le premier n'apparaît que si la demande tient entière dans la notification ; sinon, touchez-la pour tout lire. Un accord durable ne se donne que dans l'application. Sur iPhone, Apple n'affiche pas de boutons : toucher la notification ouvre la demande.
- **iPhone** : iOS 16.4 ou plus, et neo **ajouté à l'écran d'accueil**, ouvert depuis son icône. La permission se demande sur le clic du bouton, jamais d'office.
- **Chemin** : le serveur poste au service de push du navigateur (Apple, Google, Mozilla, Microsoft), avec le message **chiffré de bout en bout** : seul le téléphone lit le titre et le texte. Le serveur doit pouvoir joindre ces hôtes en https.
- **Portée** : toutes les conversations du serveur notifient tous les appareils abonnés (32 au plus). En [mode entreprise](../enterprise.md), chacun n'est prévenu que des siennes. Un run cron ou Kanban ne notifie que s'il échoue.

<details>
<summary>En détail : stockage, protocole, API</summary>

- `<data_dir>/plugin-data/web-push/` (0600) : `vapid.pk8`, la clé du serveur (la supprimer désabonne tous les téléphones), et `subscriptions.json`. `NEO_WEBPUSH_SUBJECT` (https ou mailto) remplace le contact par défaut.
- Chiffrement RFC 8291 (`aes128gcm`), signature VAPID (RFC 8292). Hôtes : `*.push.apple.com`, `fcm.googleapis.com`… Une adresse hors des services connus est refusée à l'abonnement ; un 404/410 du service retire l'abonnement.
- `GET /api/push/web` (clé publique VAPID), `POST /api/push/web/{subscribe,unsubscribe,test}`, `POST /api/sessions/{id}/approval` (`request_id`, `choice` : `once` ou `deny`). Une demande déjà réglée ailleurs le dit.
- Abonné, l'appareil n'affiche plus les notifications « onglet caché » du navigateur. C'est indépendant du relais APNs de l'app hermex (`HERMEX_PUSH_RELAY_URL`), qui reste actif s'il est réglé.

</details>
