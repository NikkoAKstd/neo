# Éditeur d'agent (no-code / low-code)

[Toutes les pages sur l'interface](../web.md).

Le bouton **Éditeur** d'un agent (Réglages › Agents) ouvre un **canevas de nœuds** (`/agents/?name=<agent>`) : l'agent est au centre, ses réglages à gauche et ses **sous-agents** à droite. Un clic sur un nœud ouvre son formulaire. Les boîtes se **déplacent** (glisser, ou Alt + flèches) ; le navigateur retient la disposition, et « Réinitialiser la disposition » la remet à zéro. Sur téléphone, le canevas devient une liste de sections.

![Éditeur d'agent : canevas](../../assets/screenshots/web/agent-builder.png)

- **Identité** : description et personnalité (`SOUL.md`). **Modèle** : le modèle par défaut de l'agent.
- **Droits** : mode d'approbation, réseau, installation de paquets, dossiers de l'hôte, modèles permis ([détail ci-dessous](#élargir-les-droits-dun-agent)).
- **Outils** : les groupes d'outils proposés à l'agent (`web`, `terminal`, `file`, `code_execution`, `skills`, `memory`, `clarify`, `delegation`), écrits dans `tools.toolsets` de sa `config.yaml`. Cela ne fait que **retirer** des outils et ne touche que les nouvelles conversations.
- **Skills** : activer ou désactiver chacun pour cet agent.
- **Serveurs MCP** : ceux du global, ou un choix parmi eux (`mcp_servers` de sa `config.yaml`). Leur programme et leurs clés restent une déclaration d'administrateur. L'agent peut restreindre la liste d'outils MCP qu'on lui laisse (`tools.mcp_tools`), jamais l'élargir.
- **Mémoire** : remplissage de `MEMORY.md` et `USER.md`, mémoire propre ou partagée (`memory.per_profile`), lien vers la page Mémoire.
- **Outils personnalisés** : des appels à une API web, sans code ([détail ci-dessous](#outils-personnalisés-dun-agent)).
- **Sous-agents** : un formulaire par spécialiste (quand l'utiliser, outils, modèle, tours d'outils, rôle) écrit `<agent>/agents/<nom>.md`, au [format des agents personnalisés](../cli/customize.md#agents-personnalisés) ; `delegate_task {agent}` les voit tout de suite.
- **Test** : une vraie conversation avec l'agent **tel qu'il est enregistré**. Elle agit pour de bon et reste dans l'historique ; « Nouveau test » repart d'une conversation vide.
- **Source** : les mêmes fichiers tels quels (`SOUL.md`, droits en YAML, sous-agents en Markdown) ; « Valider et comparer » contrôle le texte côté serveur et montre les différences avant « Enregistrer ». *Aperçu en couleurs*, sous le texte, montre le fichier avec les couleurs de son format.
- **Secrets** : une personnalité ou un sous-agent qui contient ce qui ressemble à un secret (clé, jeton) n'est pas enregistré ; le message donne la ligne, jamais la valeur. Il en va de même quand un agent écrit la personnalité d'un autre.

Si quelqu'un d'autre a enregistré le même fichier de la vue Source depuis que vous l'avez ouvert, **Enregistrer** est refusé et la différence entre son texte et le vôtre est montrée ; enregistrer de nouveau remplace le sien. Les formulaires du canevas sont refusés de même : rechargez la page pour voir l'autre version.

![Éditeur d'agent : panneau de test](../../assets/screenshots/web/agent-builder-test.png)

![Éditeur d'agent : vue source](../../assets/screenshots/web/agent-builder-source.png)

## Élargir les droits d'un agent

Les droits de l'agent remplacent ceux du global dans les deux sens, dans les bornes que seul l'administrateur fixe : un dossier n'est jamais en écriture là où le global est en lecture, le plafond réseau du démon et le plancher de sécurité restent. L'enregistrement montre d'abord les différences.

![Éditeur d'agent : droits et élargissement](../../assets/screenshots/web/agent-builder-rights.png)

**Élargir** (moins de cartes, plus de réseau, des paquets, un dossier de plus ou passé en écriture, des entrées `allow` ou moins de `deny`) est signalé en toutes lettres et exige une case de confirmation (`confirm_widen` côté API, sinon 400). L'écriture est consignée au journal d'audit sous `agent.rights.widen`, avec la liste de ce qui s'élargit.

## Outils personnalisés d'un agent

Un formulaire décrit l'appel (`http_tools` de la `config.yaml` de l'agent) : l'adresse (https, hôte écrit en toutes lettres, `{{paramètre}}` seulement après l'hôte), la méthode (GET, POST, DELETE), des en-têtes fixes et un corps JSON modèle. Les secrets s'écrivent `${NOM}` : la valeur reste dans le `.env` du serveur.

![Éditeur d'agent : outil personnalisé](../../assets/screenshots/web/agent-builder-http.png)

- Le modèle ne fournit que le nom de l'outil et les valeurs des paramètres, par l'outil `http_call`, offert seulement aux agents qui déclarent au moins un outil.
- **Chaque appel demande une approbation**, respecte la politique réseau de la session et refuse les adresses privées et les redirections. La réponse est marquée non fiable.

## Des cas de test gardés avec l'agent

Dans la vue **Source**, `tests.yaml` contient les cas de test de l'agent, au format de [`neo eval`](../cli/eval.md). Tant qu'il est vide, **Commencer avec trois exemples** le remplit de cas à adapter. Il est enregistré avec l'agent et part avec son export. On le lance avec `neo eval <dossier de l'agent>/tests.yaml` ; le fichier nomme l'agent avec `profile:`.

## Exporter un agent

**Exporter**, en haut de l'éditeur, télécharge `<nom>.neo-agent.tar` : des fichiers texte lisibles avec la personnalité, la description, les sous-agents, les skills, l'avatar et, sauf pour l'agent `default` (dont la configuration est celle du serveur), son modèle, ses droits, ses serveurs MCP et ses outils HTTP. Jamais sa mémoire, ses conversations ni un `.env`. Un texte qui ressemble à un secret arrête l'export et nomme le fichier et la ligne. Deux exports d'un agent inchangé sont identiques : Git montre les vraies différences. Réservé aux administrateurs (`GET /api/profiles/{nom}/export`). **Examiner un fichier…**, à côté d'*Exporter* (`POST /api/agent-import/preview`), lit une telle archive et montre si l'agent existe ici, quels fichiers sont nouveaux, différents (avec les lignes qui changent) ou présents seulement ici, ce qu'il lui faut, et lesquels de ses modèles et dossiers manquent sur ce serveur. L'examen n'écrit rien ; une archive qui contient ce qu'un export n'aurait pas écrit est refusée. Quand l'agent n'existe pas ici, **Créer cet agent** (`POST /api/agent-import`) l'écrit avec sa personnalité, sa description, ses cas de test et ses sous-agents ; les droits, les skills et les images sont laissés. Quand il existe, **Mettre à jour cet agent** écrit ces mêmes fichiers par-dessus les siens, après avoir dit lesquels ; l'agent `default` n'est jamais mis à jour. Son `neo-agent.json` liste ce qu'il faut à un autre serveur pour qu'il fonctionne : les modèles, serveurs MCP, noms de secrets (jamais une valeur) et dossiers de l'hôte que ses fichiers YAML nomment.

Après `neo import-agent`, les modèles et les dossiers que l'agent nomme et que ce serveur n'a pas sont listés : il est installé tout de même.

**Dans une chaîne d'intégration.** `neo check-agent <dossier>` vérifie un agent gardé en dossier (un export décompressé, par exemple dans un dépôt Git) sans aucun serveur : uniquement les fichiers d'un agent, aucun texte qui ressemble à un secret, du YAML lisible, un format que cette version connaît. La commande liste ce dont l'agent a besoin, et sort avec 1 quand elle refuse le dossier. Les fichiers cachés sont ignorés.

## Qui peut modifier un agent

Réservé aux administrateurs ; chaque écriture est consignée au journal d'audit (`agent.policy.update`, `agent.subagent.save`, `agent.subagent.delete`, `agent.meta.update`, `agent.http_tools.update`, `agent.http_call` à chaque appel). API : `GET|PUT /api/profiles/{nom}/builder`, `PUT /api/profiles/{nom}/policy`, `PUT …/skills`, `PUT …/mcp`, `PUT …/http-tools`, `POST …/builder/validate`, `PUT|DELETE …/subagents/{agent}`.
