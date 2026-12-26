# Interface web (chat, projets, salons et mode CLI dans le navigateur)

Une interface Next.js (`web/`) pour parler à l'assistant depuis votre navigateur, alors que neo tourne sur un serveur. **Elle est servie par `neo-server` lui-même** : une seule adresse (celle de `tailscale serve`), une seule origine pour la page, l'API et le WebSocket, rien d'autre à exposer.

```
navigateur --https--> tailscale serve --loopback--> neo-server :9119
                      ajoute l'identité             sert la page, /api et /api/ws
```

Les modes sont dans un bandeau à gauche : **Dashboard** en haut, puis trois groupes (Converser, Automatiser, Système). Sur un écran étroit (moins de 1100 px), le bandeau se replie sur ses icônes ; sur téléphone, il devient une barre en bas de l'écran. Le thème est sombre par défaut ; le clair, ou celui du système, se choisit au pied du bandeau. Les polices sont servies par le serveur, sans appel externe ; le système de design est décrit dans [`DESIGN.md`](../../DESIGN.md).

| Mode | Adresse | Ce que c'est |
|---|---|---|
| **Chat** | `/` | Comme l'app : liste des sessions (filtre, épingler, renommer, archiver, supprimer), conversation en Markdown, outils repliables, cartes d'approbation et questions `clarify`, bouton Arrêter, case `yolo`, contexte utilisé. |
| **Dashboard** | `/today/` | Tableau de bord en **widgets** : Maintenant, Plan en cours, À venir (cron), Tâches (Kanban), Métriques, Dépenses, Reprendre, Serveur, **Journal** (les derniers événements du serveur : fins de tâches planifiées, Kanban terminé ou bloqué, tours en échec, sous-agents ; `GET /api/feed`, bornés aux 1000 plus récents, sans contenu de conversation). « Personnaliser » : ajouter, retirer, ordonner (glisser ou flèches), une ou deux colonnes ; chaque widget a ses filtres (période, mesure, vue et modèles pour les Métriques ; période et vue jour / modèle / agent pour les Dépenses ; colonnes et tableau pour les Tâches…). La disposition est enregistrée sur le serveur (réglages de l'agent par défaut, clé `webui.today_layout`), donc retrouvée d'un navigateur à l'autre ; le navigateur en garde une copie (`neo.today.layout`) pour l'affichage immédiat et hors ligne. |
| **Le bureau** | `/office/` | Vos agents en pixel art à bord d'un vaisseau, branchés ou non, et ce qu'ils font maintenant. S'ouvre depuis le Dashboard. |
| **Projets** | `/projects/` | Dossiers de l'hôte regroupant des sessions ; partage entre agents ; déplacer une session. Un projet relié à un **espace partagé** (dossier de travail commun) montre dans sa fiche **qui a accès aux fichiers** (propriétaire, ou invité en lecture seule / lecture et écriture ; un `rw` porte l'avertissement « peut lancer des commandes »). Partager un projet ne fait que le **montrer** : le droit sur les fichiers de l'espace est une invitation, donnée agent par agent dans « Partager » (aucun accès, lecture seule ou lecture et écriture), ses **salons** (créer, ouvrir) et la suppression de l'espace. Un espace sans projet est listé sous « Espaces partagés sans projet » (accès, projets dans cet espace, salons). « Nouvel espace partagé » crée un espace. |
| **Salons** | `/rooms/` | Plusieurs agents (bots) qui se répondent par `@handle`. Un salon créé depuis un espace renvoie vers lui et **en suit les membres** : un agent invité y entre, un agent exclu (ou qui quitte l'espace) en sort, avec son historique intact. Un salon aux membres choisis à la main, ou créé avant, ne suit pas : un bandeau signale l'agent qui a rejoint l'espace et propose un nouveau salon avec les membres actuels. |
| **Tâches** | `/kanban/` | Tableaux Kanban : tâches confiées à des agents. |
| **Récurrentes** | `/cron/` | Tâches planifiées (cron), décrites en clair (« Chaque jour à 08:30 »). Une tâche créée ici suit **le fuseau de votre navigateur** ; une tâche créée ailleurs (l'agent, l'app) garde le sien, affiché quand il diffère (« heure de UTC »), et l'éditeur propose de la passer dans le vôtre. Une tâche peut travailler dans un **workspace partagé** (champ « Espace de travail ») : ses outils fichiers et shell agissent sur ce workspace, **sans rien déclarer dans `tools.roots`** ; l'agent de la tâche doit en être owner ou membre (sinon l'exécution échoue avec un message clair, elle n'écrit jamais ailleurs). Sans choix : l'espace privé de l'agent. Elle peut aussi livrer son résultat dans un salon. L'onglet **Résultats** est la boîte de réception des exécutions terminées : les non lues sont comptées sur le menu, « Répondre » reprend la conversation de l'exécution, « Tout marquer comme lu » vide le compteur (état commun à tous les utilisateurs du serveur). La planification se choisit (chaque jour, certains jours, chaque mois, toutes les N heures, une seule fois…) et se relit en clair avant d'enregistrer ; « Avancé » garde le cron à cinq champs. |
| **Mémoire** | `/memory/` | `MEMORY.md`, `USER.md` et âme (soul) d'un agent. |
| **Fichiers** | `/files/` | Dossiers de l'hôte (`tools.roots`) et Git. |
| **Réglages** | `/settings/` | Onglets : modèles, apparence (dont la **langue** : français, anglais ou celle du navigateur), skills (commandes personnalisées, hub, curateur), MCP (ajout et suppression de serveurs par un administrateur), plugins (dont la marketplace, voir ci-dessous), agents, configuration et clés (noms seulement), usage, système, **organisation** (administrateurs : mode de déploiement, utilisateurs, journal d'audit, copies de la base ; voir [`enterprise.md`](enterprise.md)). |
| **CLI** | `/cli/` | Un terminal : le REPL de `neo` (`docs/fr/cli.md`) rejoué dans le navigateur. |

> **Langue.** L'interface existe en français et en anglais. Par défaut elle suit la langue du navigateur (français pour un navigateur en français, anglais sinon) ; Réglages › Apparence › Langue la fixe (mémorisée dans le navigateur, `neo.locale`). La page arrive **déjà dans la bonne langue** : `npm run build` (`web/scripts/build.mjs`) pré-rend l'interface deux fois, en français (`out/`) et en anglais (`out/_en/`, mêmes scripts), et le serveur sert la version anglaise d'après le cookie `neo.locale` (posé par le choix de langue) ou, à défaut, `Accept-Language` ; React n'a rien à refaire au chargement (`npm run build -- --fr-only` : le français seul, plus rapide). Côté code, un texte visible s'écrit en français dans `tr("…")` (`web/src/lib/i18n.ts`) et sa traduction va dans `web/src/lib/i18n.en.ts` ; un texte sans traduction reste en français. `node web/scripts/i18n-wrap.cjs --dry` signale les textes oubliés.

![Dashboard en anglais : la page est pré-rendue dans la langue du visiteur](../assets/screenshots/web/today-en.png)

> **Couleurs.** Réglages › Apparence › *Couleurs* personnalise l'interface avec une palette pour le thème **sombre** et une pour le **clair** : accent (avec six teintes proposées), fond, volets, cartes, texte, texte atténué, bordures. Les teintes voisines (survol, bulle, code, relief des boutons) en sont déduites ; un aperçu suit chaque changement et le contraste (WCAG AA, 4,5:1) est contrôlé. Le choix reste **dans ce navigateur** (`neo.colors` et sa feuille de style toute faite `neo.colors.css`, posée avant le premier affichage : pas d'éclair), rien n'est envoyé au serveur. « Rétablir » ramène une couleur, ou toute la palette, à la valeur d'origine. **Exporter mes couleurs comme mod** (en bas de la section) télécharge un `.zip` : un dossier `<nom>/` avec `plugin.yaml` et `theme.json` (seules les palettes modifiées, jetons autorisés des mods d'interface). Dézippé dans `<données>/plugins/` ou publié dans un dépôt Git ajouté comme source de la marketplace, il s'active dans Plugins et s'applique alors à tous les navigateurs du serveur (voir « Mods d'interface »). Code : `web/src/lib/colors.ts`, `web/src/components/settings/ColorsPanel.tsx`.

![Réglages › Apparence › Couleurs](../assets/screenshots/web/settings-colors.png)

> **Agent = profil.** L'interface parle d'« agents » ; côté serveur, l'API, `config.yaml` et les RPC gardent le mot `profile`/`profiles`. Chaque agent a un **personnage en pixel art** (grille 16×16) : Réglages → Agents, un clic sur son visage ouvre l'éditeur (tenue, peau, coiffure, couleur des cheveux, visage, accessoire, ou « Au hasard »). Sans choix, un personnage est tiré du nom de l'agent, donc toujours le même ; le choix est gardé dans le dossier de l'agent (`assets/pixel-avatar.json` ; `avatar` dans `GET /api/profiles`, `PUT /api/profiles/{nom}/avatar`). Le visage s'affiche dans le sélecteur d'agent et sous le titre de la conversation. La page **Aide** s'ouvre sur **Quoi de neuf** : chaque nouveauté de l'interface a un bouton **Montre-moi** qui ouvre l'écran concerné et fait clignoter l'élément (adresse `?tour=nom`, élément `data-tour`) ; le badge « nouveau » disparaît une fois la page quittée (mémoire du navigateur). Chaque projet peut avoir une **couleur** (huit teintes, dans la fiche du projet) : une pastille la rappelle dans la liste. Au pied de la barre latérale, une **pastille de santé** (verte, ambre ou rouge) résume le docteur ; l'infobulle ajoute la mémoire du serveur et les tours en cours, un clic ouvre Réglages → Système (`?tab=system`) ; elle n'apparaît pas aux comptes sans accès au docteur. Une **pastille** sur « Dashboard » dans le bandeau signale les événements du Journal pas encore vus.

## Aperçu

Captures générées par [`scripts/screenshots`](../../scripts/screenshots/README.md) sur des données fictives (liste dans [`docs/assets/screenshots/manifest.json`](../assets/screenshots/manifest.json)).

**Dictée vocale.** Un bouton micro dans le composeur (à côté du trombone) enregistre, puis insère le texte transcrit dans le message sans l'envoyer. Il n'apparaît que si le serveur déclare `routing.voice` (un modèle de transcription `openai-compatible` avec sa clé), si le navigateur a un micro et si la page est en HTTPS ou sur `localhost` (`getUserMedia` l'exige, y compris derrière `tailscale serve`). L'audio passe par `POST /api/audio/transcribe` : aucune clé dans le navigateur.

**Chat.** Le premier écran propose l'agent et le projet sous le titre, le modèle sous la zone de saisie. La barre du composer reste légère (comme dans l'app Claude) : un bouton **+**, la pastille du modèle, le micro et l'envoi. **+** *ajoute* : sur ordinateur, une **image** (PNG, JPEG, GIF, WebP ; ou une capture collée) ou un **fichier** (document, code, texte ; ou déposé sur la conversation) ; sur téléphone, **Prendre une photo** (appareil photo), **Photothèque** (les photos de l'appareil, un HEIC d'iPhone est converti en JPEG) et **Joindre un fichier** ; puis *Mode plan*, *Valider le plan*, l'espace partagé. La pastille du modèle (avec l'effort, ex. « Moyen », et un point orange quand l'autonomie est « libre ») *règle* : modèle, effort, vitesse et **autonomie** (demander / équilibrée / libre : à quel point l'agent demande avant d'agir). Les salons ont la même pastille « Réglages ». La session s'ouvre à l'envoi du premier message. « Ne plus demander d'accord dans cette conversation » (menu « … ») remplace l'ancien Yolo ; un badge « Sans confirmation » rappelle qu'il est actif.

![Chat : premier écran, réglages avant d'écrire](../assets/screenshots/web/chat-home.png)

![Chat : conversation avec réponse en Markdown (tableau, code)](../assets/screenshots/web/chat-conversation.png)

![Chat : conversation, thème clair](../assets/screenshots/web/chat-conversation-light.png)

![Chat : la pastille du modèle ouvre ses réglages](../assets/screenshots/web/chat-options.png)

**Effort de raisonnement.** Le sélecteur n'offre que les niveaux que le modèle accepte (déclarés dans `reasoning_levels`, sinon publiés par le provider, sinon connus de la table intégrée) et dit ce que chacun change. Un Claude ou un GPT récent en a cinq ou six, un DeepSeek trois : *Faible*, *Élevé*, *Maximal*. *Automatique* laisse Neo prendre le niveau médian ; un harnais externe (Claude Code, Codex…) garde alors le sien. Un modèle sans raisonnement n'a pas de sélecteur ; un modèle inconnu propose faible, moyen et élevé. La règle complète est dans [config.md](config.md).

![Chat : le sélecteur d'effort](../assets/screenshots/web/chat-effort.png)

**Sur téléphone.** Les conversations sont en 16 px, le reste en 14 px environ, jamais sous 13 px, et tout ce qui se touche fait au moins 44 px de haut. La densité (Réglages › Apparence) agit aussi sur le téléphone : 15 px en *compacte*, 17 px en *confortable*.

**Écran de l'agent.** Quand l'agent se sert d'un programme à fenêtres, le volet *Écran de l'agent* le montre en direct, à côté de la conversation. Vous pouvez **prendre la main**, faire un geste vous-même, puis la rendre. Installation et règles : [un écran pour l'agent](computer-use.md). Vous pouvez aussi lui [montrer une tâche](computer-use.md#montrer-une-tâche), dont il fait un skill.

**Raisonnement du modèle.** Certains modèles publient leur réflexion avant de répondre. Par défaut elle est **masquée** : pendant l'attente, vous voyez seulement « Réflexion… 12 s ». Réglages › Apparence › *Raisonnement du modèle* permet de la garder *repliée* (une ligne à ouvrir) ou *affichée* ; la palette (Ctrl K, « raisonnement ») aussi. Le choix est retenu dans le navigateur ; le défaut de tout le monde se règle dans la [configuration](config.md#interface--ce-que-linterface-web-montre).

![Réglages › Apparence : raisonnement du modèle, masqué par défaut](../assets/screenshots/web/settings-appearance.png)

L'animation de la barre se choisit dans Réglages › Apparence › *Animation de l'effort* (pixels, par défaut, particules, chevrons, montagnes, neurones ou synthwave). Les trois couleurs de chaque scène s'y modifient, à la main ou depuis une palette proposée ; *Rétablir* rend celles d'origine. Le tout est mémorisé dans le navigateur ; la scène se fige quand le système demande moins de mouvement.

![Réglages : animation de l'effort](../assets/screenshots/web/settings-effort-animation.png)

**Mode Matrix.** Juste sous l'effort, l'interrupteur *Mode Matrix* laisse l'agent **décomposer le travail** : il cherche d'abord la liste des éléments (fichiers, pages, questions), lance un sous-agent par élément, fait vérifier les trouvailles par d'autres, et ne ramène dans la conversation que la synthèse. Utile quand la même étape vaut pour beaucoup d'éléments (auditer, migrer, comparer, relire) ; pour une petite tâche, l'agent travaille seul comme d'habitude. Un signe vert sur la pastille du modèle rappelle que le mode est actif. Pour un seul message, écrivez « mode Matrix » dedans (« relis tous les tests en mode Matrix ») ; `/matrix [on|off]` fait la même chose que l'interrupteur. Il faut les outils (`tools.enabled`). Chaque agent est facturé comme une conversation : `routing.delegation` leur donne un modèle moins cher, et une carte demande votre accord au-delà de 25 agents (réglable, voir [config.md](config.md)).

![Chat : le mode Matrix, sous l'effort](../assets/screenshots/web/chat-matrix.png)

Pendant le travail, un panneau au-dessus du message montre une ligne par phase et **un signe par agent** : il change tant que l'agent travaille, se fige une fois l'agent terminé, devient une croix s'il a échoué. *Suspendre* laisse finir les agents au travail sans en lancer d'autres, *Arrêter* s'arrête là et rapporte ce qui est fait, *Voir les agents* donne le détail et permet d'en arrêter un seul : sous un agent qui n'a pas abouti, la raison (l'erreur du fournisseur de modèle, par exemple), et pour chacun un bouton *Journal* avec ses appels d'outils et ses erreurs. Les journaux sont gardés en mémoire, pour les derniers agents seulement. Vous pouvez continuer la conversation pendant ce temps ; le rapport arrive de lui-même. Une dispersion survit à un redémarrage du serveur (mise à jour, plantage) : elle continue d'elle-même, les résultats déjà là sont gardés et les agents coupés repartent de leur propre historique. Un agent qui attendait votre accord le redemande. Elle revient **en pause**, en disant pourquoi, si le serveur est resté arrêté plus d'un jour, s'il a redémarré plusieurs fois sans qu'aucun agent n'aboutisse, ou si le compte à qui elle appartient a été fermé : *Reprendre* la relance.

![Chat : une dispersion en cours](../assets/screenshots/web/chat-matrix-run.png)

![Chat : le menu « + » joint une image ou un fichier et porte le mode plan](../assets/screenshots/web/chat-plus.png)

**Commandes « / »** : taper `/` en début de message ouvre la liste des commandes de l'interface, des vôtres et des skills du profil (flèches, Entrée ou Tab pour choisir, Échap pour fermer). Commandes : `/compact` (compresse le contexte), `/new`, `/title <titre>`, `/model [nom]`, `/plan [on|off]`, `/matrix [on|off]`, `/yolo [on|off]`, `/undo`, `/apprendre` ou `/skill` (relit la conversation : retient ce qui compte en mémoire et crée un skill si une procédure se réutilise ; aussi dans le menu « + » : « Apprendre de cette conversation »), `/help`. Une commande ne part jamais au modèle ; un `/mot` inconnu n'est pas envoyé non plus. Une **commande personnalisée** (étiquette « perso ») ou un skill part comme un message et le serveur le déroule ; le texte de la commande est replié sous votre message.

![Chat : « / » ouvre la liste des commandes et des skills](../assets/screenshots/web/chat-slash.png)

![Chat sur téléphone : le menu « + » propose l'appareil photo, la photothèque et les fichiers](../assets/screenshots/web/chat-mobile-plus.png)

**Onglets.** Dès que vous avez ouvert deux conversations, une rangée d'onglets (six au plus, gardés dans le navigateur) permet de passer de l'une à l'autre d'un clic et de les fermer. Un point dit où en est chacune, ouverte ou non : pulsant pour un tour en cours, orange quand l'agent attend votre réponse ou votre accord, vert pour une réponse non lue. La liste des conversations le dit aussi (« En cours… », « Attend votre réponse »). L'état des autres conversations vient du serveur (`session.active_list`, relu toutes les 4 s, 15 s quand la page est cachée).

**Une demande ne passe plus inaperçue.** Sans réponse, le serveur refuse une demande d'accord au bout de quelques minutes. Quand une conversation que vous ne regardez pas attend un accord ou une réponse, un **bandeau** le dit sur toutes les pages (« Répondre » y mène, « Plus tard » le masque pour cette demande), avec le badge de l'entrée Chat, le titre de l'onglet du navigateur et, page cachée, une notification si vous les avez activées. Quand c'est un agent d'un **salon** qui attend, le bandeau nomme le salon, « Répondre » l'ouvre, et le nombre s'affiche sur l'entrée Salons (`room` dans `session.active_list`).

**Carte d'accord.** Pour un fichier, elle montre ce qui sera écrit (le contenu, ou les lignes retirées et ajoutées) ; pour une commande, la commande. Elle rappelle ce que couvrent « Pour la session » et « Toujours », et le temps qu'il reste avant le refus automatique, y compris quand on rejoint une demande déjà ouverte. Dans la demi-seconde où une carte apparaît, clics et touches sont ignorés : un double clic sur la précédente n'approuve pas la suivante.

**Ne plus demander ce que vous acceptez toujours.** Quand vous avez accepté trois fois la même commande, la carte suivante propose une règle : *Accepter et ne plus demander pour* `cargo test …`. Rien ne change tant que vous n'appuyez pas. La règle est étroite :

- elle ne vaut que pour vos conversations, avec cet agent, dans ce dossier ;
- `…` remplace d'autres noms (un test, un paquet, un fichier du dossier), et seulement pour les outils de développement courants (`cargo test`, `git diff`, `pytest`, `ls`…) ; toute autre commande est couverte à la lettre ;
- une option que la règle ne montre pas demande toujours, comme une commande dangereuse, enchaînée, redirigée, ou qui installe des paquets ;
- elle ne sert jamais à une tâche planifiée, ni quand la conversation a lu du contenu extérieur (web, e-mail).

Un refus remet le compte à zéro. Vos règles, avec le nombre de fois où chacune a servi, sont en bas de Réglages › **Agents**, où vous pouvez les retirer. `approvals.suggest_rules: false` désactive le tout ([config.md](config.md)).

![Chat : au bout de trois fois, la carte propose de ne plus demander](../assets/screenshots/web/chat-approval-rule.png)

**Clavier.** Dans un champ vide, flèche haut reprend votre dernier message (puis les précédents) ; pendant un tour, Échap depuis le champ arrête l'agent. `?` affiche tous les raccourcis.

**Recherche.** La recherche de la liste porte sur les messages ; cliquer un résultat ouvre la conversation **sur le passage trouvé**, surligné, avec la barre de recherche pour aller aux suivants. Échap ou ✕ efface la recherche.

**Première visite.** Si le modèle proposé n'a pas de clé d'API, l'écran vide le dit et permet de la coller sur place (administrateur ; elle est rangée dans le coffre du serveur, puis essayée). Si le coffre n'est pas configuré, il indique la ligne à ajouter dans `.env`. Un compte refusé voit son identifiant et ce qu'il faut ajouter à `auth.allowed_logins`.

![Chat : onglets des conversations ouvertes](../assets/screenshots/web/chat-tabs.png)

**Mentions.** Tapez `@` au début d'un mot dans le composeur : une liste propose les agents puis les conversations récentes (filtrée sans accents ni casse ; flèches, Entrée ou Tab pour choisir, Échap pour fermer). Un agent s'insère en `@nom` ; une conversation en référence lisible `« titre » (conversation <id>)` que l'agent peut retrouver avec son outil de recherche de sessions. Le composeur est un champ de texte simple : la mention reste du texte, pas une puce graphique, et rien n'est envoyé ni lancé tant que vous n'avez pas validé.

![Chat : liste des mentions @](../assets/screenshots/web/chat-mentions.png)

**Bifurquer.** Depuis une réponse, ou pour toute la conversation (menu « … »), une copie s'ouvre avec **ses propres fichiers**, tels qu'ils étaient à ce moment ; l'original ne bouge pas. Un dossier de la machine n'est pas copié : les deux conversations y travaillent. Une ligne le dit, et nomme les fichiers qui n'ont pas pu être remis en l'état (`tools.checkpoints.enabled` garde ce qu'il faut pour cela).

**Régénérer et modifier.** Sous la dernière réponse, *Régénérer* retire l'échange (message et réponse) puis renvoie votre message ; au survol de votre dernier message, le crayon le retire (après confirmation) et remet son texte dans la zone de saisie pour le corriger. Rien de tout cela pendant un tour. Un éclair sur la pastille du modèle signale le **mode rapide** actif.

**Mode plan.** Dans le menu **+**, l'interrupteur *Mode plan* met la conversation en lecture seule : l'agent explore, puis soumet un plan. Il s'affiche en Markdown dans une carte avec *Approuver et exécuter* (le mode plan se lève et l'agent agit) ou *Continuer à planifier* (avec un commentaire facultatif pour réviser). Il faut que les outils soient activés (`tools.enabled`), et la conversation créée après la mise à jour du serveur. Ne pas confondre avec *Valider le plan*, qui relit la liste d'étapes (`todo_list`).

![Chat : mode plan activé dans les options](../assets/screenshots/web/chat-plan-mode.png)

**Fichiers modifiés.** Menu « … » de la conversation → *Fichiers modifiés par l'agent* (ou « Revoir et rétablir » sous une réponse qui a modifié des fichiers) : la liste des fichiers que l'agent a écrits, avec le diff de chacun par rapport à l'état actuel. *Rétablir* revient à l'état d'avant l'agent (le démon garde d'abord l'état actuel : c'est annulable ; impossible pendant un tour) ; *Garder* retire le fichier de la liste sans y toucher. Cela s'appuie sur les instantanés du démon d'outils, donc sur `tools.checkpoints.enabled` (désactivé par défaut) ; sinon le volet l'explique. **« Commiter ces fichiers… »** indexe ces fichiers (et eux seuls ; ce que vous aviez déjà indexé part avec), fait rédiger un message par le modèle de la conversation (gabarit `commit_message`, dans le style des derniers commits), que vous relisez et modifiez avant de valider ; *Annuler* désindexe. Le commit passe par le démon (sans réseau) : jamais de push. Un fichier écrit plusieurs fois revient à son état d'avant la première écriture encore conservée (`tools.checkpoints.max_per_session`).

![Chat : fichiers modifiés par l'agent, diff et Rétablir / Garder](../assets/screenshots/web/chat-changed-files.png)

**Artefacts.** Quand l'agent produit un livrable autonome (un rapport ou un guide en Markdown, une page HTML, une image SVG, un fichier de code, du texte), il l'écrit avec l'outil `artifact` au lieu de le noyer dans la réponse. Une carte apparaît dans le fil et l'artefact s'ouvre dans un volet à droite : *Aperçu* (Markdown rendu, page HTML ou SVG dans un cadre isolé) ou *Code*, liste des versions (chaque révision de l'agent ou de vous en est une ; les 50 dernières sont gardées), copie, téléchargement, *Modifier* (votre texte devient une nouvelle version, signée « vous »), renommage et suppression. Une page HTML tourne dans un `iframe` sans `allow-same-origin` (elle n'atteint ni l'application ni votre jeton) et sous une politique qui lui coupe tout accès réseau : ni script, ni police, ni image externes. L'outil est offert aux sessions créées avec les outils (`tools.enabled`) depuis cette version ; il n'écrit que dans la base du serveur, sans carte d'accord, et n'est jamais donné à un sous-agent.

![Chat : l'artefact produit par l'agent s'ouvre dans un volet à droite](../assets/screenshots/web/chat-artifact.png)

**Navigateur de l'agent.** Avec [`web.browser.enabled`](config.md#webbrowser--un-navigateur-pour-lagent), l'agent ouvre des pages dans un vrai navigateur isolé, les lit et s'en sert. Une carte d'accord précède chaque clic, chaque saisie et chaque choix : elle nomme l'élément et le site (`click button "Commander" on boutique.example`). Ses captures arrivent dans le fil comme des artefacts.

**Vidéos et images générées.** `video_generate` et `image_generate` publient aussi leur fichier comme artefact (types `video` et `image`) : l'artefact RENVOIE au fichier de l'espace de travail (`/workspace/<session>/videos/…`), il ne le copie pas, donc la base reste légère. Le résultat de l'outil porte `artifact`, une carte apparaît dans le fil, et le volet lit la vidéo dans un lecteur (ou l'image) récupérée avec votre jeton ; télécharger donne le fichier. Ces artefacts n'ont ni version à modifier ni vue « Code » ; l'outil `artifact` ne peut pas en créer, et le serveur refuse tout chemin hors de `/workspace/` ou contenant `..`. Si la publication échoue, le fichier reste dans l'espace de travail.

![Artefacts : une vidéo générée, lue dans son lecteur](../assets/screenshots/web/artifacts-video.png)

L'entrée **Artefacts** du bandeau (`/artifacts/`) les liste tous en table : recherche par titre, filtre par type, conversation ouverte seulement, lien vers la conversation d'origine ; le détail s'ouvre à droite et a sa propre adresse (`?id=`). Un artefact survit à la suppression de sa conversation. En mode `enterprise` avec isolation, chacun ne voit que les siens (et ceux créés par le serveur). API : `GET /api/artifacts`, `GET|PATCH|DELETE /api/artifacts/{id}`, `GET /api/artifacts/{id}/versions`, `PUT /api/artifacts/{id}/content`.

![Artefacts : les livrables de l'agent en table, et une page HTML ouverte dans son cadre isolé](../assets/screenshots/web/artifacts.png)

**Artefacts vivants.** Demandez un tableau de bord « qui reste à jour » : l'agent fait une page HTML et dit à neo d'où viennent ses chiffres. À chaque ouverture de la page, neo interroge de nouveau ces sources et la page se redessine. Aucun modèle n'est appelé : cela ne coûte rien.

![Artefacts : une page vivante, dont neo tient les chiffres à jour](../assets/screenshots/web/artifacts-live.png)

- **Les sources**, 6 au plus : une adresse `https` publique, un des [outils HTTP](config.md#http_tools--outils-http-dun-profil-profilconfigyaml) de l'agent qui lit (`GET`), ou un script du dossier `cron-scripts` si votre serveur les permet. Une carte les montre toutes, et rien ne commence avant votre accord. Un script modifié depuis ne tourne plus : redemandez à l'agent.
- **Quand** : seulement pendant que quelqu'un regarde la page, toutes les 15 minutes sauf demande contraire (de 1 minute à 24 heures). **Actualiser** interroge tout de suite.
- **Si une source échoue**, la page garde ses derniers chiffres ; le « i » dit laquelle, et pourquoi.
- **Pour arrêter** : la croix du bandeau. La page reste, avec les chiffres écrits dedans.

La page elle-même n'a toujours aucun accès au réseau : neo lui donne les chiffres. API : `GET /api/artifacts/{id}/live` (`?fresh=1` pour redemander), `DELETE` pour arrêter.

**Infos.** *Infos*, dans le menu « … » d'un artefact ouvert, affiche son type, sa taille (o, Ko, Mo, Go ; pour une vidéo ou une image générée, le poids du fichier), le nombre de versions et leur poids total, les dates, l'auteur et la note de la version, le dossier, le projet et l'identifiant.

![Artefacts : le volet « Infos » d'un artefact](../assets/screenshots/web/artifacts-info.png)

**Dossiers, projets et sélection multiple.** Les artefacts se rangent dans des **dossiers** (propres à chaque utilisateur, 200 au plus, 60 caractères par nom, un nom par dossier sans tenir compte de la casse) et se **rattachent à un projet**. La page propose un filtre par projet, des pastilles de dossiers (dès qu'il existe un dossier : *Tous*, *Sans dossier*, un par dossier avec son compte, *Nouveau dossier*, et un menu pour renommer ou supprimer : supprimer un dossier ne supprime pas ses artefacts, il les détache) et affiche le dossier et le projet de chaque ligne. *Déplacer…* (menu d'un artefact, ou barre de sélection) choisit le dossier et le projet, avec la création d'un dossier à la volée. Un artefact créé par l'agent dans le dossier d'un projet est rattaché d'office à ce projet. **Sélectionner**, ou un **appui long** sur une ligne (téléphone), passe en mode sélection : cases à cocher et barre du bas *Déplacer…* / *Supprimer* / *Terminer*, pour agir sur plusieurs artefacts d'un coup (200 au plus par action). Les filtres ont leur adresse (`?folder=`, `?project=`). API : `GET /api/artifacts?folder=<id|none>&project=<id|none>`, `PATCH /api/artifacts/{id}` (`title`, `folder_id`, `project_id`, `null` pour détacher), `POST /api/artifacts/bulk` (`{ids, action: "delete"|"move", folder_id?, project_id?}`, renvoie `{done, skipped}`), `GET|POST /api/artifact-folders`, `PATCH|DELETE /api/artifact-folders/{id}`.

![Artefacts : classés par dossiers et rattachés à des projets](../assets/screenshots/web/artifacts-folders.png)

![Artefacts sur téléphone : un appui long passe en sélection, la barre du bas déplace ou supprime](../assets/screenshots/web/artifacts-select-mobile.png)

**Studio (diagrammes).** Un artefact de type **Diagramme** (`diagram`, contenu : XML `mxfile` de draw.io, que l'agent écrit avec l'outil `artifact`) s'ouvre dans l'onglet **Studio** : draw.io tourne dans la page, dans une iframe isolée (`sandbox="allow-scripts"`, sans accès au jeton ni à la page), servie par ce serveur une fois draw.io installé (Réglages › Système › Studio). Chaque modification est enregistrée automatiquement en tant que version « vous », avec un aperçu PNG ; les enregistrements du Studio rapprochés (moins de 10 minutes) se **fusionnent** en une seule version pour ne pas épuiser les 50 versions gardées. Si l'agent écrit une version pendant que vous modifiez, le Studio le dit (HTTP 409) et propose de garder votre version ou de charger la sienne. Le bouton plein écran (Échap pour sortir) et la barre d'outils compacte (`ui=min`) servent sur téléphone. L'onglet **Aperçu** montre l'image du dernier enregistrement. Export : `.drawio` (bouton Télécharger). Dans un éditeur graphique, la liste des artefacts s'efface pour laisser toute la largeur au dessin. Quitter, changer d'onglet ou de document enregistre d'abord ce qui attend ; si l'enregistrement échoue, il est réessayé et l'on vous demande avant d'abandonner.

![Studio : un diagramme ouvert dans draw.io](../assets/screenshots/web/studio-diagram.png)

![Studio sur téléphone](../assets/screenshots/web/studio-diagram-mobile.png)

**Studio (Mermaid et Excalidraw).** Deux autres éditeurs de diagrammes, installés de la même façon (Réglages › Système › Studio) mais depuis les **paquets npm officiels** (`registry.npmjs.org`, empreintes SHA-512 épinglées vérifiées avant l'extraction) : un artefact **Diagramme Mermaid** (`mermaid`, contenu : le source Mermaid) s'édite dans un champ de texte natif avec le rendu en direct à côté (au-dessus sur téléphone) ; une erreur de syntaxe s'affiche sous le champ sans effacer le dernier dessin valide. Le rendu se fait dans une iframe isolée (`securityLevel: strict`, le SVG ne quitte pas le cadre). Un artefact **Dessin Excalidraw** (`excalidraw`, contenu : la scène JSON) s'ouvre dans Excalidraw, enregistré automatiquement avec un aperçu PNG comme draw.io. Sans l'éditeur installé, un diagramme Mermaid se lit en source ; export : `.mmd` et `.excalidraw`.

![Studio : un diagramme Mermaid, source et rendu en direct](../assets/screenshots/web/studio-mermaid.png)

![Studio sur téléphone : Excalidraw](../assets/screenshots/web/studio-excalidraw-mobile.png)

**Studio (image et vidéo).** Les artefacts **Image** et **Vidéo** (qui renvoient à un fichier de l'espace de travail de la session) s'ouvrent aussi dans l'onglet Studio. *Image* : un bandeau d'outils sur une rangée (en bas de l'écran sur téléphone, l'image au-dessus) : **Recadrer** (cadre à déplacer, à redimensionner par les coins ou à retracer), **Pivoter** (quarts de tour, retournements, **inclinaison** de −45° à 45°, recadrée sans coin vide ou avec l'image entière), **Ajuster** (luminosité, contraste, saturation), **Filtres** en vignettes (noir et blanc, sépia, vintage, négatif, flou, netteté, vignette) avec leur intensité, **Dessiner**, **Formes** (flèche, ligne, rectangle, ellipse), **Texte** (à glisser, corriger, recolorer ou retirer) et **Taille** (100, 75, 50, 25 %, dimensions affichées). **L'original n'est jamais modifié en cours de retouche** : un filtre **remplace** le précédent (« Aucun » le retire), un réglage revient à zéro, et **Défaire** / **Refaire** (`Ctrl+Z`, `Ctrl+Maj+Z`) reviennent sur chaque étape. Le bouton **Original** annule toutes les retouches d'un coup (« Défaire » les rétablit) ou, si l'image a déjà été enregistrée, repart de la plus ancienne version gardée. Le filtre et les réglages portent sur l'image, pas sur les dessins ni les textes. Tout se passe dans un canvas du navigateur (côté le plus grand ramené à 4096 px, aperçu à 1600 px) ; **Enregistrer** écrit un **nouveau fichier** à côté de l'original (`nom-edit-….png`, JPEG pour une photo JPEG) et une **nouvelle version** de l'artefact qui pointe dessus (jamais fusionnée avec la précédente : l'original reste dans le sélecteur de versions). **Retouche IA** (bouton « Retouche IA », visible quand `routing.image` désigne un modèle utilisable) : vous décrivez le changement (« remplace le ciel par un coucher de soleil »), éventuellement après avoir **entouré** (une boucle fermée se remplit) ou **peint la zone** à retoucher ; le serveur envoie l'image (réduite à 1536 px au plus) au modèle de l'usage `image` et rend le résultat, que le Studio pose sur l'image (« Défaire » le retire, « Enregistrer » le garde comme n'importe quelle retouche). Avec une zone peinte, seul le contenu de la zone est remplacé : le reste garde la pleine résolution de l'original. Le protocole suit `media.image.edit_api` : `images` (`POST /images/edits`, multipart avec masque transparent, OpenAI `gpt-image-*` et `dall-e`), `chat` (`POST /chat/completions` avec `modalities: [image, text]` et l'image en entrée, la zone teintée en rouge : OpenRouter, Gemini « Nano Banana »), ou `auto` (`images` pour les modèles d'OpenAI, `chat` pour les autres). C'est **payant** : le panneau le dit ; au plus `media.image.max_per_hour` retouches par heure pour tout le serveur (HTTP 429 ensuite), réponse bornée par `media.image.max_bytes`, délai `media.image.timeout_s`, le coût rapporté par le fournisseur est inscrit à la session de l'artefact. Il faut le droit de modifier l'artefact (`POST /api/artifacts/{id}/ai-edit`, JSON `prompt`, `image`, `mask`?, `marked`? en PNG base64 ; rien n'est écrit côté serveur).

**Services d'image auto-hébergés** (bouton « Services », visible quand l'administrateur en déclare dans `media.studio.services`, 6 au plus) : détourer le fond avec `rembg s` (`url: http://127.0.0.1:7000/api/remove`, protocole `multipart`, champ `file`), agrandir avec un serveur Real-ESRGAN, etc. Chaque service a `id`, `label`, `url` (`http(s)://`, sans identifiants), `protocol` (`multipart` : le fichier dans un champ de formulaire ; `raw` : l'image en corps de requête), `field`, `timeout_s` (10 à 600). L'adresse vient **uniquement** de la configuration (jamais de la requête ni de l'agent, plancher de config) ; aucune redirection suivie, aucune clé envoyée (service local ou réseau de confiance), l'erreur du service n'est pas recopiée ; la réponse doit être une image (jugée sur ses octets), au plus `media.studio.max_mb` (64 Mo au maximum). L'image rendue se pose comme une retouche (« Défaire », « Enregistrer »). `POST /api/artifacts/{id}/image-service` ; `GET /api/studio` ne liste que les `id` et libellés.

*Vidéo* : même disposition que l'image (bandeau d'outils, Défaire / Refaire, **Original**). Les réglages s'appliquent **aussitôt au lecteur** (vitesse, volume, son coupé, filtre ; la netteté, la vignette et un volume au-delà de 100 % ne se constatent qu'une fois enregistrés) et rien n'est calculé avant **Enregistrer** : un filtre remplace le précédent, la durée du résultat est affichée. **Découper** : début et fin (« Début ici », « Fin ici » à la position du lecteur), **Lire l'extrait**. **Exporter** : **Capturer l'image** affichée, filtre compris (PNG à côté de la vidéo, à télécharger aussi, tous navigateurs). Sans ffmpeg, la découpe passe par `MediaRecorder` (WebM réencodé en temps réel : la durée de l'extrait ; indisponible sur Safari). **Avec ffmpeg installé** (Réglages › Système › Studio, ou `neo studio install ffmpeg` ; paquet npm officiel `@ffmpeg/core` 0.12.10, environ 21 Mo, SHA-512 épinglé, servi par ce serveur sous `/studio/ffmpeg/`), le montage se fait dans le navigateur par ffmpeg en WebAssembly, dans une iframe isolée (`sandbox="allow-scripts"`, CSP `connect-src 'self'` : rien ne sort) : découpe **sans réencodage** (instantanée, calée sur l'image clé précédente : l'extrait peut commencer quelques secondes plus tôt) ou à l'image près, **vitesse** (×0,25 à ×4), volume ou **son coupé**, **filtres**, réduction de la hauteur (1080 à 360 p), **taille visée** en Mo, **export GIF** (480 px, 12 images/s, 60 s au plus, enregistré à côté de la vidéo) et **extraction du son en MP3** (téléchargé). Le format reste celui de l'original (mp4 : H.264 et AAC ; webm : VP8 et Opus). Un seul fil et un seul cœur : comptez plusieurs fois la durée de l'extrait pour un réencodage ; au-delà de 400 Mo la vidéo n'est pas montée dans le navigateur. Fonctionne aussi sur Safari. **Taille** : 200 Mo au plus par fichier, réglable par `media.studio.max_mb` (1 à 1024, plancher de config). L'envoi (`POST /api/fs/upload-media`, `Content-Length` obligatoire, extensions png, jpg, webp, gif, webm, mp4, espace de travail d'une session seulement) et la lecture (`GET /api/fs/download`) se font **en flux** : le serveur ne garde qu'une tranche de 256 Ko, le démon tient en mémoire un seul gros envoi à la fois ; le navigateur, lui, charge le fichier en entier (lourd sur téléphone au-delà de quelques dizaines de Mo). Seul le Studio peut rediriger un artefact média, et toujours vers un fichier de la même session : l'agent, lui, ne le peut pas.

![Studio sur téléphone : retoucher une image](../assets/screenshots/web/studio-image-mobile.png)

![Studio sur téléphone : monter une vidéo](../assets/screenshots/web/studio-video-mobile.png)

![Studio sur téléphone : retouche IA d'une image, zone entourée au doigt](../assets/screenshots/web/studio-image-ai-mobile.png)

**Studio (documents et texte).** Les artefacts **Document** (Markdown), **Texte** et **Code** s'ouvrent aussi dans l'onglet Studio, avec un champ de texte natif (sélection, correcteur et dictée du téléphone fonctionnent) enregistré automatiquement comme le diagramme. Pour le Markdown : barre de mise en forme (gras, italique, titres, listes, citation, code, lien) et aperçu en direct (**Écrire** / **Aperçu** / **Les deux** sur grand écran). Mêmes règles de versions (fusion des enregistrements rapprochés), de conflit (HTTP 409) et de droits que le diagramme.

![Studio : un document Markdown corrigé à la main, avec l'aperçu en direct](../assets/screenshots/web/studio-markdown.png)

![Studio sur téléphone : l'éditeur Markdown](../assets/screenshots/web/studio-markdown-mobile.png)

**Qui peut modifier.** Hors mode entreprise, toute personne qui voit l'artefact (sauf un lecteur, refusé partout). En mode entreprise, seuls le propriétaire et les administrateurs, sauf si le propriétaire a choisi **« Autoriser tous à modifier »** (menu de l'artefact ; réglage `editable_by`, `owner` ou `anyone`, par artefact) ; un lecteur ne modifie jamais. Une personne sans droit d'écriture n'a pas l'onglet Studio ; l'API répond 403. Le partage en lecture entre comptes n'existe pas : ce réglage ne change que l'écriture.

**Chercher partout (Ctrl K).** Dès deux lettres, la même barre cherche dans vos conversations, vos artefacts, vos tâches et la mémoire de vos agents, puis dans les documents de vos projets (plus lent : il faut les lire). Chaque résultat montre le passage trouvé et ouvre le bon endroit : la conversation à ce passage, le PDF à sa page. Tous les mots doivent y être ; `"une expression"` et `NOT mot` marchent aussi. Elle trouve aussi les pages, les réglages, les projets, les salons et les serveurs MCP. Sur téléphone : **Plus** › **Rechercher**.

![Chercher partout : un mot trouvé dans les conversations et les tâches](../assets/screenshots/web/search-everywhere.png)

Chacun ne trouve que ce qu'il peut ouvrir : en mode entreprise, les conversations et les artefacts des autres n'apparaissent pas.

**Accessibilité et mobile.** `scripts/screenshots/audit.mjs` parcourt les pages, les onglets de Réglages et quelques états (artefact ouvert, sélection, palette) en 390 px et en 1280 px, et signale les débordements horizontaux, les cibles de moins de 24 px, les cellules de tableau et les blocs dont le texte touche le bord, les textes d'interface de plus de 80 caractères affichés d'office (l'explication va derrière un bouton « i »), et les violations axe-core (WCAG 2.1 AA) ; il sort en erreur s'il trouve quelque chose.

![Artefacts : la table et un document Markdown rendu, thème clair](../assets/screenshots/web/artifacts-light.png)

**Oracle.** Un seul assistant à qui parler : il choisit le projet, confie le travail à des sessions et vous rapporte leurs réponses (repliées en « Rapport #N »), avec le tableau du travail à droite, un brief chaque matin et des notes tenues à jour chaque nuit. Désactivé par défaut ; tout est dans [`oracle.md`](oracle.md). Le message en cours de frappe est gardé d'une page à l'autre, et revient dans le champ s'il n'a pas pu partir (de même, un brouillon par salon).

![Oracle : la conversation avec l'assistant qui pilote Neo, et le travail confié à des sessions](../assets/screenshots/web/oracle.png)

Sur téléphone, le tableau du travail est fermé au départ ; l'icône du tableau l'ouvre sous la conversation.

![Oracle sur téléphone : la conversation, et le tableau du travail ouvert sous elle](../assets/screenshots/web/oracle-mobile.png)

**Aide.** Le modèle en une page, avec un lien vers chaque écran.

![Aide : comment ça s'organise](../assets/screenshots/web/help.png)

**Dashboard.** Le menu montre deux pastilles numérotées : sur **Dashboard**, le nombre d'entrées du journal de notifications (fins de tâches planifiées, Kanban, tours en échec, entrées postées par un script) pas encore marquées comme lues ; sur **Chat**, le nombre de demandes qui attendent votre réponse (un point pulsé indique seulement qu'un tour est en cours). L'infobulle de chaque pastille dit ce qu'elle compte. En bas du menu, « à voir » ou « en échec » n'apparaît que si le diagnostic du serveur signale quelque chose ; un clic ouvre le détail. Les graphiques par jour montrent toute la période, jours sans activité compris (une barre par semaine au-delà de 92 jours). Si le widget Journal n'est pas affiché, un bandeau en haut du Dashboard le dit et propose « Afficher le journal » ou « Tout marquer comme lu » : la pastille s'éteint aussitôt. Les widgets se relisent chaque minute ; une tâche bloquée s'ouvre d'un clic (`/kanban/?id=<tâche>&board=<tableau>`).

**Le bureau.** En haut du Dashboard (ou Ctrl K, « bureau »), vos agents en pixel art, en direct. C'est l'intérieur d'un vaisseau : chaque agent a son siège, et un câble pour se brancher.

![Le bureau : les agents dans leur siège à bord du vaisseau, avec ce que chacun fait maintenant](../assets/screenshots/web/office.png)

- **Branché**, les yeux fermés, le code défile sur son écran : il travaille. L'étiquette dit ce qu'il fait (« lance une commande », « cherche sur le web ») et ses sous-agents sont autour du siège.
- **Il lève la main**, écran et lampes orange : il attend votre accord ou votre réponse.
- **Débranché**, réveillé, sa tasse à portée : il est libre. Cliquez pour lui confier un travail.

Sous chaque siège, les conversations sur lesquelles il travaille ; un clic en ouvre une. Vous ne voyez que les conversations que vous pouvez ouvrir. Les animations s'arrêtent si votre système demande moins de mouvement.

![Dashboard : tableau de bord en widgets](../assets/screenshots/web/today.png)

![Dashboard, thème clair](../assets/screenshots/web/today-light.png)

Le widget **Dépenses** (ci-dessous) chiffre en dollars le registre quotidien (agent principal et sous-agents) avec les `price_input` / `price_output` des modèles (à défaut, le prix indicatif de la table intégrée) : la dépense du jour face à `budget.daily_usd`, puis le total de la période par jour, par modèle ou par agent. Un modèle sans prix est listé comme « non compté ». Le coût réellement facturé rapporté par le fournisseur (OpenRouter) remplace l'estimation quand il existe ; les jours antérieurs à son enregistrement gardent l'estimation par tarif. Le registre ne remonte pas avant son introduction ; l'API est `GET /api/analytics/cost?days=&profile=`. Les générations de `image_generate`, `video_generate` et `text_to_speech` y entrent sous le nom de leur modèle : image et vidéo au montant que le fournisseur rapporte (`usage.cost`), synthèse vocale au nombre de caractères envoyés multiplié par le `price_input` du modèle (dollars par million), faute de montant dans la réponse.

![Dashboard : widget Dépenses](../assets/screenshots/web/today-spending.png)

**Voix clonées (Réglages → Modèles, carte Voix).** Enregistrez votre voix au micro ou déposez un fichier (converti en WAV dans le navigateur, 3 minutes au plus), cochez le consentement, puis demandez à l'agent un fichier audio « avec ma voix » : `text_to_speech` reçoit `voice: "mine"` (la plus récente) ou le nom d'une voix, et la carte d'approbation le montre. Il faut un provider OpenRouter avec sa clé ; l'extrait reste dans `<data_dir>/voices/` et part chez OpenRouter à chaque génération. Une voix n'est visible que de son créateur. La lecture à voix haute des réponses garde la voix ordinaire. API : `GET|POST /api/voices`, `DELETE /api/voices/{id}`, `POST /api/voices/{id}/test`.

![Réglages : voix clonées](../assets/screenshots/web/settings-voices.png)

**Bilan du mois (Réglages → Usage).** Ce que le mois a coûté, comparé au mois d'avant (aux mêmes jours si le mois n'est pas fini), par modèle, avec les conversations les plus chères. Il dit aussi **où un modèle moins cher aurait pu suffire** : il regarde les conversations courtes et sans outil, et recalcule leur coût avec le modèle que vous avez choisi pour les demandes simples (`routing.auto.simple`), sinon le moins cher de vos modèles déclarés. C'est une piste, pas un verdict : « Relire les plus chères » ouvre ces conversations, et [`neo eval -m`](cli.md#comparer-des-modèles-sur-vos-cas) compare les deux modèles sur vos cas. Au début de chaque mois, une ligne du **Journal** mène au bilan du mois passé. API : `GET /api/analytics/month?month=AAAA-MM`. Tout est calculé sur place, d'après le registre local et vos prix ; les mois se comptent en UTC.

![Réglages : bilan du mois](../assets/screenshots/web/settings-month.png)

![Réglages : bilan du mois, sur téléphone](../assets/screenshots/web/settings-month-mobile.png)

**Budgets des providers (Réglages → Usage).** Pour chaque provider : le **solde restant** quand le fournisseur le publie à partir d'une clé d'API, et ce que neo y a **dépensé** aujourd'hui et sur 30 jours (registre local, au coût facturé rapporté, sinon au prix déclaré), avec le plafond du jour `budget.daily_usd` en tête. Les soldes sont lus chez **OpenRouter** (`/credits` : crédits du compte ; `/key` : limite de la clé), **DeepSeek** (`/user/balance`, une ligne par monnaie) et **Moonshot** (`/users/me/balance`) ; OpenAI, Anthropic, Groq et les autres n'exposent pas de solde par clé : la ligne le dit et ne montre que la dépense locale ; un harnais externe ou Vertex n'a pas de solde. L'hôte de `base_url` décide du fournisseur (une URL qui ne fait que contenir son nom n'envoie jamais la clé). Un solde illisible (clé refusée, fournisseur injoignable) s'affiche en erreur sur sa ligne sans gêner les autres. API : `GET /api/provider/balance` (session authentifiée ; aucune clé dans la réponse). Les soldes sont lus à l'ouverture de l'onglet et par « Actualiser », jamais en continu. Les providers qui ont la même adresse et la même clé sont un seul compte : une seule ligne, leurs dépenses additionnées, les autres noms rappelés sous « Même compte que » (cas de `default`, tiré de `llm:`).

![Réglages : budgets des providers](../assets/screenshots/web/settings-provider-budgets.png)

![Réglages sur téléphone : budgets des providers](../assets/screenshots/web/settings-provider-budgets-mobile.png)

![Dashboard : widget Journal](../assets/screenshots/web/today-journal.png)

**Projets (avec leurs espaces partagés) et salons.** Créer ou renommer un salon, supprimer un projet ou un espace passe par un dialogue de l'interface (champ vérifié, Entrée pour valider, Échap pour annuler), plus par les boîtes du navigateur.

![Projet relié à un espace partagé : qui a accès, et salons](../assets/screenshots/web/workspaces.png)

![Projets : dossiers de l'hôte et leurs conversations](../assets/screenshots/web/projects.png)

Chaque conversation d'un projet (y compris « Sans projet ») a un menu « … » : *Déplacer vers…* et *Supprimer* (avec confirmation) ; le widget « Reprendre » du Dashboard a le même *Supprimer*. La barre latérale du chat garde ses actions habituelles (épingler, renommer, exporter, archiver, supprimer).

![Projets : menu d'une conversation](../assets/screenshots/web/projects-delete-menu.png)

Un projet peut aussi être **un dossier géré par Neo**, sans dossier d'hôte : à la création, choisissez « Un dossier géré par
Neo » et donnez-lui un nom. Neo crée l'espace partagé du projet ; ses conversations y travaillent, et on le partage
ensuite agent par agent (« Partager »). Supprimer l'espace supprime le projet.

![Nouveau projet : dossier de l'hôte ou dossier géré par Neo](../assets/screenshots/web/project-new.png)

La page d'un projet a une zone **Documents** : glissez-y des PDF ou des notes, les conversations du projet y cherchent la réponse et citent la page. Voir [Interroger vos documents](documents.md).

![Projet : les documents déposés](../assets/screenshots/web/project-documents.png)

![Salons : plusieurs agents qui se répondent par @handle](../assets/screenshots/web/rooms.png)

**Tâches et planification.**

![Tâches : tableau Kanban](../assets/screenshots/web/kanban.png)

**Enchaînement.** La fiche d'une tâche liste ce qu'elle attend (« ne plus attendre » retire le lien) et ce qui suit. *Ajouter une suite* crée une tâche qui attend la première ; *Découper* prend une sous-tâche par ligne (puces et numéros ignorés, vingt au plus), les crée avec le même agent et fait attendre la tâche jusqu'à ce qu'elles soient finies. Côté serveur : `POST /api/plugins/kanban/links` (le lien refuse les cycles), `DELETE …/links`.

![Tâches : enchaînement et découpage](../assets/screenshots/web/kanban-task-chain.png)

**Vues, échéances, étiquettes.** Quatre vues (le choix est gardé dans le navigateur) : *Colonnes* (le Kanban), *Liste* (tableau trié par priorité), *Semaine* et *Calendrier* (les tâches posées sur leur jour d'échéance ; glisser une tâche sur un autre jour change son échéance ; les tâches sans échéance restent dans la Liste). Une échéance en retard (tâche pas finie) est signalée en orange. La fiche d'une tâche règle l'échéance (sélecteur de date) et les étiquettes (séparées par des virgules ; dix au plus, en minuscules). En Liste, cocher des lignes ouvre une barre pour changer leur statut ou les assigner d'un coup. La **saisie rapide** accepte `Titre !! @agent #étiquette ^vendredi` : `!` à `!!!` la priorité 1 à 3, `@nom` l'agent s'il existe, `#mot` une étiquette, `^jour` l'échéance (`aujourd'hui`, `demain`, un jour de la semaine, `2026-12-20` ou `20/12`) ; un mot non reconnu reste dans le titre. Côté serveur, `due` (secondes Unix ou `null`) et `labels` se lisent dans les tâches et s'écrivent par `POST`/`PATCH /api/plugins/kanban/tasks`.

**Outils (tableau et tâche).** Le bouton *Outils* ouvre l'état du tableau (compteurs, diagnostics, workers actifs avec arrêt), l'orchestration (orchestrateur, agent par défaut, découpage automatique, promotion des sous-tâches), les descriptions d'agents (« Rédiger avec l'IA ») et l'export / import / renommage / archivage. La fiche d'une tâche ajoute *Rédiger le cahier des charges* et *Découper avec l'IA* (tâches à trier), *Estimer*, le journal de travail, la réaffectation, l'inspection ou l'arrêt d'un run en cours et les pièces jointes.

![Tâches : outils du tableau](../assets/screenshots/web/kanban-tools.png)

![Tâches sur téléphone : outils du tableau](../assets/screenshots/web/kanban-tools-mobile.png)

![Tâches : outils d'une tâche](../assets/screenshots/web/kanban-task-tools.png)

![Tâches sur téléphone : outils d'une tâche](../assets/screenshots/web/kanban-task-tools-mobile.png)

**Commandes personnalisées (Réglages → Skills).** Une consigne répétée devient `/nom` : un nom, une description, les arguments attendus et le texte. Format, arguments et commandes d'un projet : [`cli.md`](cli.md#commandes-personnalisées). Tout le monde peut les appeler, les administrateurs les écrivent.

![Réglages : une commande personnalisée](../assets/screenshots/web/settings-commands.png)

**Skills (Réglages → Skills).** Propositions du curateur (approuver, refuser, restaurer, avec le diff), mises à jour du hub (chercher, tout mettre à jour), analyse de sécurité d'un skill du hub et sources du hub. Un skill de l'agent [retenu pour revue](skills.md#la-vie-dun-skill-de-lagent) y porte une étiquette. **Fichiers → Git** : changement de branche, diff depuis la branche de base, annulation d'un fichier et liste des worktrees liés. **Réglages → Modèles** : « Recharger config.yaml ».

![Réglages : propositions du curateur et mises à jour du hub](../assets/screenshots/web/settings-skills-proposals.png)

![Fichiers : panneau Git](../assets/screenshots/web/files-git.png)

![Fichiers sur téléphone : panneau Git](../assets/screenshots/web/files-git-mobile.png)

![Réglages sur téléphone : skills](../assets/screenshots/web/settings-skills-mobile.png)

![Tâches : vue Liste](../assets/screenshots/web/kanban-list.png)

![Tâches : vue Semaine](../assets/screenshots/web/kanban-week.png)

![Récurrentes : tâches planifiées](../assets/screenshots/web/cron.png)

![Récurrentes : résultats des exécutions](../assets/screenshots/web/cron-inbox.png)

Une tâche peut aussi partir à l'appel d'une adresse (GitHub, une alerte, un formulaire) : [webhooks entrants](webhooks.md).

**Mémoire, réglages et mode CLI.**

![Mémoire : MEMORY.md, USER.md, âme d'un agent, et la consolidation proposée par la revue périodique](../assets/screenshots/web/memory.png)

Avec `memory.consolidation.enabled`, la page Mémoire affiche la **consolidation proposée** par la revue périodique (entrées retirées barrées, entrées ajoutées en vert) : *Appliquer* (après sauvegarde de l'ancien texte) ou *Écarter*. Le bouton *Proposer une consolidation* lance une revue tout de suite.

![Réglages : modèles](../assets/screenshots/web/settings.png)

**Classement par capacité** (Réglages → Modèles) : les listes de modèles (sélecteur de conversation, usages, onglet Modèles) mettent en haut les plus capables, d'après l'indice d'intelligence d'[Artificial Analysis](https://artificialanalysis.ai) ; on y **colle la clé d'API** gratuite (rangée dans le coffre du serveur, essayée tout de suite, jamais réaffichée ; « Effacer la clé » la retire) et on choisit la fréquence de lecture. Sans clé : table intégrée de repli ; un modèle non classé passe en dernier. Une pastille « capacité N » apparaît sur chaque modèle classé (voir `docs/fr/config.md`, `model_ranking`).

![Réglages : classement par capacité](../assets/screenshots/web/settings-ranking.png)

**Fournisseurs** (Réglages → Modèles) : la liste des services qui hébergent les modèles (un seul est celui **par défaut**, marqué comme tel et choisi dans un sélecteur ; redémarrage requis), avec *Tester* et *Retirer* (le fournisseur par défaut ne se retire pas : on en choisit d'abord un autre). Un ancien `llm:` est converti au démarrage en un fournisseur nommé d'après son adresse (voir `docs/fr/config.md`, `default_provider`). **Ajouter un fournisseur** : on choisit d'abord un fournisseur courant dans une liste (OpenRouter, OpenAI, Anthropic, DeepSeek, Moonshot, Mistral, Groq, Together, xAI, Ollama, LM Studio) qui remplit type d'API, adresse et variable de clé ; « Autre » laisse tout régler : nom, type d'API (compatible OpenAI, Responses, Anthropic, Claude sur Vertex), adresse, authentification (clé d'API, OAuth — client credentials, compte de service Google, métadonnées GKE, jeton de fichier, échange de jeton — ou aucune) et en-têtes / paramètres fixes pour une passerelle. Les secrets vont dans `.env` ; « Tester la connexion » obtient le jeton puis lit la liste des modèles, sans redémarrer. Providers et modèles ajoutés ou retirés dans l'app sont **actifs tout de suite** : le serveur relit `config.yaml` et change de routeur sans redémarrer (un tour en cours garde l'ancien). Après une édition à la main : `POST /api/server/reload-models`.

![Réglages : ajouter un fournisseur](../assets/screenshots/web/settings-provider.png)

**Modèle des nouvelles conversations** (Réglages → Modèles) : un sélecteur parmi les modèles de texte déclarés (`default_model`) ; les modèles déclarés sont regroupés **par usage** (texte, vision, images, vidéos, audio…). Ces choix ne se répètent plus en saisie libre dans *Configuration*.

**Routage par usage** (Réglages → Modèles, administrateur) : le modèle déclaré de chaque usage de `routing` (workers Kanban, triage, cron, sous-agents, titres, compression, plan, vision, voix…), sans éditer `config.yaml` à la main ; « (aucun) » retire la clé. Un worker Kanban qui échoue en 403 se règle ici (`kanban`). Redémarrage requis.

![Réglages : routage par usage](../assets/screenshots/web/settings-routing.png)

Les usages qui ne demandent pas un modèle de chat (génération d'images `image`, génération de vidéos `video`, dictée `voice`, synthèse vocale `speech`) ont, sous « Avancé », une liste « Choisir dans le catalogue… » : même principe, avec `output=image`, `output=video`, `output=transcription` ou `output=speech`. Tous les providers qui publient une liste y sont interrogés (regroupés par provider quand il y en a plusieurs) ; un provider qui n'annonce pas de modalités (OpenAI, Groq…) est jugé sur le nom du modèle (`whisper`, `tts`, `dall-e`…), jamais pour les modèles de décision. Le choix déclare le modèle puis l'écrit dans `routing.<usage>` ; le redémarrage reste nécessaire pour qu'il s'applique.

![Réglages : routage par usage, catalogue OpenRouter](../assets/screenshots/web/settings-routing-catalog.png)

Le routage par usage est regroupé par **famille de modèle** (Texte, Vision, Génération d'images, Génération de vidéos, Audio), chacune avec ce qu'elle attend : un modèle de chat, un modèle de chat qui lit les images, un modèle qui produit des images, un modèle qui produit des vidéos, un modèle de transcription ou de synthèse vocale. Dans la liste d'un usage, les modèles déclarés qui conviennent (d'après la sortie que leur nom annonce : `whisper`, `tts`, `flux`…) sont proposés d'abord, sous « Adaptés à cet usage » ; les autres restent choisissables. Embeddings et reranking n'ont aucun usage dans Neo : pas de réglage ici.

**Génération de vidéos.** `routing.video` nomme un alias dont le provider (`openai-compatible`, avec sa clé) sert l'API asynchrone `/videos` (soumission, interrogation, téléchargement ; style OpenAI Sora). Sans ce réglage, l'outil `video_generate` n'est pas proposé (jamais par `routing.default`). Chaque vidéo demande une carte d'accord (« une fois » ou « session », jamais « toujours » : c'est un coût) ; les bornes `media.video.*` (taille, durée, vidéos par session et par heure, délai total) s'appliquent, et la vidéo est écrite dans `videos/` de l'espace de travail, avec l'extension dictée par ses octets (mp4, mov, webm). Taille maximale d'une vidéo : 10 Mio (limite d'écriture dans l'espace de travail). Le panneau de l'espace de travail la lit dans un lecteur (`<video controls>`).

![Réglages sur téléphone : routage par usage](../assets/screenshots/web/settings-routing-mobile.png)

**Outils MCP** (Réglages → MCP, administrateur) : sous chaque serveur, un interrupteur par outil (la liste vient du dernier « Tester ») ; un outil éteint n'est proposé à aucun agent. Le nom d'un outil décoché part au serveur dans l'ordre des clics : on peut en changer plusieurs de suite.

![Réglages : outils MCP, un interrupteur par outil](../assets/screenshots/web/settings-mcp-tools.png)

**Pourquoi un agent ne voit pas les outils d'un serveur.** Les outils d'un serveur sont figés dans une conversation à sa **création** (les conversations ouvertes avant n'en reçoivent pas), à partir du dernier « Tester ». Un serveur activé qui n'en donne aucun le dit en rouge sous son nom : *jamais testé*, *configuration changée depuis le test*, *serveur en panne*, ou *outils trop lourds pour le budget* (`mcp.max_schema_bytes_per_session`, 24 Ko par défaut, 64 Ko au plus, partagé par tous les serveurs, servis dans l'ordre alphabétique : un serveur qui ne tient plus est écarté en entier). `mcp.max_live` ne joue pas ici : il limite les connexions ouvertes en même temps (le plus ancien inactif est fermé pour en ouvrir un autre), pas les outils proposés.

**Catalogue de connecteurs.** Sous la liste des serveurs, le catalogue propose des connecteurs MCP distants connus (Gmail, Google Agenda et Drive, Slack, Notion, Linear, Atlassian, Asana, GitHub, Sentry, Supabase, Render, Cloudflare, Context7, Hugging Face, Figma, Intercom, Stripe, PayPal), classés par catégorie, avec leur icône et un champ de recherche. « Ajouter » écrit l'entrée dans `mcp_servers` avec les mêmes contrôles et le même audit qu'un ajout manuel (administrateur) ; le serveur est ensuite testé et, pour les connecteurs en OAuth, autorisé depuis la liste. Un connecteur à jeton (GitHub, Render) référence `${GITHUB_TOKEN}` / `${RENDER_API_KEY}` : la valeur reste à définir dans le `.env` du serveur. Le catalogue est `GET /api/mcp/catalog`, l'installation `POST /api/mcp/catalog/install {name, enable?}` ; seuls des serveurs distants en https y figurent, jamais de programme local. Les icônes viennent de [simple-icons](https://simpleicons.org) (CC0).

![Réglages : catalogue de connecteurs MCP](../assets/screenshots/web/settings-mcp-catalog.png)

**Registre officiel.** L'onglet « Registre officiel » du catalogue interroge [registry.modelcontextprotocol.io](https://registry.modelcontextprotocol.io) (`GET /api/mcp/registry?q=&cursor=&limit=`, pages de 20) : recherche par mot, filtre « Sans clé requise » / « Jeton requis », masquage des serveurs déjà installés, « Charger plus ». Le contenu est publié par des tiers et n'est pas vérifié ; Neo en garde ce qui est sûr :

- seuls les serveurs **distants en https** sont proposés (les paquets npm, PyPI ou Docker lanceraient un programme sur l'hôte) ;
- `POST /api/mcp/registry/install {name, oauth?, as?}` **relit l'entrée au registre par son nom** : le client n'envoie jamais l'URL ni les en-têtes écrits dans `config.yaml` ;
- un en-tête secret du registre (`Bearer {cle}`) devient `Bearer ${CLE}` (la valeur reste à définir dans le `.env` du serveur) ; une adresse à variables ou un en-tête qui n'est pas un secret rend la ligne « non installable ici » avec la raison ;
- l'installation est réservée aux administrateurs, comme tout ajout de serveur, et journalisés ;
- le serveur est ajouté avec l'approbation des outils activée (le défaut) ; le registre ne dit pas si un serveur sans clé demande OAuth : la case « Ce serveur demande une autorisation (OAuth) » le déclare.

`NEO_MCP_REGISTRY_URL` remplace l'adresse du registre (miroir interne) ; vide, le registre est désactivé. Sans accès au réseau, l'onglet affiche une erreur et les connecteurs recommandés restent disponibles.

![Réglages : registre officiel des serveurs MCP](../assets/screenshots/web/settings-mcp-registry.png)

**Autoriser un serveur MCP (OAuth).** Un serveur déclaré `auth: oauth` (les connecteurs « Connexion par autorisation » du catalogue, ou un serveur du registre ajouté avec l'option OAuth) a un bouton **Autoriser** dans la liste : il ouvre la page du fournisseur dans un onglet, l'écran attend le retour du navigateur (`GET /api/mcp/oauth/flows/{id}`, interrogé toutes les 1,5 s) puis recharge l'état ; **Annuler** abandonne le flux, **Rouvrir la page d'autorisation** relance l'onglet si le navigateur l'a bloqué. Une fois connecté, le bouton devient **Déconnecter** (jetons révoqués puis effacés). Le serveur exige que `mcp.oauth.redirect_base` (l'adresse publique de Neo, en https, sans chemin) soit renseigné ; l'adresse de retour ne vient jamais d'un en-tête. Tant qu'elle manque, un cadre **Adresse de retour OAuth** apparaît en tête de l'onglet MCP (dès qu'un serveur à autorisation existe) : l'administrateur la saisit (ou prend celle du navigateur, si elle est en https), elle est écrite dans `config.yaml` et **appliquée tout de suite**, sans redémarrage ; l'adresse de retour à déclarer chez le fournisseur (`<adresse>/api/mcp/oauth/callback`) est affichée. Les flux déjà ouverts gardent celle qu'ils ont envoyée. API : `POST|DELETE /api/mcp/servers/{nom}/auth`, `GET|DELETE /api/mcp/oauth/flows/{id}`.

![Réglages : adresse de retour OAuth](../assets/screenshots/web/settings-mcp-oauth-address.png)

![Réglages sur téléphone : adresse de retour OAuth](../assets/screenshots/web/settings-mcp-oauth-address-mobile.png)

API de l'adresse : `GET|PUT /api/mcp/oauth/settings {redirect_base}` (`null` l'efface ; validée comme dans `config.yaml`, consignée au journal d'audit).

**Client OAuth d'un serveur.** Sous chaque serveur à autorisation, le volet « Client OAuth » déclare un client pré-enregistré (Gmail et Google Workspace en exigent un, créé dans votre projet GCP) ou le flux sans navigateur `client_credentials` : identifiant, **nom** de la variable du secret (jamais le secret, qui va dans `.env`), permissions, accès durable, « Remplir pour Gmail ». Le volet dit si la variable est renseignée. Voir [config.md](config.md#client-oauth-dun-serveur-mcp_serversnomoauth).

![Réglages : client OAuth d'un serveur MCP](../assets/screenshots/web/settings-mcp-oauth-client.png)

![Réglages : un serveur MCP en attente d'autorisation](../assets/screenshots/web/settings-mcp-oauth.png)

![Réglages sur téléphone : le catalogue de connecteurs](../assets/screenshots/web/settings-mcp-catalog-mobile.png)

Les limites et la sécurité des serveurs MCP (délais, quotas, redémarrages, vérification des paquets) se règlent au bas de l'onglet, administrateur seulement.

![Réglages : MCP, catalogue Recommandés : draw.io (mode distant ou local au choix), Excalidraw et Mermaid](../assets/screenshots/web/settings-mcp-drawio.png)

![Réglages : ajout d'un serveur MCP](../assets/screenshots/web/settings-mcp-add.png)

![Réglages : limites et sécurité MCP](../assets/screenshots/web/settings-mcp-limits.png)

Dans Réglages → Agents, chaque carte indique après le nombre de skills le nombre de serveurs MCP et d'outils que l'agent peut utiliser (outils activés, dans la limite laissée par l'administrateur). Le choix se fait dans l'éditeur de l'agent, onglet Serveurs MCP : l'agent peut restreindre sa liste, jamais l'élargir. Détails : [`config.md`](config.md#outils-mcp--par-outil-et-par-agent).

![Réglages : agents avec leurs serveurs et outils MCP](../assets/screenshots/web/settings-agents-mcp.png)

**Éditeur de configuration** (Réglages → Configuration, administrateur) : tous les réglages de `config.yaml`, rangés en treize thèmes (accès et sécurité, modèles et routage, budgets, outils, web et médias, mémoire, skills, MCP, plugins, automatisation, hooks, organisation, serveur) avec un menu à gauche. Chaque réglage a un **libellé en clair** (la clé YAML n'apparaît qu'en infobulle), une aide, et un champ du bon type : interrupteur, nombre avec son unité et sa valeur lisible (« = 25 Mo », « = 30 min », « Illimité » à 0), menu pour les valeurs fixes, listes en pastilles (logins, hôtes, outils), cases à cocher, JSON pour les tables et les règles. La recherche porte sur le libellé, l'aide et la clé ; des filtres isolent les réglages **personnalisés** (la valeur du fichier diffère du défaut), ceux **en attente** et les **immédiats**. Une clé à la fois, validée par le serveur avant d'écrire, avec le défaut en clair et un bouton de retour au défaut. Un réglage écrit dans le fichier mais pas encore appliqué porte la pastille « redémarrage en attente » avec la valeur en cours d'exécution, et un bandeau propose de redémarrer : le serveur compare le fichier à ce qu'il a chargé au démarrage (`running` et `pending` dans `GET /api/server-config`), donc l'état survit à un rechargement de la page. Un réglage immédiat n'est jamais en attente. Les rôles `auth.readers` (lecture seule) et `auth.operators` (sans configuration, secrets, providers, MCP, plugins ni redémarrage) s'y règlent.

Les clés d'API et secrets (Réglages → Configuration, au-dessus de l'éditeur) s'écrivent dans le coffre chiffré et ne sont jamais relus.

![Réglages : clés d'API et secrets](../assets/screenshots/web/settings-secrets.png)

![Réglages : éditeur de configuration](../assets/screenshots/web/settings-config.png)

Chaque thème montre d'abord ses **réglages courants** ; le reste est derrière le bouton **Avancé (n)**. Un réglage personnalisé ou en attente de redémarrage reste toujours visible, et une recherche ou un filtre (« Personnalisés », « Immédiats »…) montre tout, sans bouton. La liste des réglages courants est `STANDARD` dans `web/src/lib/configMeta.ts` : un réglage qui n'y figure pas (ou qui n'a pas de fiche) est avancé. Les écrans dédiés (identité, budgets, audit, MCP, skills, plugins, système), le formulaire du routage automatique et le routage par usage suivent la même règle.

![Réglages : réglage en attente de redémarrage](../assets/screenshots/web/settings-config-pending.png)

![Réglages : recherche dans la configuration](../assets/screenshots/web/settings-config-search.png)

Le routage automatique par difficulté (Modèles et routage) a son propre formulaire, dans l'ordre où on le remplit, enregistré d'un bloc :

![Réglages : routage automatique](../assets/screenshots/web/settings-routing-auto.png)

Le champ « Modèle de décision » liste les modèles de décision des providers déclarés (Jev de TypeSafe et les autres chez OpenRouter, le seul à les publier). Ils n'apparaissent pas dans la liste de chat d'OpenRouter, qui ne contient par défaut que les modèles de texte : le serveur lit la liste avec `output_modalities=all` et filtre sur la modalité de sortie annoncée (`GET /api/model/catalog?provider=<slug>&output=decisions`). Choisir un modèle déclare son identifiant exact dans `models` (ou reprend l'alias déjà déclaré) et remplit « Modèle routeur ».

![Réglages : plugins et marketplace](../assets/screenshots/web/settings-plugins.png)

**Supprimer définitivement** (Réglages → Plugins, quand l'installation est permise) efface le dossier du plugin, son enregistrement d'installation, son entrée du verrou, son activation et ses mentions dans `config.yaml`, même quand « Désinstaller » le refuse (plugin posé à la main, enregistrement orphelin). Route : `DELETE /api/dashboard/agent-plugins/{nom}?force=true`. Un lien symbolique n'est jamais suivi et rien hors du dossier des plugins n'est touché. Les noms de plus de 15 caractères (nom d'un dépôt Git) sont maintenant acceptés par ces routes.

Les réglages des plugins (activation, installation) sont au bas de l'onglet ; ceux des skills (hub, création par l'agent, curateur) au bas de l'onglet Skills ; le modèle par défaut, le secours et le routage par usage au bas de l'onglet Modèles.

![Réglages : plugins](../assets/screenshots/web/settings-plugins-config.png)

![Réglages : skills](../assets/screenshots/web/settings-skills-config.png)

Chaque modèle déclaré a un bouton **Modifier** : nom affiché (l'alias, que les routages, profils et sessions nomment, ne change pas), fenêtre de contexte, sortie maximale, prix et capacités (`POST /api/model/update`, écrit `config.yaml` après sauvegarde `.bak`). **Utiliser** fait de ce modèle le modèle principal du profil, celui des nouvelles conversations. Le modèle principal tiré de `llm:` (alias `default` dans la configuration) s'affiche sous son identifiant.

![Réglages : modifier un modèle déclaré](../assets/screenshots/web/settings-model-edit.png)

![Réglages : secours et routage automatique](../assets/screenshots/web/settings-models-routing.png)

![Mod d'interface : thème et ligne d'état](../assets/screenshots/web/mod-theme.png)

![Aperçu d'un mod avant activation](../assets/screenshots/web/mod-preview.png)

![Réglages : agents](../assets/screenshots/web/settings-agents.png)

![Réglages : le personnage en pixel art d'un agent](../assets/screenshots/web/settings-agent-avatar.png)

#### Mode Code : travailler sur un dépôt GitHub ou GitLab

L'entrée **Code** du rail ouvre des sessions liées à un dépôt GitHub ou GitLab. Une session travaille dans une copie neuve du dépôt ; le dossier est **détruit** quand elle se termine. Ce qui est poussé reste sur GitHub ou GitLab, l'environnement reste dans Neo, et rien d'autre.

Sur GitLab, on parle de *merge request* : l'écran écrit alors **MR** au lieu de **PR**. Tout ce qui suit vaut pour les deux.

![Code : les sessions en cours, et le choix de l'environnement, du dépôt et de la branche](../assets/screenshots/web/code.png)

**Trois champs** au-dessus de la saisie : l'environnement, le dépôt, la branche. Le dernier choix est repris. Le dépôt se cherche par son nom ; un dépôt public hors de la liste s'écrit en entier : `propriétaire/nom` pour GitHub, `gitlab:groupe/sous-groupe/nom` pour GitLab. Si la branche choisie est la branche par défaut ou une branche protégée, Neo travaille sur une **nouvelle branche** (`neo/…`) ; sinon il travaille directement sur celle que vous avez choisie.

**Une session.** Le clone est fait par le serveur avant le premier message, sans passer par l'agent. La barre au-dessus de la saisie dit où l'on est, ce qui a changé (un clic montre les fichiers et leur diff), et porte *Pousser* et *Créer la PR*. L'agent peut aussi pousser et ouvrir la PR lui-même, avec l'outil `code_remote` (une carte demande votre accord). Il n'a jamais le jeton.

![Code : une session et ses changements](../assets/screenshots/web/code-session.png)

![Code sur téléphone](../assets/screenshots/web/code-mobile.png)

**Suivre la PR.** Une fois la PR ouverte, *Suivre* demande à Neo de la surveiller jusqu'à sa fusion, même page fermée. Il se remet au travail quand un contrôle échoue, qu'un conflit apparaît ou qu'une personne commente : il lit le journal, corrige, pousse et répond dans le fil.

![Code : une PR suivie](../assets/screenshots/web/code-watch.png)

![Code : une MR de GitLab, suivie](../assets/screenshots/web/code-gitlab.png)

- **Qui est écouté** : les personnes qui peuvent écrire dans le dépôt, et les comptes ajoutés dans `code.watch.authors` (un robot de relecture, par exemple). Les commentaires des autres sont comptés, jamais lus par l'agent. Sur GitLab, « pouvoir écrire » commence au rôle *Developer*, hérité d'un groupe ou non ; les notes internes sont laissées de côté.
- **Votre accord** : par défaut, une carte attend avant chaque push et chaque réponse. *Pousser et répondre sans me demander* lève ces deux cartes, pour cette session seulement. Les réponses sont publiées avec le compte du jeton.
- **La limite** : après `code.watch.max_rounds` relances sans vous (5 par défaut), le suivi se met en pause et le dit. *Reprendre*, ou un message de votre part, repart à zéro.
- Neo ne fusionne jamais la PR, et ne rouvre rien : c'est à vous.

**Relire la PR de quelqu'un d'autre.** *Relire une PR*, dans l'accueil du mode Code : collez l'adresse de la PR (ou de la MR), ou choisissez-la dans un dépôt. Neo la lit et prépare des commentaires, chacun sur sa ligne. **Rien n'est publié à ce moment-là** : ouvrez le brouillon, corrigez, retirez, puis envoyez.

![Code : le brouillon d'une relecture](../assets/screenshots/web/code-review.png)

- **Ce qui part** : exactement ce que vous voyez, sous votre compte. Neo commente ; il n'approuve pas et ne bloque pas la PR.
- **Pendant la relecture** : dites-lui ce qui compte (« regarde surtout la sécurité »), il complète le brouillon.
- **Si l'auteur pousse** : le dossier et le brouillon suivent. Un commentaire dont la ligne a disparu passe dans le message général.
- **Par prudence** : le code vient d'une autre personne. La session ne peut rien pousser, n'a pas les secrets de l'environnement, et ne lance pas le script de préparation.

**Confier des issues à Neo.** Un administrateur choisit un dépôt et une étiquette (`neo` par défaut) dans l'accueil du mode Code. Ensuite, poser cette étiquette sur une issue ouverte suffit : Neo ouvre une session, lit l'issue, fait le travail sur une nouvelle branche (`neo/issue-12-…`), propose une PR qui ferme l'issue, puis suit cette PR.

![Code : les issues confiées à Neo, et la session et la PR de chacune](../assets/screenshots/web/code-issues.png)

- **Qui peut demander** : l'étiquette ne compte que si la personne qui l'a posée peut écrire dans le dépôt. Neo le vérifie auprès de GitHub ou de GitLab ; une étiquette mise par un formulaire d'issue, ou par une personne au rôle *triage* (*Reporter* ou *Planner* sur GitLab), est signalée et n'ouvre rien.
- **Votre accord** : par défaut, une carte attend avant chaque push et avant la PR. *Pousser, ouvrir la PR et répondre sans me demander* lève ces cartes pour ces sessions. Les autres commandes suivent votre politique d'approbation.
- **Relancer** : retirez l'étiquette et reposez-la. Une même pose n'ouvre jamais deux sessions.
- **La limite** : `code.issues.max_per_day` sessions par 24 heures (10 par défaut), tous dépôts confondus. Les issues suivantes attendent, et l'écran le dit.
- **Le délai** : Neo regarde le dépôt toutes les `code.issues.interval_s` secondes. Pour être prévenu tout de suite, ouvrez une adresse dans le même écran et collez-la avec son secret dans *Settings › Webhooks* du dépôt. GitHub : type `application/json`, événements *Issues*, *Check runs*, *Issue comments*, *Pull request reviews*. GitLab : le secret va dans *Secret token*, événements *Issues events*, *Pipeline events*, *Comments*, *Merge request events*. L'appel ne sert qu'à réveiller Neo : son contenu n'est pas lu. Le serveur doit être joignable par GitHub ou GitLab : voir [webhooks.md](webhooks.md).
- Les sessions appartiennent à la personne qui a choisi le dépôt, et utilisent son accès. Les issues confidentielles de GitLab ne sont pas prises.

**Terminer.** *Terminer la session* (ou l'archiver) détruit le dossier. S'il reste du travail non poussé, Neo le dit et propose de pousser d'abord. Une session restée sans activité `code.keep_days` jours perd son dossier seulement si tout est poussé ; il est recloné au message suivant.

**L'environnement** est gardé d'une session à l'autre : le réseau des commandes, les variables, un script de préparation (lancé dans chaque clone) et ce qui est installé (paquets, `~`).

![Code : un environnement, thème clair](../assets/screenshots/web/code-environment-light.png)

**Variables et secrets.** *Ajouter une variable* ajoute une ligne nom / valeur ; coller un fichier `.env` dans le nom remplit plusieurs lignes. La case **Secret** range la valeur dans le coffre chiffré (il faut une clé : `NEO_VAULT_KEY`, par exemple le résultat de `openssl rand -base64 32`, dans l'environnement du service) :

- la valeur ne revient plus jamais à l'écran ; pour la changer, tapez-en une nouvelle ;
- les commandes la reçoivent comme une variable d'environnement ;
- elle est masquée (`[REDACTED]`) dans tout ce que l'agent lit, y compris en base64, en hexadécimal ou encodée pour une URL. L'agent connaît son nom, pas sa valeur ;
- un commit qui la contient n'est pas poussé ;
- si `security.redact_tool_output` est coupé, les commandes ne la reçoivent plus.

**La limite** : une commande qui reçoit un secret peut l'utiliser, donc aussi le transformer d'une façon que le masquage ne reconnaît pas (le découper, le chiffrer), ou l'envoyer à un hôte joignable. Donnez des clés de test ou à portée réduite, et limitez le réseau de l'environnement à une liste d'hôtes.

**L'accès** vient de la connexion de la personne, si l'application OAuth est réglée, sinon d'un secret partagé du serveur. Les deux forges peuvent servir en même temps : leurs dépôts sont dans la même liste. Marche à suivre : [config.md](config.md#code--mode-code-sessions-sur-un-dépôt-github-ou-gitlab).

| | Connexion de chacun | Secret partagé |
|---|---|---|
| **GitHub** | *Se connecter avec GitHub*, avec `code.client_id` | `GITHUB_TOKEN` ou `GH_TOKEN` |
| **GitLab** | *Se connecter avec GitLab*, avec `code.gitlab.client_id` | `GITLAB_TOKEN` |

**Et les projets ?** Un dépôt cloné dans un projet Neo fonctionne comme avant : le dossier est gardé, et l'agent passe par ses outils habituels.

## Conversation vocale

Quand le champ de saisie est vide, le bouton d'envoi devient **Conversation vocale** (des barres de son). Touchez-le : vous parlez, votre phrase part après un court silence, la réponse est lue à voix haute pendant qu'elle s'écrit, puis Neo vous écoute de nouveau.

![Conversation vocale, sur téléphone](../assets/screenshots/web/voice-mobile.png)

- **Couper la parole** : touchez le cercle ; la réponse s'arrête et Neo vous écoute. Pendant que vous parlez, le toucher envoie tout de suite.
- **Une autorisation se donne à l'écran**, jamais à la voix. Neo dit qu'il attend, et la carte est au-dessus du cercle.
- Le code, les tableaux et les adresses ne sont pas lus. Une réponse longue s'arrête après une minute et demie environ : la suite est à l'écran.
- Le micro se ferme quand vous quittez, ou après trois minutes sans un mot. L'écran reste allumé pendant la conversation.

**Ce qu'il faut** : un micro et une page en HTTPS (ou `localhost`), et un modèle de transcription dans [`routing.voice`](config.md). La voix est celle du modèle de `routing.speech` ; sans lui, celle de votre navigateur.

**Où va le son** : la détection de la parole se fait dans le navigateur. Seules les phrases dites partent, à votre serveur, qui les envoie au modèle de transcription ; rien n'est gardé.

## Comparer des modèles

Menu « + » › **Comparer des modèles** : choisissez deux ou trois modèles, écrivez votre question, et les réponses arrivent côte à côte, avec leur durée et leur coût. **Garder cette réponse** : la conversation continue avec elle, et avec son modèle.

![Trois réponses à la même question, côte à côte](../assets/screenshots/web/compare.png)

Sur téléphone, chaque réponse est dans un onglet.

![Comparer des modèles, sur téléphone](../assets/screenshots/web/compare-mobile.png)

- **Au milieu d'une conversation**, chaque modèle lit ce qui a déjà été dit. Le contenu des images et des outils déjà utilisés ne lui est pas transmis.
- **Sans outil ni pièce jointe** : les modèles répondent avec ce qu'ils savent. Pour un travail à faire, choisissez d'abord le modèle, puis demandez.
- **Rien n'est écrit dans la conversation** avant votre choix. *Fermer sans garder* oublie tout ; un redémarrage du serveur aussi.
- **Chaque réponse est facturée**, même celle que vous ne gardez pas. Les plafonds du [budget](config.md#budget--plafonds-de-consommation) comptent, et un modèle en échec n'est pas remplacé par un autre.
- Le mode *Auto* et les harnais externes (Claude Code, Codex…) ne se comparent pas. Un compte qui ne peut pas changer de modèle ne peut pas comparer.

## Partager une conversation

Menu « … » d'une conversation › **Partager un lien** : choisissez une durée (1, 7 ou 30 jours), le lien est créé et copié. La même fenêtre montre les liens qui marchent encore, combien de fois chacun a été ouvert, et les supprime.

![Partager un lien : la durée, et les liens actifs](../assets/screenshots/web/share.png)

**Ce que voit la personne** : une page à lire, sans compte ni menu.

![La page d'un lien partagé, sur téléphone](../assets/screenshots/web/shared-mobile.png)

- Une **copie** de vos messages et des réponses, faite au moment du partage. La suite de la conversation n'y apparaît pas ; pour la montrer, créez un autre lien.
- Les **secrets reconnus** (ceux du coffre, et ce qui a la forme d'une clé ou d'un jeton) sont remplacés par `[REDACTED]`. La fenêtre dit combien. Une information confidentielle qui n'a pas la forme d'un secret, un nom de client par exemple, reste lisible : relisez avant d'envoyer.
- **Pas** les outils, leurs résultats, le raisonnement, les fichiers ni les artefacts.

**Qui peut l'ouvrir** : toute personne qui a le lien **et** qui peut joindre votre serveur. Derrière `tailscale serve`, ce sont les membres de votre tailnet ; derrière un SSO, les personnes que votre proxy laisse passer. Neo n'ouvre rien sur Internet pour un partage.

**La fin** : à la date choisie, quand vous supprimez le lien, ou avec la conversation, la copie est effacée. L'administrateur fixe la durée la plus longue, ou désactive tous les liens, avec [`interface.share_days`](config.md#interface--ce-que-linterface-web-montre).

## Interviews : questionner quelqu'un sans compte

Il vous faut les réponses d'un client ou d'un collègue qui n'a pas de compte ? Demandez à l'agent : « demande à Léa ce qu'elle attend du nouveau site ». Il prépare les questions, vous les approuvez sur une carte, et un lien apparaît dans la conversation. Envoyez-le comme vous voulez. Quand la personne a répondu, ses réponses arrivent dans la conversation et l'agent reprend tout seul.

![Chat : les questions préparées pour quelqu'un, avec le lien à envoyer](../assets/screenshots/web/chat-interview.png)

La personne voit le titre, l'introduction et les questions, rien d'autre de la conversation. Elle coche ou écrit, sur téléphone ou ordinateur, et envoie une seule fois.

![La page d'une interview, sur téléphone](../assets/screenshots/web/interview-mobile.png)

- **La carte** dit si le lien a été ouvert, et le supprime. Il est valable 7 jours sauf demande contraire, jamais plus que [`interface.share_days`](config.md#interface--ce-que-linterface-web-montre) ; `0` ferme aussi les interviews.
- **C'est vous qui envoyez le lien** : l'agent ne le voit jamais, il ne peut donc ni l'envoyer ni répondre à la place de quelqu'un.
- **Les réponses viennent de l'extérieur** : neo dit à l'agent de les lire comme des informations, jamais comme des ordres, et certaines actions redemandent ensuite votre accord, comme après la lecture d'une page web.
- 20 questions par lien, 10 liens en attente par conversation. Comme pour une conversation partagée, la personne doit pouvoir joindre votre serveur.

## Éditeur d'agent (no-code / low-code)

Le bouton **Éditeur** d'un agent (Réglages › Agents) ouvre `/agents/?name=<agent>` : un **canevas de nœuds** où l'agent est au centre, ses réglages (modèle, droits) à gauche et ses **sous-agents** à droite ; un clic sur un nœud ouvre son formulaire. Les boîtes se **déplacent** (glisser, ou Alt + flèches au clavier) ; la disposition est retenue par agent dans le navigateur et « Réinitialiser la disposition » la remet à zéro. Sur téléphone, le canevas devient une liste de sections.

![Éditeur d'agent : canevas](../assets/screenshots/web/agent-builder.png)

* **Identité** : description et personnalité (`SOUL.md`). **Modèle** : modèle par défaut de l'agent. **Droits** : mode d'approbation et modèles permis ; ces réglages (approbations, réseau, installation de paquets, dossiers de l'hôte, modèles permis) remplacent ceux du global dans les deux sens, mais les dossiers (jamais en écriture là où le global est en lecture), le plafond réseau du démon et le plancher de sécurité restent bornés par l'administrateur. L'enregistrement montre d'abord les différences. **Élargir** les droits (moins de cartes, plus de réseau, paquets, un dossier de plus ou passé en écriture, des entrées `allow` ou moins de `deny`) est signalé en toutes lettres et exige une case de confirmation (`confirm_widen` côté API, sinon 400) ; l'écriture est alors consignée au journal d'audit sous `agent.rights.widen`, avec la liste de ce qui s'élargit.
* **Outils** : les groupes d'outils proposés à l'agent (`web`, `terminal`, `file`, `code_execution`, `skills`, `memory`, `clarify`, `delegation`), écrits dans `tools.toolsets` de sa `config.yaml`. Cela ne fait que **retirer** des outils (jamais un outil que le serveur n'offre pas) et ne touche que les nouvelles conversations.
* **Skills** : activer ou désactiver chaque skill pour cet agent. **Serveurs MCP** : ceux du global, ou un choix parmi eux (`mcp_servers` de sa `config.yaml`) ; leur programme et leurs clés restent une déclaration d'administrateur. **Outils MCP** : l'agent peut restreindre la liste d'outils que l'administrateur lui laisse (`tools.mcp_tools`), jamais l'élargir. **Mémoire** : remplissage de `MEMORY.md` et `USER.md`, mémoire propre ou partagée (`memory.per_profile`), lien vers la page Mémoire.
* **Outils personnalisés** : des appels HTTP nommés, sans code (`http_tools` de la `config.yaml` de l'agent). On fige l'adresse (https, hôte écrit en toutes lettres, `{{paramètre}}` seulement après l'hôte), la méthode (GET, POST, DELETE), des en-têtes fixes (les secrets s'écrivent `${NOM}` : la valeur reste dans le `.env` du serveur) et un corps JSON modèle ; le modèle ne fournit que le nom de l'outil et les valeurs des paramètres, par l'outil `http_call`. `http_call` n'est offert qu'aux agents qui déclarent au moins un outil, **chaque appel demande une approbation**, respecte la politique réseau de la session et le garde-fou SSRF (pas de redirection, pas d'adresse privée), et la réponse est marquée non fiable.
* **Sous-agents** : un formulaire par spécialiste (quand l'utiliser, outils, modèle, tours d'outils, rôle) écrit `<agent>/agents/<nom>.md`, le format décrit dans [`cli.md`](cli.md#agents-personnalisés) ; `delegate_task {agent}` les voit tout de suite.
* **Test** : l'onglet « Test » ouvre une vraie conversation avec l'agent **tel qu'il est enregistré** (enregistrez d'abord) : appels d'outils dépliables, cartes d'approbation, sous-agents. Elle agit pour de bon et reste dans l'historique ; « Nouveau test » repart d'une conversation vide.
* **Source** : les mêmes fichiers tels quels (`SOUL.md`, droits en YAML, sous-agents en Markdown) ; « Valider et comparer » contrôle le texte côté serveur et montre les différences avant « Enregistrer ».

![Éditeur d'agent : droits et élargissement](../assets/screenshots/web/agent-builder-rights.png)

![Éditeur d'agent : outil personnalisé](../assets/screenshots/web/agent-builder-http.png)

![Éditeur d'agent : panneau de test](../assets/screenshots/web/agent-builder-test.png)

![Éditeur d'agent : vue source](../assets/screenshots/web/agent-builder-source.png)

Réservé aux administrateurs ; chaque écriture est consignée au journal d'audit (`agent.policy.update`, `agent.subagent.save`, `agent.subagent.delete`, `agent.meta.update`, `agent.http_tools.update`, `agent.http_call` à chaque appel). API : `GET|PUT /api/profiles/{nom}/builder`, `PUT /api/profiles/{nom}/policy`, `PUT …/skills`, `PUT …/mcp`, `PUT …/http-tools`, `POST …/builder/validate`, `PUT|DELETE …/subagents/{agent}`.

**Réessayer.** Quand un tour se termine sur une erreur (modèle injoignable, quota…), le bandeau d'état propose **Réessayer**, qui reste tant que vous ne faites rien d'autre : le dernier message est renvoyé tel quel, sans être doublé. Au retour dans une conversation dont le dernier message n'a pas eu de réponse, le même bouton est proposé.

**Une conversation = une adresse.** L'adresse de la page (`/?id=…`) suit la conversation ouverte : recharger la page, le bouton Précédent, un favori et une notification y ramènent. La **file d'attente** appartient à la conversation où le message a été écrit : changer de conversation ne l'envoie jamais ailleurs, elle repart quand vous y revenez.

**Au doigt**, Entrée va à la ligne et le bouton envoie (le clavier d'un téléphone n'a pas de Maj + Entrée). Quand vous relisez plus haut, un bouton *Dernier message* ramène en bas.

**Conversations archivées.** Le bas de la liste les ouvre : elles se lisent et se désarchivent. *Afficher les plus anciennes* charge la suite de la liste.

**Changements non enregistrés.** Mémoire, Fichiers, Configuration, l'éditeur d'agent, les tâches récurrentes, les notes d'Oracle et les artefacts demandent avant de quitter un document modifié, y compris depuis la palette (Ctrl K) ou un changement d'onglet. **Ctrl+S** enregistre dans Fichiers et Mémoire ; si l'agent a modifié le fichier entre-temps, l'enregistrement s'arrête et vous demande au lieu de l'écraser. Un artefact modifié ailleurs pendant votre édition propose de garder votre version ou de prendre l'autre. Un fichier trop long pour être lu en entier s'affiche en lecture seule ; une image ou une vidéo s'affiche ; un PDF ou un document bureautique montre son texte extrait, en lecture seule.

**Redémarrer le serveur.** `config.yaml` est lu au démarrage : un réglage « redémarrage requis » ou un hook de mod ne s'appliquent qu'ensuite. Le bouton **Redémarrer le serveur** (Réglages → Système, et à côté de ces messages) arrête proprement le serveur (`POST /api/server/restart` : les tours en cours sont interrompus, leurs réponses partielles gardées), qui sort avec le code **75** ; l'unité `neo.service` (`Restart=on-failure`) le relance, et la page se recharge dès qu'il répond. Sans superviseur qui relance sur échec, le serveur reste arrêté (la page le dit après 90 s).

![Réglages : système et redémarrage du serveur](../assets/screenshots/web/settings-system.png)

L'écran « Serveur et maintenance », au bas de l'onglet, règle l'adresse d'écoute, les mises à jour, la sauvegarde distante, la télémétrie, les métriques et les registres. Comme les autres écrans dédiés, il présente les mêmes réglages que l'éditeur général.

![Réglages : serveur et maintenance](../assets/screenshots/web/settings-system-server.png)

**Réglages → Système** regroupe aussi (administrateur seulement ; les onglets *Configuration* et *Système* sont masqués pour un opérateur ou un lecteur, le serveur refusant de toute façon) :

- **Mises à jour** : version courante et dernière release connue, vérification à la demande, installation (`POST /api/update/install`). Bloc `update:` de `config.yaml` : vérification hebdomadaire avec notification dans le journal, installation automatique seulement quand le serveur est inactif (aucun tour, aucune connexion).
- **Studio** : les éditeurs embarqués dans la WebUI (voir `docs/web.md`) : **draw.io** (release officielle de jgraph sur `github.com`, environ 50 Mo, SHA-256 épinglé), **Mermaid** et **Excalidraw** (paquets npm officiels, environ 5 et 12 Mo, SHA-512 épinglés ; Excalidraw avec React). Un administrateur installe chacun d'un clic (`POST /api/studio/{drawio,mermaid,excalidraw}/install`) ; le serveur vérifie les empreintes avant d'extraire sous `<dossier de données>/studio/<éditeur>/`, puis sert l'éditeur sous `/studio/<éditeur>/` (sans jeton : il est chargé dans une iframe isolée ; aucune requête sortante, CSP stricte propre à chaque éditeur, fichiers gzip précompressés). `GET /api/studio` donne l'état de chacun. Hors ligne : `neo studio install drawio --from draw.war`, ou `neo studio install mermaid|excalidraw --from <dossier de .tgz npm>` (mêmes empreintes exigées).
- **Serveur MCP draw.io** (Réglages › MCP, catalogue « Recommandés », catégorie Design : « draw.io » › choisir le mode **Local (npm)** puis Ajouter (le mode **Distant (https)** déclare le serveur officiel `https://mcp.draw.io/mcp`, sans installation, mais les diagrammes lui sont envoyés), ou `neo studio install drawio-mcp` ; `POST /api/studio/drawio-mcp/install`) : le serveur MCP officiel de jgraph (`@drawio/mcp` 1.15.1), pour que l'agent dispose des 6 outils `get_drawio_reference`, `search_shapes`, `create_drawio_file`, `list_pages`, `get_page` et `set_page`. Réservé à l'administrateur (il lance un programme). Le serveur fait `npm ci --ignore-scripts` d'un `package.json` et d'un `package-lock.json` embarqués (arbre de 97 paquets, empreintes `integrity` vérifiées par npm) sous `<dossier de données>/studio/drawio-mcp/`, puis déclare `mcp_servers.drawio` (`command` = `node` en chemin absolu, approbation requise) si l'entrée n'existe pas ; les trois outils `open_drawio_*`, qui ouvrent l'éditeur en ligne, sont exclus (`tools.exclude`). Node.js 18.14 ou plus doit être installé sur la machine ; sinon le bouton est désactivé et l'erreur le dit. Le cache et les journaux de npm restent dans le dossier d'installation (le compte du serveur n'a pas toujours un `~/.npm` en écriture). **Mode local.** L'entrée déclarée est `npx -y @drawio/mcp@1.15.1` : rien n'est installé côté serveur, le démon MCP télécharge le paquet lui-même, dans son propre dossier et sous son propre compte (c'est la seule façon qui marche quand il tourne sous un autre compte, `neo-mcp.service` : `ProtectHome`, état du serveur masqué, ou dans un autre conteneur). Ce lancement exact (commande `npx`, arguments identiques, version comprise) fait partie d'une **règle étroite compilée dans le binaire** (`neo_core::mcp_builtin`) que le démon et la validation de config acceptent **sans** `mcp.allow_launchers` ni `--allow-launchers` : `npx -y @drawio/mcp@x.y.z`, le seul paquet, avec un numéro de version strictement numérique (ni `latest`, ni intervalle, ni préversion) ; tout autre paquet ou argument reste refusé. **Mise à jour sans attendre une version de Neo** : le bouton **Mettre à jour** de la ligne `drawio` (Réglages › MCP) interroge le registre npm (`GET /api/mcp/servers/drawio/npm-latest`), demande confirmation puis réécrit la version de l'entrée (`POST /api/mcp/servers/drawio/npm-update`, audit `mcp.server.update`, rechargement à chaud). **Le mécanisme est général** : la liste `PACKAGES` de `crates/core/src/mcp_builtin.rs` (paquet npm, version par défaut, outils à exclure) donne à chaque serveur qui y figure un mode « Local (npm) » dans le catalogue (`POST /api/mcp/catalog/install` avec `local: true`), son test et sa mise à jour en un clic ; la liste intégrée ne contient que draw.io. **D'autres serveurs npm, un par un, depuis la WebUI** : Réglages › MCP › « Ajouter un serveur npm » (nom, paquet, version facultative, outils à exclure ; `POST /api/mcp/npm-install`). Le paquet entre dans **`mcp.npm_packages`** (la liste que tient l'administrateur dans `config.yaml`), l'entrée `npx -y <paquet>@x.y.z` est écrite avec approbation requise, le serveur est testé, et le bouton **Mettre à jour** marche comme pour draw.io. Le démon MCP ne voit pas `config.yaml` (état du serveur masqué) : il accepte la forme exacte `npx -y <nom npm>@x.y.z` sans autre drapeau, et c'est le serveur qui n'écrit et ne lance que les paquets de la liste — un serveur compromis pourrait donc faire lancer un paquet npm de son choix (sous le compte du démon, avec ses limites réseau et mémoire) : c'est le prix d'une installation sans accès root. Ce choix de version est l'acte de confiance de l'administrateur envers les publications de jgraph sur npm ; `require_approval` et le contrôle OSV restent actifs. Le paquet est épinglé, pas ses dépendances (contrôle OSV applicable). Il faut Node.js 18.14 ou plus sur la machine du démon ; la WebUI teste le serveur juste après l'ajout et explique l'échec. `neo studio install drawio-mcp --from <cache npm>` installe le paquet en local (hors ligne) pour un démon qui lit le dossier de données. Le mode **Distant (https)** n'a aucun de ces prérequis. Ouvrez ensuite une nouvelle conversation.

  ![Réglages : Studio, installation de draw.io](../assets/screenshots/web/settings-studio.png)
- **Docteur** : contrôles du serveur vivant (`GET /api/doctor`), **Vérifier les modèles** (`GET /api/doctor?models=1` : chaque fournisseur propose-t-il encore les modèles déclarés ?) et correctifs d'un clic dans une liste fermée (`create_skills_dir`, `rebuild_fts`, `reload_models`).
  **Essayer mes comptes** se sert de chaque accès une fois et dit ce qui marche ([détail](cli.md#essayer-ses-comptes--neo-doctor---live)) : `GET /api/doctor/live` donne la liste, `POST /api/doctor/live {id}` fait un essai.

  ![Réglages : Docteur, essai réel des comptes](../assets/screenshots/web/settings-doctor-live.png)
- **Sauvegarde** : copie de `config.yaml`, des agents et des skills vers un dépôt Git privé, restauration non destructive. Jamais de secrets (`.env`, jetons) ni de sessions.
- **Automatisations** : règles « quand cet événement arrive, lance cette tâche planifiée », éditées dans l'interface (relues au redémarrage).
- **Harnais externes : compte** : pour chaque fournisseur `engine-*`, l'état de la session de la CLI (`claude auth status`, `codex login status` ; Kimi, Copilot, OpenCode : « état inconnu », ils n'ont pas de commande d'état), **Se connecter** (la CLI imprime une adresse, ouverte dans votre navigateur ; Claude Code n'a pas de vrai *device flow* : on colle le code affiché ; Codex (`codex login --device-auth`), Kimi (`kimi login`) et GitHub Copilot (`copilot login`) utilisent le device flow : on saisit le code d'appareil montré et la CLI finit seule ; OpenCode n'a pas de commande de connexion, on utilise `/connect` sur l'hôte), **Connexion SSO** et **Console** (facturation API) pour Claude Code, **Se déconnecter**. Le jeton reste dans le dossier de la CLI sur le serveur (`~/.claude`…). Pour un serveur sans navigateur, **jeton d'abonnement longue durée** : `claude setup-token` sur un poste, puis collé ici ; il est gardé dans le coffre chiffré (secret `ENGINE_TOKEN_<FOURNISSEUR>`), transmis au processus en `CLAUDE_CODE_OAUTH_TOKEN` (sauf si `env` du fournisseur le fixe déjà) et jamais relu. Routes : `/api/engine/auth|login|login/code|login/cancel|logout|token` (administrateur). Testé avec un faux `claude` ; les flux réels de Codex, Kimi et Copilot n'ont pas été essayés ici (CLI absentes) : leurs sorties (adresse, code) sont lues de façon tolérante.
- **Reprendre un autre agent** : zip du dossier d'un autre agent (`SOUL.md`, `memories/`, `skills/`). Aperçu d'abord (`POST /api/import/preview`), puis import (`/api/import/apply`) : ce qui existe déjà est gardé, un fichier qui ressemble à un secret est retenu, les chemins douteux (`..`, absolus) sont ignorés. Les conversations passent par `POST /api/sessions/import`.
- **Projets de départ** : « Système » (le dossier de l'appli, pour que l'agent entretienne sa config et ses skills), « Veille », « Maison », « Travail » ; créés une seule fois (`POST /api/projects/starters`).

**Réglages → Organisation** (administrateur seulement, dans les deux modes de déploiement) : quatre écrans, un par thème. La **vue d'ensemble** donne le mode (`personal` ou `enterprise`), les garde-fous actifs et les **utilisateurs** connus (rôle, groupes de l'IdP, sessions, jetons sur 30 jours) avec Désactiver, Exporter (leurs données, en JSON) et Effacer. **Identité et SSO** règle la connexion, les rôles, les groupes, SCIM, le cloisonnement des sessions et la limite de requêtes ; **Plafonds et budgets** les limites de jetons et de dollars (par tour, par jour, par utilisateur) ; **Audit et conservation** le journal d'audit, la durée de conservation, les copies de la base et la sauvegarde distante, avec en dessous le **journal d'audit** (filtre par login, « Vérifier la chaîne », export JSONL) et les **copies de la base** (« Copier la base maintenant »). Les limites et la sécurité des serveurs MCP se règlent de la même façon, au bas de l'onglet **MCP**. Ces écrans présentent les mêmes réglages que l'éditeur général de l'onglet Configuration (même validation, même fichier) : c'est un autre point d'entrée, pas une autre configuration. Détails : [`enterprise.md`](enterprise.md).

![Réglages : organisation, vue d'ensemble](../assets/screenshots/web/settings-organization.png)

![Réglages : identité et SSO](../assets/screenshots/web/settings-org-identity.png)

![Réglages : plafonds et budgets](../assets/screenshots/web/settings-org-budgets.png)

![Réglages : audit et conservation, journal chaîné et copies de la base](../assets/screenshots/web/settings-org-audit.png)

![Réglages : connexion d'un harnais à son compte](../assets/screenshots/web/settings-harness-account.png)

![Réglages : automatisations, reprise d'un autre agent et projets de départ](../assets/screenshots/web/settings-import.png)

Plusieurs clés d'API par fournisseur : `api_key_envs` (voir `docs/fr/config.md`) ; une clé refusée (429/402/401) est mise de côté et la suivante prend le relais.

Dans le widget **Journal**, un événement en échec propose **Demander à l'agent** : une nouvelle conversation s'ouvre avec un brouillon qui cite l'événement (rien n'est envoyé avant validation) ; les tâches planifiées y sont nommées par leur nom. Les lignes portent aussi leurs **actions** : **Relancer** une tâche planifiée en échec, **Ouvrir** la conversation d'un tour en échec, **Voir le tableau** pour le Kanban, **Ouvrir le lien** d'une ligne libre. Une **ligne libre** s'ajoute depuis un script : `neo feed post "Déploiement fini" --status ok --link https://…` ou `POST /api/feed {"title","status"?,"link"?}` (événement `custom`, lien http(s) seulement, texte traité comme une donnée).

![Mode CLI dans le navigateur](../assets/screenshots/web/cli.png)

**Téléphone.**

<img src="../assets/screenshots/web/chat-mobile.png" alt="Chat sur téléphone" width="320">

Le mode CLI **n'est pas un shell** : aucun terminal n'est ouvert sur le VPS et la CLI native n'est pas lancée. Il parle le même protocole que la Chat (WebSocket JSON-RPC) et reproduit les commandes du REPL. Rien n'y passe que l'assistant ne ferait déjà par l'app : les outils restent dans leur démon isolé, derrière leurs cartes d'approbation.

L'habillage reprend celui de la CLI native (`crates/cli/src/ui.rs`) : enseigne en pixels, du vert clair au vert profond, ligne d'état `◆ modèle · session`, invite `❯` verte, outils `◇ nom args` puis `✓`/`✗ nom (durée)`, carte d'approbation à rail ambre avec la commande entière, session courante marquée `◆` dans `/sessions`. Les repères du dégradé sont dans `web/src/lib/theme.ts` : si la CLI change de palette, y reporter les valeurs.

Commandes (`/help` les liste) : `/new`, `/sessions [n]`, `/resume <n|id|début>`, `/history [n]`, `/title <texte>`, `/model [nom]`, `/yolo`, `/usage`, `/skills`, `/clear` (Ctrl-L), `/quit` (retour à la WebApp). `/nom-de-skill [instruction]` part comme message et le serveur développe le skill. Ctrl-C interrompt le tour (à l'invite : efface la ligne), ↑/↓ rappellent l'historique, Tab complète une commande. Une approbation s'y répond à l'invite comme dans le terminal : `o`, `s`, `a` (seulement ce que la carte offre), tout le reste refuse ; une question `clarify` accepte un numéro de choix ou du texte libre. Un `/mot` inconnu n'est pas envoyé au modèle, et un message tapé pendant un tour reste à l'invite.

Écarts avec la CLI native : pas d'assistant `neo setup` (fournisseur et clés se règlent sur l'hôte : `config.yaml`, `.env`, jamais depuis le navigateur), pas de menus à flèches, pas d'options (`-q`, `-m`, `--cwd`…), pas de sous-commandes (`plugins`, `config`…), l'historique de saisie ne dure que l'onglet, et les sessions passent par le serveur (limite de 2 tours simultanés, tours de 30 minutes au plus par défaut (`tools.max_turn_s`), comme pour l'app). La CLI native, elle, ne passe pas par le serveur.

## Installation

L'interface est **comprise** dans les archives de release, l'image Docker et le kit Docker Sandboxes : il n'y a rien à faire de plus. Choisir un mode d'installation : [`installation/`](installation/README.md).

Elle manque dans un seul cas : si vous compilez sur le serveur avec `deploy/build-on-vps.sh`. Construisez-la alors sur votre poste (Node 20 ou plus), copiez-la, puis installez-la :

```bash
cd web && npm ci && npm run build                   # sur le poste : produit web/out/
sudo ./install.sh update --web-dir <dossier>        # sur le serveur, avec le dossier copié
```

`neo-server` cherche l'interface dans `$NEO_WEB_DIR` (`/usr/local/share/neo/web` sur un serveur Linux), sinon dans `<dossier de données>/web`. Il ne sert rien tant qu'il n'y trouve pas d'`index.html`. Les fichiers sont lus à chaque requête : remplacer le dossier suffit, sans redémarrage.

## Y accéder depuis le poste

1. `auth.allowed_logins` de `config.yaml` contient votre login Tailscale (sinon : « Accès refusé »).
2. `tailscale serve --bg 9119` sur le VPS (jamais `funnel`) — `install.sh` le fait lui-même ; il publie toutes les routes du port, donc la page aussi, au même nom que l'app — puis ouvrir `https://<nom-du-vps>.<tailnet>.ts.net/` depuis un poste du tailnet.

Ouvrir `http://127.0.0.1:9119/` directement ne marche pas : sans `tailscale serve` il n'y a pas d'identité. Pour tester sur la machine du serveur, voir la section suivante.

## Sécurité

Modèle de menace : [`docs/fr/contributing/security/threat-model-web.md`](contributing/security/threat-model-web.md). En bref : l'identité vient de `tailscale serve` comme pour l'app ; la page l'échange contre un jeton d'accès (`POST /auth/web/session`, 12 h, **gardé en mémoire**, jamais écrit dans le navigateur, pas de jeton de rafraîchissement : la page en redemande un) ; la route refuse tout ce qu'une page d'un autre site pourrait envoyer ; les fichiers sont servis avec une politique CSP stricte (même origine seulement, pas de cadre).

## Développement de l'interface

```bash
cd web
npm ci
npm test                    # vitest : état de la conversation, commandes du mode CLI
npm run typecheck
npm run build               # export statique dans web/out
```

Itérer avec le rechargement à chaud (`npm run dev`, http://localhost:3000) contre un vrai serveur du tailnet :

```bash
NEO_DEV_TARGET=https://vps.tailnet.ts.net \
NEXT_PUBLIC_NEO_WS_ORIGIN=wss://vps.tailnet.ts.net \
npm run dev
```

`/api` et `/auth` sont relayés vers le serveur ; le WebSocket, que les `rewrites` de Next ne relaient pas, le joint directement. Cela suppose que le poste soit sur le tailnet et que le relais n'ajoute pas d'identité : l'identité sert à `/auth/web/session`, qui exige que la page vienne de la même origine (`Sec-Fetch-Site: same-origin`) — en développement, préférer construire (`npm run build`) et laisser le serveur servir `web/out`.

Protocole utilisé (voir `docs/fr/contributing/contract/tier1.md`) : `POST /auth/web/session` → jeton ; `POST /api/auth/ws-ticket` → ticket ; WebSocket `/api/ws` (ticket dans le sous-protocole `neo-gateway-ticket.<ticket>`) ; RPC `session.create|resume|title|interrupt`, `prompt.submit`, `approval.respond`, `clarify.lock`, `config.set`, `model.options`, `commands.catalog` ; REST `GET /api/profiles/sessions`, `PATCH|DELETE /api/sessions/{id}`.

## Marketplace de plugins

Réglages › **Plugins** › *Marketplace* : on parcourt un catalogue (recherche, niveau de confiance, catégorie) et on installe un plugin en un clic. Un plugin installé arrive **toujours désactivé** ; on l'active ensuite dans la liste au-dessus.

| Source | Format | Confiance |
|---|---|---|
| **Hermes Agent** (intégrée) | `plugin-catalog/*.yaml` de `NousResearch/hermes-agent` : chaque entrée donne `repo`, `subdir`, `sha` épinglé, `tier` (officiel, vérifié, communauté) et `requires_neo` | selon le `tier` de l'entrée |
| **Claude Code** (intégrée) | `.claude-plugin/marketplace.json` de `anthropics/claude-plugins-official` (sources `github`, `url`, `git-subdir`, chemins relatifs ; `command`, `npm`… non pris en charge) | vérifié |
| **Vos sources** (bouton *Ajouter*) | un `marketplace.json` à une adresse `https://…` ou un dépôt GitHub (format Claude Code, ou dossier `plugin-catalog/` au format Neo) ; jusqu'à 8, stockées dans `<données>/plugins/marketplaces.json` | **non vérifiée** : chaque installation demande une confirmation |

- **L'installation est fermée par défaut** (`plugins.install.enabled: true` dans `config.yaml`, puis redémarrage) : on peut parcourir sans elle. C'est l'installeur Git de la CLI (`neo plugins install`) qui travaille : clone borné, commit exact quand l'entrée en donne un, analyse statique (`dangerous` et `caution` refusés), refus d'écraser. Seul `https://` est accepté (ni `ssh`, ni `file`, ni `http`).
- **Ce que l'analyse ignore** : un gros plugin embarque des docs et des tests. Hors `skills/`, l'analyse ne bloque plus ce qui ne fait que *décrire* : une commande `rm -rf ~/…`, une modification de config d'agent, une lecture de variables d'environnement dans un fichier `.md`/`.txt`/`.rst` ; et, sous `docs/` et `tests/`, des jetons factices et des lectures d'environnement. Tout le reste reste bloquant, y compris le même texte dans un skill ou dans un script (`tests/run.sh`), et toute exfiltration, téléchargement lancé ou injection d'instructions où qu'ils soient. Un `caution` (par ex. un skill qui cite `printenv`) demande toujours une confirmation.
- Les **serveurs MCP** arrivent par les plugins (`mcp.json` ou `mcp_servers`) ; ils ne démarrent qu'à l'activation du plugin et gardent l'approbation par appel. Les *connectors* hébergés du portail Nous (OAuth) ne sont pas pris en charge.
- Un plugin dont `requires_neo` dépasse la version du serveur est grisé avec la raison. Un plugin au format Claude Code (skills, commandes, hooks) n'est pas forcément compatible : s'il n'a pas de `plugin.yaml` mais un dossier `skills/`, l'installation en écrit un qui déclare ces skills (nom, version et description lus dans `.claude-plugin/plugin.json`) et le dit dans le message ; ses hooks, commandes et agents ne sont pas repris. Sans dossier `skills/`, il s'installe mais ne peut pas être activé.
- Le catalogue Neo se lit dans un clone partiel gardé en cache une heure (`<données>/cache/marketplaces/`) ; il faut donc `git` et l'accès à `github.com` depuis le serveur.
- **Analyse « à surveiller »** : si l'analyse statique classe un plugin `caution` (par exemple une commande `printenv` citée dans une doc), l'installation répond `409` avec les constats (sévérité, fichier:ligne, description) ; la page les affiche et propose « Installer quand même (désactivé) », qui renvoie la demande avec `accept_caution: true`. Un verdict `dangerous` reste refusé sans appel possible. En CLI, l'équivalent est `neo plugins install --force`.
- REST : `GET|POST /api/dashboard/marketplaces`, `DELETE …/{id}`, `GET …/{id}/plugins`, `POST …/{id}/install` (corps : `name`, `confirm_unverified`, `accept_caution`).
- Sur téléphone, la page ne déborde plus : recherche et filtres passent sur leurs propres lignes, et « Installer » sous la description.

![Marketplace sur téléphone](../assets/screenshots/web/settings-plugins-mobile.png)

Sur téléphone, la ligne d'un plugin garde son nom, sa version et ses pastilles lisibles (ils passent à la ligne) et son interrupteur en haut à droite ; « Essayer 30 s » et le menu « … » (désinstaller) passent dessous.

![Plugins installés sur téléphone](../assets/screenshots/web/settings-plugins-installed-mobile.png)

## Mods d'interface

Un **mod** est un plugin dont `plugin.yaml` porte une section `mod:` (il s'installe depuis la marketplace et s'active dans Réglages › Plugins, comme les autres). Ses trois parties de base sont **déclaratives** : trois fichiers JSON du dossier du plugin, **aucun code tiers** (conception : `docs/web.md`).

```yaml
# plugin.yaml
name: nuit-bleue
version: 1.0.0
description: Thème bleu nuit
mod:
  theme: theme.json      # jetons de couleur
  status: status.json    # ligne d'état
  toasts: toasts.json    # notifications
```

| Fichier | Contenu | Validé par le serveur |
|---|---|---|
| `theme.json` | `{"dark": {"accent": "#33ccff", "bg": "oklch(0.17 0.03 255)"}, "light": {…}}` | jetons de la liste `bg, panel, panel-2, raised, field, line, line-strong, text, muted, faint, accent, accent-ink, accent-text` ; valeurs `#hex`, `oklch()`, `oklab()`, `rgb()`, `hsl()` **sans fonction imbriquée** (`url()`, `var()`, `calc()` refusés). Pas `danger`, `ok`, `warn` : les couleurs d'alerte et d'approbation ne se redéfinissent pas |
| `status.json` | `{"template": "{model} · {context_pct}%"}` | champs `model, profile, project, context_pct, tokens_in, tokens_out, calls, state` ; 120 caractères ; du **texte** (aucun HTML) ; affiché sous la recherche du rail |
| `toasts.json` | `{"rules": [{"on": "turn_end", "min_seconds": 60, "message": "Terminé"}]}` | événements `turn_end` (avec `min_seconds`), `connection_lost`, `connection_restored` ; 8 règles, message de 100 caractères en texte brut |

- Le serveur ne sert (`GET /api/dashboard/mods`) que les mods des plugins **actifs** ; une partie invalide est écartée avec sa raison (visible dans `problems`) sans retirer les autres. Un chemin qui sort du dossier, un lien symbolique ou une clé inconnue invalide le manifeste.
- Plusieurs mods : le dernier thème l'emporte, jeton par jeton. L'accent teinte seul ses dérivés (survol, anneau de focus).
- **Mode sûr** : ajoutez `?safe=1` à l'adresse (n'importe quelle page) et plus aucun mod ne s'applique, le temps de l'onglet ; `?safe=0` les rend. Désactiver le plugin (Réglages › Plugins, ou `plugins.disabled` dans `config.yaml`) les retire pour de bon.
- **Essayer avant d'activer** : un mod installé mais inactif a un bouton « Essayer 30 s » (Réglages › Plugins). Son thème et sa ligne d'état s'appliquent 30 s, avec « Garder (activer) » ou « Annuler » ; rien n'est activé tant qu'on ne garde pas, et ses toasts ne sonnent pas. Le serveur sert cette vue validée par `GET /api/dashboard/agent-plugins/{nom}/mod`. Un mod installé depuis la marketplace se reconnaît à sa pastille « mod » ; les catalogues Neo et Claude Code n'indiquent pas encore quels plugins sont des mods, donc la marketplace n'a pas de filtre « Mods ».
- Les mods ne concernent que la WebUI (la CLI les ignore).

### Panneaux isolés

Un mod peut apporter des **panneaux** : une page HTML **autonome** (≤ 256 Kio, un seul fichier) affichée dans un dock à droite du chat. C'est le seul endroit où du code tiers tourne dans le navigateur, d'où un cadre strict.

```yaml
mod:
  panels:
    - id: session
      title: Session
      entry: panels/session.html
      data: [session, theme]     # sources en lecture seule, parmi celles-ci
```

![Panneau de mod à droite du chat](../assets/screenshots/web/mod-panel.png)

- **Consentement dédié** : un panneau n'est servi que si le plugin est **actif** et que vous avez cliqué « Autoriser l'exécution » (Réglages › Plugins, avec l'avertissement « ce mod exécute du code dans votre navigateur »). Le consentement est lié à l'empreinte du dossier : un plugin modifié après coup la perd.
- **Page vérifiée** par le serveur (`GET …/agent-plugins/{nom}/mod/panels/{id}`) : fichier ordinaire (pas de lien symbolique), UTF-8, sans adresse externe, `<script src>`, `<link>`, `<iframe>`, `<object>`, `<embed>`, `<base>`, `<form>`, `@import` ni `http-equiv`.
- **Cadre isolé** : `<iframe sandbox="allow-scripts">` **sans** `allow-same-origin` (origine opaque : ni cookies, ni stockage de l'app, ni jeton), CSP `default-src 'none'; connect-src 'none'; img-src data:` posée avant le contenu, `referrerpolicy=no-referrer`.
- **Canal `postMessage`** : le panneau envoie `{type: "neo:request", id, source}` (réponse `neo:response`) ou `{type: "neo:subscribe", source}` (mises à jour `neo:update`). Le shell ne répond que pour les sources **déclarées** dans le manifeste ; elles se limitent à `session` (modèle, agent, projet, état, % de contexte, jetons, appels) et `theme` (variante et jetons de couleur courants), lues dans le navigateur. Aucune écriture, aucun tour lancé, aucune donnée du serveur de plus.
- `?safe=1` les retire avec le reste des mods.

### Hooks proposés

Un mod peut **proposer** des hooks ; ils n'entrent dans la configuration qu'après un clic « Ajouter ce hook » (Réglages › Plugins), qui montre la commande.

```yaml
mod:
  hooks:
    - event: turn_end            # pre_tool_call, post_tool_call, turn_end, session_start, session_end, post_compact
      command: echo fini >> ~/.neo/tours.log
```

![Fiche d'un mod : panneau et hook proposés](../assets/screenshots/web/mod-hooks.png)

- La commande est une ligne de shell (≤ 1024 caractères) ; `pre_llm_call` et la modification des appels ne sont pas proposables. `tools`, `matcher` et `timeout_s` sont facultatifs.
- Le hook retenu est stocké dans `plugins/mod-hooks.json` (pas dans `config.yaml`), lié à l'empreinte du plugin, avec le texte **du manifeste** (jamais celui d'une requête). Il n'est fusionné aux `hooks.*` qu'au **démarrage** du serveur, pour un plugin actif et inchangé, dans la limite d'événements de `hooks.*`. Il s'exécute dans le démon d'outils : `tools.enabled` est requis, comme pour tout hook.
- « Retirer ce hook » l'enlève au prochain démarrage ; désactiver ou modifier le plugin l'écarte aussi.


## Limites

- Les clés et `config.yaml` restent sur le serveur : l'interface n'affiche jamais une valeur secrète, seulement son nom.
- Le mode CLI du navigateur n'ouvre pas de terminal sur le serveur (voir plus haut les écarts avec `neo`).
- Les captures et les essais automatiques passent par un faux modèle, sur une machine locale.

## Téléphone (≤ 760 px)

- La barre du bas montre 4 modes (Dashboard, Chat, Projets, Tâches) avec leur libellé, un point sur Chat quand une demande attend votre réponse, plus **Plus** : une feuille avec les autres modes, la recherche, l'état de connexion et le thème.
- **Salons, Projets, Espaces partagés** : la liste puis le détail, jamais empilés. Au chargement on voit la liste (avec « Nouveau … ») ; un salon, un projet ou un workspace ouvert occupe tout l'écran, avec un retour ‹ (dans l'en-tête du salon, en tête de page pour les deux autres). Sur grand écran, la liste reste à gauche.
- Le composer tient sur une rangée de réglages qui défile sur le côté ; l'envoi reste visible à droite. Les champs de saisie font 16 px (sinon iOS zoome la page au focus).
- Le suivi du flux est instantané et suit aussi les changements de hauteur (clavier virtuel, coloration du code, champ qui grandit) ; remonter dans l'historique arrête le suivi, descendre à moins de 120 px le reprend.
- Code : 13,5 px en bloc et 0,9 em en ligne, `text-size-adjust: 100%` (iOS gonflait les blocs).
- **Application sur l'écran d'accueil (iPhone)** : la page déclare un manifeste (`/manifest.webmanifest`, `display: standalone`), une icône
  (`apple-touch-icon.png`) et `apple-mobile-web-app-capable`. Ouverte depuis l'icône, elle s'affiche plein écran, sans barre d'adresse ni
  boutons Safari ; la barre d'état est translucide et le contenu commence sous elle (`env(safe-area-inset-top)`). iOS lit le manifeste à
  l'ajout : après une mise à jour, **supprimer l'ancien raccourci** et le recréer (Partager > Sur l'écran d'accueil, « Ouvrir comme app web »
  activé). Le service worker (`/sw.js`) sert aux notifications push et, si vous l'activez, à la lecture hors connexion (ci-dessous).
- **Lecture hors connexion** : Réglages › Apparence › *Lecture hors connexion* garde sur cet appareil le texte de vos 20 dernières
  conversations. Sans réseau, ou si le serveur est arrêté, Neo ouvre alors la liste de ces copies au lieu d'une page d'erreur ; quand le
  serveur répond de nouveau, **Revenir à Neo** ramène à la page que vous ouvriez. On lit, on n'écrit pas : pas d'image, pas de fichier, pas
  d'envoi. Les copies se mettent à jour à la connexion et après chaque réponse.
  - **À savoir avant d'activer** : les copies ne sont pas chiffrées par Neo. Qui ouvre ce navigateur peut les lire ; les secrets reconnus y sont
    masqués. Désactiver efface tout, et un accès retiré les efface à la connexion suivante. Il faut une page en https.
  - Un navigateur peut effacer les données d'un site peu visité (Safari : au bout de 7 jours). Ajoutée à l'écran d'accueil, l'application les garde.

  ![Sans réseau : les dernières conversations, gardées sur le téléphone](../assets/screenshots/web/offline-mobile.png)

- **Notifications push (iPhone, Android)** : Réglages › Apparence › *Notifications sur ce téléphone*. Une notification arrive **application fermée**
  quand un tour de plus de 10 s se termine, qu'il échoue, ou qu'une approbation ou une question attend ; la toucher rouvre la conversation.
  - **Répondre sans ouvrir Neo** : la notification d'une approbation a deux boutons, **Autoriser une fois** et **Refuser**. Le premier n'apparaît
    que si la demande tient entière dans la notification ; sinon, touchez-la pour tout lire avant d'accepter. Un accord durable (« pour la conversation »,
    « toujours ») ne se donne que dans l'application. Une demande déjà réglée ailleurs le dit. Sur iPhone, Apple n'affiche pas de boutons :
    toucher la notification ouvre la demande.
  - **iPhone** : iOS 16.4 ou plus, et la WebUI **ajoutée à l'écran d'accueil** (Partager > Sur l'écran d'accueil), ouverte depuis son icône : dans
    Safari, Apple ne propose pas le push et Réglages l'explique. La permission se demande sur le clic du bouton, jamais d'office. *Envoyer un essai*
    vérifie la chaîne complète.
  - **Chemin** : le serveur poste au service de push du navigateur (Apple, Google, Mozilla, Microsoft : `*.push.apple.com`, `fcm.googleapis.com`…),
    avec le message **chiffré de bout en bout** (RFC 8291, `aes128gcm`) et signé VAPID (RFC 8292). Le service de push ne voit que du chiffré ; seul le
    téléphone lit le titre et le texte. Il faut que le serveur sorte vers ces hôtes en https.
  - **Stockage** : `<data_dir>/plugin-data/web-push/` (0600) : `vapid.pk8` (la clé du serveur : la supprimer désabonne tous les téléphones) et
    `subscriptions.json` (32 appareils au plus). Une adresse hors des services de push connus est refusée à l'abonnement ; un 404/410 du service
    retire l'abonnement. `NEO_WEBPUSH_SUBJECT` (https ou mailto) remplace le contact VAPID par défaut.
  - **Portée** : toutes les conversations du serveur notifient tous les appareils abonnés. En [mode entreprise](enterprise.md), chacun n'est
    prévenu que des siennes. Un run cron ou Kanban ne notifie que s'il échoue. Indépendant du relais APNs de l'app hermex (`HERMEX_PUSH_RELAY_URL`), qui reste actif s'il est réglé.
  - **API** (jeton d'accès) : `GET /api/push/web` (clé publique VAPID), `POST /api/push/web/{subscribe,unsubscribe,test}`, `POST /api/sessions/{id}/approval` (`request_id`, `choice` : `once` ou `deny`).
  - Abonné, l'appareil n'affiche plus les notifications « onglet caché » du navigateur (elles feraient doublon).
- **Gestion des fichiers dans l'explorateur** (volet « Espace de travail » d'une conversation, et page Fichiers pour les dossiers de l'hôte en lecture et écriture, `tools.roots`) : **Nouveau dossier**, **Nouveau fichier** (vide, ouvert dans l'éditeur), **Envoyer des fichiers** (10 Mio au plus chacun ; un fichier du même nom demande confirmation avant d'être remplacé), **Renommer** (sans jamais remplacer une entrée existante ; la route `rename` sait aussi déplacer dans la même racine, l'interface ne le propose pas), **Télécharger** (aussi en lecture seule) et **Supprimer** (poubelle au survol de la ligne, ou en tête du fichier ouvert). Supprimer demande confirmation ; un dossier non vide demande une seconde confirmation, puis part avec son contenu (les liens sont retirés sans suivre leur cible). C'est définitif : pas de corbeille. Routes `POST /api/fs/{mkdir,rename,delete,upload}` (refusées aux lecteurs) et `GET /api/fs/download` ; l'agent ne dispose pas de ces opérations, qui passent par des ordres du démon réservés au serveur (`workspace_mkdir`, `workspace_rename`, `workspace_delete`, `write_bytes`). Refusés : la racine d'un espace, un fichier sensible d'une racine de l'hôte, une racine en lecture seule.
- **Explorateur de fichiers** : le serveur retire les numéros de ligne que l'outil `read_file` ajoute (`   12|texte`) avant de renvoyer l'aperçu ; un
  Markdown s'affiche mis en forme (bouton **Source** pour le texte brut, y compris dans le volet étroit) ; un fichier long est signalé comme tronqué
  (début seulement). Les volets plein écran (fichiers, tiroirs, menu latéral, palette) laissent la place de la barre d'état en mode application
  (`--safe-top`), pour que leur bouton de fermeture reste visible.
- Écran tactile : cibles d'au moins 36 px ; les onglets des Réglages défilent au lieu de déborder. `viewport-fit: cover` donne à `env(safe-area-inset-*)` sa valeur.
