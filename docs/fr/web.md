# Interface web (chat, projets et salons dans le navigateur)

Une interface Next.js (`web/`) pour parler à l'assistant depuis votre navigateur, alors que neo tourne sur un serveur. **Elle est servie par `neo-server` lui-même** : une seule adresse (celle de `tailscale serve`), une seule origine pour la page, l'API et le WebSocket, rien d'autre à exposer.

```
navigateur --https--> tailscale serve --loopback--> neo-server :9119
                      ajoute l'identité             sert la page, /api et /api/ws
```

Les modes sont dans un bandeau à gauche : **Dashboard** en haut, puis trois groupes (Converser, Automatiser, Système). Sur un écran étroit (moins de 1100 px), le bandeau se replie sur ses icônes ; sur téléphone, il devient une barre en bas de l'écran. Le thème est sombre par défaut ; le clair, ou celui du système, se choisit au pied du bandeau.

| Mode | Adresse | Ce que c'est |
|---|---|---|
| [**Chat**](web/chat.md) | `/` | La liste des conversations (filtrer, épingler, renommer, archiver, supprimer) et la conversation en Markdown : outils repliables, cartes d'approbation, questions `clarify`, bouton Arrêter, contexte utilisé. |
| [**Dashboard**](web/dashboard.md) | `/today/` | Un tableau de bord en **widgets**, que vous choisissez et rangez. |
| [**Le bureau**](web/dashboard.md#le-bureau) | `/office/` | Vos agents en pixel art à bord d'un vaisseau, branchés ou non, et ce qu'ils font maintenant. S'ouvre depuis le Dashboard. |
| [**Projets**](web/projects.md) | `/projects/` | Des dossiers de l'hôte qui regroupent des conversations, et les espaces partagés. |
| [**Salons**](web/projects.md) | `/rooms/` | Plusieurs agents qui se répondent par `@handle`. |
| [**Artefacts**](web/artifacts.md) | `/artifacts/` | Ce que l'agent a produit : documents, pages, images, diagrammes, vidéos. |
| [**Code**](web/code.md) | `/code/` | Des sessions sur un dépôt GitHub ou GitLab. |
| [**Tâches**](web/projects.md#tâches) | `/kanban/` | Des tableaux Kanban : tâches confiées à des agents. |
| [**Récurrentes**](web/projects.md#tâches-récurrentes) | `/cron/` | Des tâches planifiées, décrites en clair (« Chaque jour à 08:30 »), et leurs résultats. |
| **Oracle** | `/oracle/` | Un seul assistant qui pilote le reste : [Oracle](oracle.md). Désactivé par défaut. |
| [**Mémoire**](web/settings.md#mémoire) | `/memory/` | `MEMORY.md`, `USER.md` et l'âme (soul) d'un agent. |
| [**Fichiers**](web/settings.md#fichiers) | `/files/` | Les dossiers de l'hôte (`tools.roots`) et Git. |
| [**Réglages**](web/settings.md) | `/settings/` | Modèles, apparence (dont la **langue**), skills, MCP, **intégrations** (Slack, Teams, clés d'API), plugins, agents, configuration et clés, usage, système, **organisation** ([mode entreprise](enterprise.md)). |
| **Aide** | `/aide/` | Comment ça s'organise, en une page, et **Quoi de neuf** : chaque nouveauté a un bouton **Montre-moi** qui ouvre l'écran et désigne l'élément. |

**Agent = profil.** L'interface parle d'« agents » ; côté serveur, l'API, `config.yaml` et les RPC gardent le mot `profile`. Chaque agent a un **personnage en pixel art**, tiré de son nom, que vous pouvez changer dans Réglages → Agents.

**Aide.** Le modèle en une page, avec un lien vers chaque écran.

![Aide : comment ça s'organise](../assets/screenshots/web/help.png)

<details>
<summary>En détail : personnages, couleurs des projets, pastilles, polices</summary>

- **Personnage** : grille 16×16 ; un clic sur le visage ouvre l'éditeur (tenue, peau, coiffure, couleur des cheveux, visage, accessoire, ou « Au hasard »). Sans choix, il est tiré du nom de l'agent, donc toujours le même. Le choix est gardé dans le dossier de l'agent (`assets/pixel-avatar.json` ; `avatar` dans `GET /api/profiles`, `PUT /api/profiles/{nom}/avatar`). Le visage s'affiche dans le sélecteur d'agent et sous le titre de la conversation.
- **Quoi de neuf** : *Montre-moi* fait clignoter l'élément (adresse `?tour=nom`, élément `data-tour`) ; le badge « nouveau » disparaît une fois la page quittée (mémoire du navigateur).
- **Projets** : chacun peut avoir une **couleur** (huit teintes, dans sa fiche) ; une pastille la rappelle dans la liste.
- **Pastille de santé**, au pied du bandeau : verte, ambre ou rouge, elle résume le docteur. L'infobulle ajoute la mémoire du serveur et les tours en cours, un clic ouvre Réglages → Système (`?tab=system`). Les comptes sans accès au docteur ne la voient pas.
- **Oracle** garde le message en cours de frappe d'une page à l'autre, et le remet dans le champ s'il n'a pas pu partir ; de même, un brouillon par salon.
- Les polices sont servies par le serveur, sans appel externe ; le système de design est décrit dans [`DESIGN.md`](../../DESIGN.md).

</details>

![Oracle : la conversation avec l'assistant qui pilote Neo, et le travail confié à des sessions](../assets/screenshots/web/oracle.png)

*Les captures sont générées par [`scripts/screenshots`](../../scripts/screenshots/README.md) sur des données fictives (liste dans [`docs/assets/screenshots/manifest.json`](../assets/screenshots/manifest.json)).*

## Tout le reste

<!-- Anciennes ancres : un lien vers une section déplacée arrive ici. -->
<a id="chat"></a><a id="ajouter-quelque-chose--le-bouton---"></a><a id="régler-le-modèle--la-pastille-du-modèle"></a><a id="commandes-et-mentions"></a><a id="approbations"></a><a id="mode-plan"></a><a id="fichiers-modifiés-par-lagent"></a><a id="onglets-reprises-et-brouillons"></a><a id="dictée"></a><a id="le-navigateur-et-lécran-de-lagent"></a><a id="mode-matrix"></a><a id="suivre-un-sous-agent"></a><a id="artefacts-et-studio"></a><a id="artefacts-vivants--des-chiffres-qui-restent-à-jour"></a><a id="studio--modifier-ce-que-lagent-a-produit"></a><a id="conversation-vocale"></a><a id="comparer-des-modèles"></a><a id="partager-une-conversation"></a><a id="interviews--questionner-quelquun-sans-compte"></a><a id="projets-espaces-partagés-et-salons"></a><a id="tâches"></a><a id="tâches-récurrentes"></a><a id="dashboard"></a><a id="le-bureau"></a><a id="bilan-du-mois"></a><a id="budgets-des-providers"></a><a id="mode-code--travailler-sur-un-dépôt-github-ou-gitlab"></a><a id="une-session"></a><a id="suivre-la-pr"></a><a id="relire-la-pr-de-quelquun-dautre"></a><a id="confier-des-issues-à-neo"></a><a id="lenvironnement-et-ses-secrets"></a><a id="laccès"></a><a id="éditeur-dagent-no-code--low-code"></a><a id="élargir-les-droits-dun-agent"></a><a id="outils-personnalisés-dun-agent"></a><a id="qui-peut-modifier-un-agent"></a><a id="modèles"></a><a id="configuration"></a><a id="skills"></a><a id="plugins"></a><a id="agents"></a><a id="système"></a><a id="organisation"></a><a id="mémoire"></a><a id="fichiers"></a><a id="serveurs-mcp"></a><a id="sur-téléphone"></a><a id="lecture-hors-connexion"></a><a id="notifications"></a><a id="marketplace-de-plugins"></a><a id="mods-dinterface"></a><a id="panneaux-isolés"></a><a id="hooks-proposés"></a><a id="développement-de-linterface"></a>

| Page | Ce qu'on y trouve |
|---|---|
| [Mode Matrix et sous-agents](web/sub-agents.md) | l'agent répartit le travail ; suivre ce qu'il confie |
| [Studio](web/studio.md) | modifier un document, une image, une vidéo ou un diagramme |
| [Conversation vocale](web/voice.md) | parler à un agent, et l'entendre |
| [Comparer des modèles](web/compare.md) | la même question à plusieurs modèles |
| [Partager et questionner](web/sharing.md) | montrer des messages, ou poser des questions, à une personne sans compte |
| [Éditeur d'agent](web/agent-editor.md) | la personnalité, les droits, les outils et les sous-agents d'un agent, sans code |
| [Serveurs MCP](web/mcp.md) | relier l'agent à d'autres services |
| [Sur téléphone](web/phone.md) | écran d'accueil, lecture hors connexion, notifications |
| [Plugins, mods et développement](web/extending.md) | la marketplace, les thèmes et panneaux, le code de l'interface |

## Langue, couleurs, confort

**Langue.** L'interface existe en français et en anglais. Par défaut elle suit la langue du navigateur (français pour un navigateur en français, anglais sinon) ; Réglages › Apparence › Langue la fixe. La page arrive déjà dans la bonne langue : la construction la prépare deux fois, et le serveur choisit la version d'après le cookie `neo.locale` ou `Accept-Language`.

![Dashboard en anglais : la page est pré-rendue dans la langue du visiteur](../assets/screenshots/web/today-en.png)

**Couleurs.** Réglages › Apparence › *Couleurs* personnalise l'interface, avec une palette pour le thème sombre et une pour le clair : accent (six teintes proposées), fond, volets, cartes, texte, texte atténué, bordures. Un aperçu suit chaque changement et le contraste (WCAG AA, 4,5:1) est contrôlé. Le choix reste **dans ce navigateur**. « Rétablir » ramène une couleur, ou toute la palette, à la valeur d'origine. **Exporter mes couleurs comme mod** télécharge un `.zip` que vous pouvez installer comme [mod d'interface](web/extending.md#mods-dinterface), pour tous les navigateurs du serveur.

![Réglages › Apparence › Couleurs](../assets/screenshots/web/settings-colors.png)

**Sur téléphone.** Les conversations sont en 16 px, le reste en 14 px environ, jamais sous 13 px, et tout ce qui se touche fait au moins 44 px de haut. La densité (Réglages › Apparence) agit aussi sur le téléphone : 15 px en *compacte*, 17 px en *confortable*.

<details>
<summary>En détail : où sont gardées les couleurs, ce que contient l'export</summary>

- Les teintes voisines (survol, bulle, code, relief des boutons) se déduisent de la palette. Elle est gardée dans `neo.colors`, avec sa feuille de style toute faite `neo.colors.css`, posée avant le premier affichage : pas d'éclair. Rien n'est envoyé au serveur.
- Le `.zip` contient un dossier `<nom>/` avec `plugin.yaml` et `theme.json` (seules les palettes modifiées, jetons autorisés des mods d'interface). Dézippé dans `<données>/plugins/`, ou publié dans un dépôt Git ajouté comme source de la marketplace, il s'active dans Plugins.
- Code : `web/src/lib/colors.ts`, `web/src/components/settings/ColorsPanel.tsx`.

</details>

## Chercher partout (Ctrl K)

Dès deux lettres, la même barre cherche dans vos conversations, vos artefacts, vos tâches et la mémoire de vos agents, puis dans les documents de vos projets (plus lent : il faut les lire). Chaque résultat montre le passage trouvé et ouvre le bon endroit : la conversation à ce passage, le PDF à sa page. Dans les conversations, les accents et les terminaisons courantes du français et de l'anglais sont ignorés : *facturation* trouve aussi *facture*. Les conversations qui répondent le mieux viennent en premier (titre, mots dits à la suite, plusieurs messages), les récentes favorisées ; la liste des conversations peut les trier par date.

Tous les mots doivent y être ; `"une expression"` et `NOT mot` marchent aussi. Elle trouve aussi les pages, les réglages, les projets, les salons et les serveurs MCP. Sur téléphone : **Plus** › **Rechercher**.

![Chercher partout : un mot trouvé dans les conversations et les tâches](../assets/screenshots/web/search-everywhere.png)

Chacun ne trouve que ce qu'il peut ouvrir : en mode entreprise, les conversations et les artefacts des autres n'apparaissent pas.

La recherche de la liste des conversations porte aussi sur les messages : cliquer un résultat ouvre la conversation **sur le passage trouvé**, surligné, avec la barre de recherche pour aller aux suivants. Échap ou ✕ efface la recherche.

## Installation et accès

L'interface est **comprise** dans les archives de release, l'image Docker et le kit Docker Sandboxes : il n'y a rien à faire de plus. Choisir un mode d'installation : [`installation/`](installation/README.md).

Elle manque dans un seul cas : si vous compilez sur le serveur avec `deploy/build-on-vps.sh`. Construisez-la alors sur votre poste (Node 20 ou plus), copiez-la, puis installez-la :

```bash
cd web && npm ci && npm run build                   # sur le poste : produit web/out/
sudo ./install.sh update --web-dir <dossier>        # sur le serveur, avec le dossier copié
```

`neo-server` cherche l'interface dans `$NEO_WEB_DIR` (`/usr/local/share/neo/web` sur un serveur Linux), sinon dans `<dossier de données>/web`. Il ne sert rien tant qu'il n'y trouve pas d'`index.html`. Les fichiers sont lus à chaque requête : remplacer le dossier suffit, sans redémarrage.

**Accès.** `auth.allowed_logins` doit contenir votre login Tailscale (sinon : « Accès refusé »), et `tailscale serve --bg 9119` tourner sur le serveur (jamais `funnel` ; `install.sh` le fait lui-même). Ouvrez alors `https://<nom-du-serveur>.<tailnet>.ts.net/`. Ouvrir `http://127.0.0.1:9119/` directement ne marche pas : sans `tailscale serve`, il n'y a pas d'identité.

**Sécurité.** L'identité vient de `tailscale serve` ou du proxy de votre SSO ; la page l'échange contre un jeton d'accès (`POST /auth/web/session`, 12 h, **gardé en mémoire**, jamais écrit dans le navigateur) ; la route refuse tout ce qu'une page d'un autre site pourrait envoyer ; les fichiers sont servis avec une politique CSP stricte. [Modèle de menace](contributing/security/threat-model-web.md).

## Limites

- Les clés et `config.yaml` restent sur le serveur : l'interface n'affiche jamais une valeur secrète, seulement son nom.
- Les captures et les essais automatiques passent par un faux modèle, sur une machine locale.
