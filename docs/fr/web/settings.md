# Réglages, mémoire et fichiers

Les écrans de *Réglages*, puis les pages Mémoire et Fichiers. Les serveurs MCP ont [leur page](mcp.md). [Toutes les pages sur l'interface](../web.md).

## Modèles

![Réglages : modèles](../../assets/screenshots/web/settings.png)

**Fournisseurs.** Les services qui hébergent les modèles, avec *Tester* et *Retirer* ; un seul est celui **par défaut** (redémarrage requis ; pour le retirer, choisissez d'abord un autre).

**Ajouter un fournisseur** part d'une liste (OpenRouter, OpenAI, Anthropic, DeepSeek, Moonshot, Mistral, Groq, Together, xAI, Ollama, LM Studio) qui remplit type d'API, adresse et variable de clé ; « Autre » laisse tout régler. Les secrets vont dans `.env` ; « Tester la connexion » lit la liste des modèles. Providers et modèles ajoutés ou retirés dans l'app sont **actifs tout de suite**, sans redémarrage.

![Réglages : ajouter un fournisseur](../../assets/screenshots/web/settings-provider.png)

<details>
<summary>En détail : types d'API, authentifications, plusieurs clés</summary>

- **Type d'API** : compatible OpenAI, Responses, Anthropic, Claude sur Vertex. **Authentification** : clé d'API, OAuth (client credentials, compte de service Google, métadonnées GKE, jeton de fichier, échange de jeton) ou aucune, avec des en-têtes et paramètres fixes pour une passerelle.
- Un tour en cours garde l'ancien routeur. Après une édition de `config.yaml` à la main : « Recharger config.yaml », ou `POST /api/server/reload-models`.
- Un ancien `llm:` est converti au démarrage en un fournisseur nommé d'après son adresse ([`default_provider`](../config/providers.md#default_provider--le-provider-par-défaut)).
- Plusieurs clés d'API par fournisseur : `api_key_envs` ([config.md](../config/providers.md#providers--providers-de-modèles)) ; une clé refusée (429/402/401) est mise de côté et la suivante prend le relais.

</details>

**Modèles déclarés**, regroupés par usage (texte, vision, images, vidéos, audio…). **Modifier** : nom affiché, fenêtre de contexte, sortie maximale, prix et capacités ; l'alias, que les routages, profils et sessions nomment, ne change pas (`POST /api/model/update`, écrit `config.yaml` après sauvegarde `.bak`). **Utiliser** en fait le modèle des nouvelles conversations (`default_model`). Le modèle principal tiré de `llm:` (alias `default`) s'affiche sous son identifiant.

![Réglages : modifier un modèle déclaré](../../assets/screenshots/web/settings-model-edit.png)

**Classement par capacité.** Les listes de modèles mettent en haut les plus capables, d'après l'indice d'intelligence d'[Artificial Analysis](https://artificialanalysis.ai). Collez ici sa clé d'API gratuite (rangée dans le coffre du serveur, essayée tout de suite, jamais réaffichée ; « Effacer la clé » la retire) et choisissez la fréquence de lecture. Sans clé, une table intégrée la remplace ; un modèle non classé passe en dernier. Chaque modèle classé porte une pastille « capacité N ». Détails : [`model_ranking`](../config/models.md#model_ranking--classement-des-modèles-par-capacité).

![Réglages : classement par capacité](../../assets/screenshots/web/settings-ranking.png)

**Un modèle par usage** (administrateur, redémarrage requis) : le modèle déclaré de chaque usage de `routing` (workers Kanban, triage, cron, sous-agents, titres, compression, plan, vision, voix…), par famille : Texte, Vision, Génération d'images, Génération de vidéos, Audio. Les modèles « Adaptés à cet usage » sont proposés d'abord ; « (aucun) » retire la clé. Un worker Kanban qui échoue en 403 se règle ici (`kanban`).

![Réglages : routage par usage](../../assets/screenshots/web/settings-routing.png)

![Réglages : routage par usage, catalogue OpenRouter](../../assets/screenshots/web/settings-routing-catalog.png)

![Réglages sur téléphone : routage par usage](../../assets/screenshots/web/settings-routing-mobile.png)

<details>
<summary>En détail : « Choisir dans le catalogue… »</summary>

- Sous « Avancé », pour les usages qui ne demandent pas un modèle de chat : génération d'images `image`, de vidéos `video`, dictée `voice`, synthèse vocale `speech`. Tous les providers qui publient une liste sont interrogés (`output=image`, `output=video`, `output=transcription`, `output=speech`).
- Un provider qui n'annonce pas de modalités (OpenAI, Groq…) est jugé sur le nom du modèle (`whisper`, `tts`, `dall-e`, `flux`…), jamais pour les modèles de décision.
- Le choix déclare le modèle puis l'écrit dans `routing.<usage>` ; le redémarrage reste nécessaire.
- Embeddings et reranking n'ont aucun réglage ici.

</details>

**Génération de vidéos.** `routing.video` nomme un alias dont le provider (`openai-compatible`, avec sa clé) sert l'API asynchrone `/videos` (style OpenAI Sora). Sans ce réglage, l'outil `video_generate` n'est pas proposé (jamais par `routing.default`).

- Chaque vidéo demande un accord (« une fois » ou « session », jamais « toujours » : c'est un coût), dans les bornes de `media.video.*` (taille, durée, vidéos par session et par heure, délai total).
- Elle est écrite dans `videos/` de l'espace de travail (mp4, mov ou webm, d'après ses octets) et pèse 10 Mio au plus.

**Routage automatique par difficulté.** Il a son propre formulaire, dans l'ordre où on le remplit, enregistré d'un bloc : un modèle de décision, un modèle par palier, l'effort. Voir [`routing.auto`](../config/routing.md#routingauto--routage-automatique-par-difficulté).

![Réglages : routage automatique](../../assets/screenshots/web/settings-routing-auto.png)

![Réglages : secours et routage automatique](../../assets/screenshots/web/settings-models-routing.png)

Le champ « Modèle de décision » liste les modèles de décision des providers déclarés (Jev de TypeSafe et les autres chez OpenRouter, le seul à les publier). La liste de chat d'OpenRouter ne les montre pas : le serveur la lit avec `output_modalities=all` et filtre (`GET /api/model/catalog?provider=<slug>&output=decisions`). En choisir un déclare son identifiant exact dans `models`, ou reprend l'alias déjà déclaré.

## Configuration

Tous les réglages de `config.yaml`, en treize thèmes (administrateurs seulement) : accès et sécurité, modèles et routage, budgets, outils, web et médias, mémoire, skills, MCP, plugins, automatisation, hooks, organisation, serveur. Chacun a un **libellé en clair**, une aide et un champ du bon type ; la clé YAML est en infobulle. La recherche porte sur le libellé, l'aide et la clé ; des filtres isolent les réglages **personnalisés**, **en attente** et **immédiats**.

- Tant qu'une fonction est désactivée, seul son interrupteur est affiché : Slack, Teams, mode Code, extraction web, navigateur de l'agent, bureau isolé, fan-out, workflows, SCIM et métriques. Ses réglages gardent leur valeur et reviennent quand on l'active.
- Un réglage est validé par le serveur avant d'être écrit, un à la fois, et peut revenir à son défaut.
- Un réglage écrit mais pas encore appliqué porte la pastille « redémarrage en attente » avec la valeur en cours, et un bandeau propose de redémarrer. Le serveur compare le fichier à ce qu'il a chargé (`running` et `pending` dans `GET /api/server-config`) : l'état survit à un rechargement de la page.
- Chaque thème montre d'abord ses **réglages courants** ; le reste est derrière **Avancé (n)**. Les onglets **Modèles** (classement, fiches des modèles, routage, voix, secours) et **Système** (automatisations, reprise d'un agent, jeux d'outils, serveur et maintenance) font de même avec des cartes entières. Un réglage personnalisé ou en attente reste toujours visible.
- Les rôles `auth.readers` (lecture seule) et `auth.operators` (sans configuration, secrets, providers, MCP, plugins ni redémarrage) s'y règlent.
- Les clés d'API et secrets s'écrivent dans le coffre chiffré et ne sont jamais relus.

![Réglages : éditeur de configuration](../../assets/screenshots/web/settings-config.png)

![Réglages : réglage en attente de redémarrage](../../assets/screenshots/web/settings-config-pending.png)

![Réglages : recherche dans la configuration](../../assets/screenshots/web/settings-config-search.png)

![Réglages : clés d'API et secrets](../../assets/screenshots/web/settings-secrets.png)

Les champs suivent la valeur : interrupteur, nombre avec son unité (« = 25 Mo », « = 30 min », « Illimité » à 0), menu, listes en pastilles, cases à cocher, JSON pour les tables et les règles. Côté code, la liste des réglages courants est `STANDARD` dans `web/src/lib/configMeta.ts` : un réglage qui n'y figure pas, ou qui n'a pas de fiche, est avancé.

## Skills

Propositions du curateur (approuver, refuser, restaurer, avec le diff), mises à jour du hub (chercher, tout mettre à jour), analyse de sécurité d'un skill avant de l'installer, sources du hub : [skills, mémoire et serveurs MCP](../skills.md). Un skill écrit par l'agent et [retenu pour revue](../skills.md#la-vie-dun-skill-de-lagent) y porte une étiquette. Les réglages (hub, création par l'agent, curateur) sont au bas de l'onglet.

![Réglages : propositions du curateur et mises à jour du hub](../../assets/screenshots/web/settings-skills-proposals.png)

![Réglages sur téléphone : skills](../../assets/screenshots/web/settings-skills-mobile.png)

![Réglages : skills](../../assets/screenshots/web/settings-skills-config.png)

**Commandes personnalisées (Réglages → Skills).** Une consigne répétée devient `/nom` : un nom, une description, les arguments attendus et le texte. Format, arguments et commandes d'un projet : [`cli.md`](../cli/customize.md#commandes-personnalisées). Tout le monde peut les appeler, les administrateurs les écrivent.

![Réglages : une commande personnalisée](../../assets/screenshots/web/settings-commands.png)

## Plugins

Un plugin installé depuis la [marketplace](extending.md#marketplace-de-plugins) arrive toujours désactivé ; activez-le dans la liste. *Supprimer définitivement* efface son dossier, ses enregistrements et ses mentions dans `config.yaml`, même quand « Désinstaller » le refuse (plugin posé à la main, enregistrement orphelin). Les réglages des plugins (activation, installation) sont au bas de l'onglet.

![Réglages : plugins et marketplace](../../assets/screenshots/web/settings-plugins.png)

![Réglages : plugins](../../assets/screenshots/web/settings-plugins-config.png)

![Plugins installés sur téléphone](../../assets/screenshots/web/settings-plugins-installed-mobile.png)

Route : `DELETE /api/dashboard/agent-plugins/{nom}?force=true`. Un lien symbolique n'est jamais suivi et rien hors du dossier des plugins n'est touché.

## Agents

![Réglages : agents](../../assets/screenshots/web/settings-agents.png)

![Réglages : le personnage en pixel art d'un agent](../../assets/screenshots/web/settings-agent-avatar.png)

## Intégrations

D'où l'on parle à ses agents en dehors de neo.

- **Slack et Teams** : un administrateur relie neo, puis chacun lie son compte. [Slack et Teams](../chat.md).
- **Clés d'API** : pour qu'un autre programme appelle vos agents. [L'API compatible OpenAI](../api.md).

## Système

Administrateurs seulement : les onglets *Configuration* et *Système* sont masqués pour un opérateur ou un lecteur, et le serveur refuse de toute façon.

- **Mises à jour** : version courante, dernière release, vérification et installation (`POST /api/update/install`). Le bloc [`update`](../config/operations.md#update--mises-à-jour) règle la vérification hebdomadaire et l'installation automatique, seulement quand le serveur est inactif.
- **Docteur** : contrôles du serveur vivant (`GET /api/doctor`), correctifs d'un clic dans une liste fermée (`create_skills_dir`, `rebuild_fts`, `reload_models`), **Vérifier les modèles** (`GET /api/doctor?models=1` : chaque fournisseur propose-t-il encore les modèles déclarés ?) et **Essayer mes comptes**, qui se sert de chaque accès une fois ([détail](../cli/commands.md#essayer-ses-comptes--neo-doctor---live) ; `GET /api/doctor/live`, `POST /api/doctor/live {id}`).
- **Studio** : installe draw.io, Mermaid, Excalidraw et ffmpeg.
- **Sauvegarde** : configuration, agents et skills vers un dépôt Git privé, et leur restauration, non destructive. Jamais de secrets ni de conversations. [`backup`](../config/operations.md#backup--sauvegarde-vers-un-dépôt-git-privé).
- **Automatisations** : « quand cet événement arrive, lance cette tâche planifiée » (relues au redémarrage). [`automations`](../config/automation.md#automations--sur-événement-faire-sans-modèle).
- **Harnais externes** : la connexion de Claude Code, Codex, Kimi, Copilot et OpenCode à leur compte.
- **Reprendre un autre agent** : le zip de son dossier (`SOUL.md`, `memories/`, `skills/`), avec un aperçu d'abord. Ce qui existe déjà est gardé, un fichier qui ressemble à un secret est retenu.
- **Projets de départ** : « Système » (le dossier de l'appli, pour que l'agent entretienne sa config et ses skills), « Veille », « Maison », « Travail » ; créés une seule fois.
- **Serveur et maintenance**, au bas de l'onglet : adresse d'écoute, mises à jour, sauvegarde distante, télémétrie, métriques et registres.

![Réglages : système et redémarrage du serveur](../../assets/screenshots/web/settings-system.png)

![Réglages : serveur et maintenance](../../assets/screenshots/web/settings-system-server.png)

![Réglages : Docteur, essai réel des comptes](../../assets/screenshots/web/settings-doctor-live.png)

![Réglages : Studio, installation de draw.io](../../assets/screenshots/web/settings-studio.png)

![Réglages : connexion d'un harnais à son compte](../../assets/screenshots/web/settings-harness-account.png)

![Réglages : automatisations, reprise d'un autre agent et projets de départ](../../assets/screenshots/web/settings-import.png)

**Redémarrer le serveur.** `config.yaml` est lu au démarrage : un réglage « redémarrage requis » ou un hook de mod ne s'appliquent qu'ensuite. Le bouton arrête proprement le serveur (`POST /api/server/restart`) : les tours en cours sont interrompus, leurs réponses partielles gardées. Il sort avec le code **75**, l'unité `neo.service` (`Restart=on-failure`) le relance, et la page se recharge dès qu'il répond. Sans superviseur, il reste arrêté (la page le dit après 90 s).

**Connecter un harnais.** **Se connecter** ouvre l'adresse que donne la CLI :

| Harnais | Connexion | État de la session |
|---|---|---|
| Claude Code | on colle le code affiché ; aussi **Connexion SSO** et **Console** (facturation API) | `claude auth status` |
| Codex | code d'appareil (`codex login --device-auth`) | `codex login status` |
| Kimi, GitHub Copilot | code d'appareil (`kimi login`, `copilot login`) | inconnu |
| OpenCode | pas de commande : `/connect` sur l'hôte | inconnu |

Le jeton reste dans le dossier de la CLI sur le serveur (`~/.claude`…). Pour un serveur sans navigateur, lancez `claude setup-token` sur un poste et collez ici le jeton longue durée : il va dans le coffre chiffré et n'est jamais relu. Les connexions réelles de Codex, Kimi et Copilot n'ont pas été essayées par le projet.

<details>
<summary>En détail : installation des éditeurs, jeton des harnais, import</summary>

- **Studio** : draw.io vient de la release de jgraph sur `github.com` (environ 50 Mo, SHA-256 épinglé), Mermaid et Excalidraw des paquets npm officiels (environ 5 et 12 Mo, SHA-512 épinglés ; Excalidraw avec React). `POST /api/studio/{drawio,mermaid,excalidraw}/install` vérifie les empreintes, extrait sous `<dossier de données>/studio/<éditeur>/`, puis le serveur sert l'éditeur sous `/studio/<éditeur>/` (sans jeton : iframe isolée, aucune requête sortante, CSP stricte propre à chacun). `GET /api/studio` donne l'état de chacun.
- **Studio hors ligne**, mêmes empreintes exigées : `neo studio install drawio --from draw.war`, ou `neo studio install mermaid|excalidraw --from <dossier de .tgz npm>`.
- **Jeton de Claude Code** : gardé sous `ENGINE_TOKEN_<FOURNISSEUR>`, transmis au processus en `CLAUDE_CODE_OAUTH_TOKEN` (sauf si `env` du fournisseur le fixe déjà). Routes : `/api/engine/auth|login|login/code|login/cancel|logout|token`.
- **Import** : `POST /api/import/preview`, puis `/api/import/apply` ; les chemins douteux (`..`, absolus) sont ignorés. Les conversations passent par `POST /api/sessions/import`. Projets de départ : `POST /api/projects/starters`.

</details>

## Organisation

Administrateurs seulement, dans les deux modes de déploiement. Quatre écrans, qui présentent les mêmes réglages que l'éditeur général (même validation, même fichier). Détails : [mode entreprise](../enterprise.md).

- **Vue d'ensemble** : le mode (`personal` ou `enterprise`), les garde-fous actifs et les **utilisateurs** connus (rôle, groupes de l'IdP, sessions, jetons sur 30 jours), avec Désactiver, Exporter (leurs données, en JSON) et Effacer.
- **Identité et SSO** : la connexion, les rôles, les groupes, SCIM, le cloisonnement des sessions, la limite de requêtes.
- **Plafonds et budgets** : les limites de jetons et de dollars, par tour, par jour, par utilisateur.
- **Audit et conservation** : la durée de conservation, la sauvegarde distante, le **journal d'audit** (filtre par login, « Vérifier la chaîne », export JSONL) et les **copies de la base** (« Copier la base maintenant »).

![Réglages : organisation, vue d'ensemble](../../assets/screenshots/web/settings-organization.png)

![Réglages : identité et SSO](../../assets/screenshots/web/settings-org-identity.png)

![Réglages : plafonds et budgets](../../assets/screenshots/web/settings-org-budgets.png)

![Réglages : audit et conservation, journal chaîné et copies de la base](../../assets/screenshots/web/settings-org-audit.png)

## Mémoire

![Mémoire : MEMORY.md, USER.md, âme d'un agent, et la consolidation proposée par la revue périodique](../../assets/screenshots/web/memory.png)

Avec `memory.consolidation.enabled`, la page Mémoire affiche la **consolidation proposée** par la revue périodique (entrées retirées barrées, entrées ajoutées en vert) : *Appliquer* (après sauvegarde de l'ancien texte) ou *Écarter*. Le bouton *Proposer une consolidation* lance une revue tout de suite.

## Fichiers

![Fichiers : panneau Git](../../assets/screenshots/web/files-git.png)

![Fichiers sur téléphone : panneau Git](../../assets/screenshots/web/files-git-mobile.png)

La page montre les dossiers de l'hôte (`tools.roots`), et le volet *Espace de travail* d'une conversation ses propres fichiers.

- **Créer** un dossier ou un fichier (vide, ouvert dans l'éditeur) ; **envoyer** des fichiers (10 Mio au plus chacun ; remplacer un fichier du même nom demande confirmation) ; **renommer** (sans jamais remplacer une entrée existante) ; **télécharger** (aussi en lecture seule).
- **Supprimer** demande confirmation, deux fois pour un dossier non vide. C'est définitif : pas de corbeille. Les liens sont retirés sans suivre leur cible.
- **Lire** : un Markdown s'affiche mis en forme (**Source** pour le texte brut), une image ou une vidéo s'affiche, un PDF ou un document bureautique montre son texte extrait, en lecture seule. Un fichier trop long n'est montré qu'au début, en lecture seule.
- **Git** : changement de branche, diff depuis la branche de base, annulation d'un fichier, worktrees liés.

Refusés : la racine d'un espace, un fichier sensible d'une racine de l'hôte, une racine en lecture seule. L'agent ne dispose pas de ces opérations, réservées au serveur.

<details>
<summary>API et ordres du démon</summary>

- `POST /api/fs/{mkdir,rename,delete,upload}` (refusées aux lecteurs) et `GET /api/fs/download`. La route `rename` sait aussi déplacer dans la même racine ; l'interface ne le propose pas.
- Ordres du démon : `workspace_mkdir`, `workspace_rename`, `workspace_delete`, `write_bytes`.
- Le serveur retire les numéros de ligne que l'outil `read_file` ajoute (`   12|texte`) avant de renvoyer l'aperçu.

</details>
