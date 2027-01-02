# Chat

Parler à un agent dans le navigateur. [Toutes les pages sur l'interface](../web.md).

Le premier écran propose l'agent et le projet sous le titre, le modèle sous la zone de saisie. La conversation est créée à l'envoi du premier message.

![Chat : premier écran, réglages avant d'écrire](../../assets/screenshots/web/chat-home.png)

![Chat : conversation avec réponse en Markdown (tableau, code)](../../assets/screenshots/web/chat-conversation.png)

![Chat : conversation, thème clair](../../assets/screenshots/web/chat-conversation-light.png)

**Accueil.** Une personne sans conversation est accueillie une fois, quel que soit son navigateur : ce que fait neo, les agents qu'elle peut utiliser, le mot et le contact de l'entreprise, et une chose à essayer. Quand il reste quelque chose à configurer (un service à connecter, un compte Slack ou Teams à lier), c'est listé aussi, avec un lien vers *Réglages › Intégrations*. *Aide › Revoir l'accueil* le rouvre. En mode personnel, il renvoie aussi vers le choix d'un modèle et la création d'un projet.

![Accueil d'une nouvelle personne](../../assets/screenshots/web/welcome.png)

## Ajouter quelque chose : le bouton « + »

**+** joint une image (PNG, JPEG, GIF, WebP) ou un fichier (document, code, texte) ; vous pouvez aussi le déposer sur la conversation, ou coller une capture. Sur téléphone : **Prendre une photo**, **Photothèque** (un HEIC d'iPhone est converti en JPEG) et **Joindre un fichier**. Le même menu porte *Mode plan*, *Valider le plan*, *Comparer des modèles*, *Apprendre de cette conversation* et l'espace partagé.

![Chat : le menu « + » joint une image ou un fichier et porte le mode plan](../../assets/screenshots/web/chat-plus.png)

![Chat sur téléphone : le menu « + » propose l'appareil photo, la photothèque et les fichiers](../../assets/screenshots/web/chat-mobile-plus.png)

## Régler le modèle : la pastille du modèle

La pastille du modèle *règle* : modèle, effort, vitesse et **autonomie** (demander / équilibrée / libre : à quel point l'agent demande avant d'agir). Un point orange dit que l'autonomie est « libre », un éclair que le **mode rapide** est actif, un signe vert que le mode Matrix l'est. Les salons ont la même pastille, « Réglages ».

![Chat : la pastille du modèle ouvre ses réglages](../../assets/screenshots/web/chat-options.png)

**Effort de raisonnement.** Le sélecteur n'offre que les niveaux que le modèle accepte et dit ce que chacun change. Un Claude ou un GPT récent en a cinq ou six, un DeepSeek trois : *Faible*, *Élevé*, *Maximal*. *Automatique* laisse neo prendre le niveau médian ; un harnais externe (Claude Code, Codex…) garde alors le sien. La règle complète est dans [config.md](../config/models.md#quel-effort-est-envoyé).

![Chat : le sélecteur d'effort](../../assets/screenshots/web/chat-effort.png)

- Les niveaux viennent de `reasoning_levels`, sinon du provider, sinon de la table intégrée.
- Un modèle sans raisonnement n'a pas de sélecteur ; un modèle inconnu propose faible, moyen et élevé.
- L'animation de la barre se choisit dans Réglages › Apparence › *Animation de l'effort* : pixels (par défaut), particules, chevrons, montagnes, neurones ou synthwave. Les trois couleurs de chaque scène se modifient, à la main ou depuis une palette ; *Rétablir* rend celles d'origine. Le navigateur s'en souvient, et la scène se fige quand le système demande moins de mouvement.

![Réglages : animation de l'effort](../../assets/screenshots/web/settings-effort-animation.png)

**Raisonnement du modèle.** Certains modèles publient leur réflexion avant de répondre. Par défaut elle est **masquée** : pendant l'attente, vous voyez seulement « Réflexion… 12 s ». Réglages › Apparence › *Raisonnement du modèle* la garde *repliée* (une ligne à ouvrir) ou *affichée* ; la palette (Ctrl K, « raisonnement ») aussi. Le choix est retenu dans le navigateur ; le défaut de tout le monde se règle dans la [configuration](../config/server.md#interface--ce-que-linterface-web-montre).

![Réglages › Apparence : raisonnement du modèle, masqué par défaut](../../assets/screenshots/web/settings-appearance.png)

## Commandes et mentions

Taper `/` en début de message ouvre la liste des commandes de l'interface, des vôtres et des skills de l'agent (flèches, Entrée ou Tab pour choisir, Échap pour fermer).

| Commande | Effet |
|---|---|
| `/compact` | résume le contexte |
| `/new` | une nouvelle conversation |
| `/title <titre>`, `/model [nom]` | le titre, le modèle |
| `/plan [on\|off]`, `/matrix [on\|off]` | le mode plan, le mode Matrix |
| `/yolo [on\|off]` | ne plus demander d'accord dans cette conversation |
| `/undo` | retire le dernier message et sa réponse |
| `/apprendre` ou `/skill` | relit la conversation : retient ce qui compte en mémoire et crée un skill si une procédure se réutilise (aussi dans le menu « + ») |
| `/help` | l'aide |

Une commande ne part jamais au modèle ; un `/mot` inconnu n'est pas envoyé non plus. Une **commande personnalisée** (étiquette « perso ») ou un skill part comme un message et le serveur le déroule ; le texte de la commande est replié sous votre message.

![Chat : « / » ouvre la liste des commandes et des skills](../../assets/screenshots/web/chat-slash.png)

**Chercher dans ses conversations.** Quand aucune conversation ne contient tous les mots, celles qui les contiennent tous sauf un sont montrées, et le mot manquant est nommé (jusqu'à six mots simples ; une recherche avec guillemets, `OR`, `NOT` ou `*` reste exacte).

**Ce qu'elle trouve, et à quelle vitesse.** Sur 20 questions en français et en anglais (accents, pluriels, terminaisons, codes exacts), 18 trouvent leur conversation en premier ; les deux échecs sont des terminaisons que la recherche ne rapproche pas (`hire` pour « hiring », `translate` pour « translation »). Sur 100 000 messages en SQLite, sur une machine à 4 cœurs, une recherche prend environ 50 ms, et environ 120 ms pour un mot que presque tous les messages contiennent. Mesuré par `crates/store/tests/search_measure.rs`.

**Noter une réponse.** (Un administrateur peut le désactiver avec `interface.ratings: false`.) Sous la réponse finale d'un tour, deux boutons disent si elle était bonne ou mauvaise ; pour une mauvaise, on peut dire pourquoi (faux, incomplet, trop long, pas ce qui était demandé) et écrire un commentaire, gardé pour vous et dans l'export de vos données. Il y a une note par personne et par réponse : un second appui la retire. Vos notes font partie de l'export et de l'effacement de vos données, et partent avec la conversation. L'agent ne les voit pas. Les administrateurs lisent des comptes par agent et par modèle, sans conversation ni nom, dans *Réglages › Consommation* (la part de bonnes réponses à partir de 5 notes) ou par `GET /api/ratings` ; *Exporter en JSON* (`GET /api/ratings/export`) donne chaque note avec son agent, son modèle, sa raison et son jour, sans nom, conversation ni commentaire. Sur une mauvaise, **Préparer un cas de test** demande ce qu'une bonne réponse doit contenir et télécharge un fichier [`neo eval`](../cli/eval.md) avec vos messages, l'agent et le modèle : relisez-le, puis gardez-le. La notation existe dans le Chat, le mode Code et Oracle.

**Fichiers lus.** Le résultat de `read_file`, une fois l'appel d'outil ouvert, est montré avec les couleurs du langage du fichier et ses numéros de ligne en marge : une copie ne les emporte pas.

**Mentions.** `@` au début d'un mot propose les agents, puis les conversations récentes (sans tenir compte des accents ni de la casse). Un agent s'insère en `@nom` ; une conversation en référence lisible, `« titre » (conversation <id>)`, que l'agent peut retrouver avec son outil de recherche de sessions. La mention reste du texte, et rien n'est envoyé ni lancé tant que vous n'avez pas validé.

![Chat : liste des mentions @](../../assets/screenshots/web/chat-mentions.png)

**Clavier.** Dans un champ vide, flèche haut reprend votre dernier message (puis les précédents) ; pendant un tour, Échap depuis le champ arrête l'agent. `?` affiche tous les raccourcis. **Au doigt**, Entrée va à la ligne et le bouton envoie. Quand vous relisez plus haut, un bouton *Dernier message* ramène en bas.

## Approbations

Pour un fichier, la carte montre ce qui sera écrit (le contenu, ou les lignes retirées et ajoutées) ; pour une commande, la commande. Elle rappelle ce que couvrent « Pour la session » et « Toujours », et le temps qu'il reste avant le refus automatique, y compris quand on rejoint une demande déjà ouverte.

Dans la demi-seconde où une carte apparaît, clics et touches sont ignorés : un double clic sur la précédente n'approuve pas la suivante.

**Ne plus demander ce que vous acceptez toujours.** Quand vous avez accepté trois fois la même commande, la carte suivante propose une règle : *Accepter et ne plus demander pour* `cargo test …`. Rien ne change tant que vous n'appuyez pas. La règle est étroite :

- elle ne vaut que pour vos conversations, avec cet agent, dans ce dossier ;
- `…` remplace d'autres noms (un test, un paquet, un fichier du dossier), et seulement pour les outils de développement courants (`cargo test`, `git diff`, `pytest`, `ls`…) ; toute autre commande est couverte à la lettre ;
- une option que la règle ne montre pas demande toujours, comme une commande dangereuse, enchaînée, redirigée, ou qui installe des paquets ;
- elle ne sert jamais à une tâche planifiée, ni quand la conversation a lu du contenu extérieur (web, e-mail).

Un refus remet le compte à zéro. Vos règles, avec le nombre de fois où chacune a servi, sont en bas de Réglages › **Agents**, où vous pouvez les retirer. `approvals.suggest_rules: false` désactive le tout ([config.md](../config.md)).

![Chat : au bout de trois fois, la carte propose de ne plus demander](../../assets/screenshots/web/chat-approval-rule.png)

**Une demande ne passe pas inaperçue.** Sans réponse, le serveur refuse une demande d'accord au bout de quelques minutes. Quand une conversation que vous ne regardez pas attend un accord ou une réponse :

- un **bandeau** le dit sur toutes les pages : « Répondre » y mène, « Plus tard » le masque pour cette demande ;
- l'entrée Chat porte un badge, comme le titre de l'onglet du navigateur ;
- page cachée, une notification arrive si vous les avez activées ;
- pour un agent d'un **salon**, le bandeau nomme le salon, « Répondre » l'ouvre, et le nombre s'affiche sur l'entrée Salons (`room` dans `session.active_list`).

*Ne plus demander d'accord dans cette conversation* (menu « … ») coupe les cartes ; un badge « Sans confirmation » le rappelle.

## Mode plan

Dans le menu **+**, l'interrupteur *Mode plan* met la conversation en lecture seule : l'agent explore, puis soumet un plan. Il s'affiche en Markdown dans une carte avec *Approuver et exécuter* (le mode plan se lève et l'agent agit) ou *Continuer à planifier* (avec un commentaire facultatif pour réviser).

Il faut les outils (`tools.enabled`), et une conversation créée après la mise à jour du serveur. Ne pas confondre avec *Valider le plan*, qui relit la liste d'étapes (`todo_list`).

![Chat : mode plan activé dans les options](../../assets/screenshots/web/chat-plan-mode.png)

## Fichiers modifiés par l'agent

Menu « … » → *Fichiers modifiés par l'agent* (ou « Revoir et rétablir » sous une réponse qui a modifié des fichiers) : la liste des fichiers que l'agent a écrits, avec le diff de chacun par rapport à l'état actuel. Un diff montre en marge les vrais numéros de ligne, avant et après ; copier le code ne les emporte pas.

- *Rétablir* revient à l'état d'avant l'agent. Le démon garde d'abord l'état actuel, donc c'est annulable ; impossible pendant un tour.
- *Garder* retire le fichier de la liste sans y toucher.
- **Commiter ces fichiers…** indexe ces fichiers (ce que vous aviez déjà indexé part avec) et fait rédiger un message par le modèle de la conversation, dans le style des derniers commits (gabarit `commit_message`). Vous le relisez avant de valider ; *Annuler* désindexe. Le commit passe par le démon, sans réseau : jamais de push.

Cela s'appuie sur les instantanés du démon d'outils : `tools.checkpoints.enabled` (désactivé par défaut) ; sinon le volet l'explique. Un fichier écrit plusieurs fois revient à son état d'avant la première écriture encore conservée (`tools.checkpoints.max_per_session`).

![Chat : fichiers modifiés par l'agent, diff et Rétablir / Garder](../../assets/screenshots/web/chat-changed-files.png)

## Onglets, reprises et brouillons

- **Onglets** : dès que vous avez ouvert deux conversations, une rangée d'onglets (six au plus, gardés dans le navigateur) permet de passer de l'une à l'autre. Un point dit où en est chacune : pulsant pour un tour en cours, orange quand l'agent vous attend, vert pour une réponse non lue. La liste des conversations le dit aussi (« En cours… », « Attend votre réponse »).
- Un fichier modifié par l'agent s'affiche en diff dans le détail de l'outil, avec les couleurs de son langage.
- **Régénérer et modifier** : sous la dernière réponse, *Régénérer* retire l'échange et renvoie votre message ; le crayon de votre dernier message le retire (après confirmation) et remet son texte dans la zone de saisie. Rien de tout cela pendant un tour.
- **Bifurquer** : depuis une réponse, ou pour toute la conversation (menu « … »), une copie s'ouvre avec **ses propres fichiers**, tels qu'ils étaient à ce moment ; l'original ne bouge pas. Un dossier de la machine n'est pas copié : les deux conversations y travaillent. Une ligne le dit, et nomme les fichiers qui n'ont pas pu être remis en l'état (`tools.checkpoints.enabled` garde ce qu'il faut pour cela).
- **Réessayer** : quand un tour se termine sur une erreur (modèle injoignable, quota…), le dernier message est renvoyé tel quel, sans être doublé. Le bouton revient aussi quand vous rouvrez une conversation restée sans réponse.
- **Une conversation = une adresse** (`/?id=…`) : recharger la page, le bouton Précédent, un favori et une notification y ramènent. Un message en attente appartient à sa conversation : il ne part jamais ailleurs, et repart quand vous y revenez.
- **Conversations archivées** : le bas de la liste les ouvre ; elles se lisent et se désarchivent. *Afficher les plus anciennes* charge la suite.
- **Changements non enregistrés** : toute page avec un éditeur demande avant de quitter un document modifié (Mémoire, Fichiers, Configuration, l'éditeur d'agent, les tâches récurrentes, les notes d'Oracle, les artefacts), y compris depuis la palette ou un changement d'onglet. **Ctrl+S** enregistre dans Fichiers et Mémoire ; si l'agent a modifié le fichier entre-temps, l'enregistrement s'arrête et vous demande au lieu de l'écraser.

![Chat : onglets des conversations ouvertes](../../assets/screenshots/web/chat-tabs.png)

**Première visite.** Si le modèle proposé n'a pas de clé d'API, l'écran vide le dit et permet à un administrateur de la coller sur place (elle est rangée dans le coffre du serveur, puis essayée). Si le coffre n'est pas configuré, il indique la ligne à ajouter dans `.env`. Un compte refusé voit son identifiant et ce qu'il faut ajouter à `auth.allowed_logins`.

L'état des autres conversations vient du serveur (`session.active_list`, relu toutes les 4 s, 15 s quand la page est cachée).

## Dictée

Un bouton micro enregistre, puis insère le texte transcrit dans le message sans l'envoyer. Il apparaît si le serveur déclare [`routing.voice`](../config.md) (un modèle de transcription `openai-compatible` avec sa clé), si le navigateur a un micro et si la page est en HTTPS ou sur `localhost` (`getUserMedia` l'exige, y compris derrière `tailscale serve`). L'audio passe par `POST /api/audio/transcribe` : aucune clé dans le navigateur.

## Le navigateur et l'écran de l'agent

Avec [`web.browser.enabled`](../config/web-and-screen.md#webbrowser--un-navigateur-pour-lagent), l'agent ouvre des pages dans un vrai navigateur isolé, les lit et s'en sert. Une carte d'accord précède chaque clic, chaque saisie et chaque choix : elle nomme l'élément et le site (`click button "Commander" on boutique.example`). Ses captures arrivent dans le fil comme des artefacts.

Quand l'agent se sert d'un programme à fenêtres, le volet *Écran de l'agent* le montre en direct, à côté de la conversation. Vous pouvez **prendre la main**, faire un geste vous-même, puis la rendre : [un écran pour l'agent](../computer-use.md). Vous pouvez aussi lui [montrer une tâche](../computer-use.md#montrer-une-tâche), dont il fait un skill.
