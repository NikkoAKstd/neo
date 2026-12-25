# Donner accès à neo à un autre agent

Claude Code, Cursor, VS Code, Codex : quand vous travaillez avec un autre agent, il ne sait rien de ce que vous avez dit à neo. `neo mcp serve` le lui laisse **lire**, par le [Model Context Protocol](https://modelcontextprotocol.io) : « retrouve ce qu'on avait décidé dans neo sur la migration », « cherche le préavis dans mes documents du projet Maison ».

![CLI : neo mcp serve --help](../assets/screenshots/cli/mcp-serve.png)

Avec `--write`, il peut aussi y **ajouter** une tâche, un commentaire ou un souvenir, et [vous demande votre accord à chaque fois](#le-laisser-ajouter-des-tâches-et-des-souvenirs).

## Le brancher

Pas de service à démarrer : l'agent lance lui-même la commande, et l'arrête avec lui.

**Claude Code**

```bash
claude mcp add --scope user neo -- neo mcp serve
```

**Codex**

```bash
codex mcp add neo -- neo mcp serve
```

**Cursor** (`~/.cursor/mcp.json`)

```json
{ "mcpServers": { "neo": { "command": "neo", "args": ["mcp", "serve"] } } }
```

**VS Code** (`.vscode/mcp.json`)

```json
{ "servers": { "neo": { "type": "stdio", "command": "neo", "args": ["mcp", "serve"] } } }
```

Si l'agent ne trouve pas `neo`, donnez son chemin complet (`command -v neo`).

### Votre neo tourne sur un serveur

Ajoutez son adresse : la commande tourne sur votre poste et lit le neo de là-bas, avec **votre** compte.

```bash
claude mcp add --scope user neo -- neo mcp serve --server https://neo.<tailnet>.ts.net
```

- **Tailscale** : rien d'autre à faire, comme pour [`neo --server`](cli.md#serveur-distant--neo---server).
- **SSO de l'entreprise** : connectez-vous d'abord une fois dans un terminal (`neo --server <adresse>`), puis de nouveau toutes les 12 heures. L'administrateur doit avoir [ouvert ces routes](installation/kubernetes-sso.md#ouvrir-des-routes-au-delà-de-la-page-de-connexion).

## Ce que l'agent peut lire

| Groupe | Outils |
|---|---|
| `conversations` | `search_conversations`, `list_conversations`, `read_conversation` |
| `memory` | `read_memory` : `MEMORY.md` et `USER.md` |
| `documents` | `list_projects`, `search_documents` : les [passages des documents](documents.md) d'un projet, avec le fichier et la page |
| `tasks` | `list_tasks`, `read_task` : le tableau de tâches |

**Rien ne s'écrit** tant que vous n'ajoutez pas `--write` : aucun de ces outils ne modifie neo, n'envoie de message ni n'appelle un modèle.

## Le laisser ajouter des tâches et des souvenirs

« Ajoute à neo la tâche de relancer le plombier », « retiens dans neo que je déploie le vendredi » : ajoutez `--write` à la commande.

```bash
claude mcp add --scope user neo -- neo mcp serve --write
```

| Groupe | Outils en plus |
|---|---|
| `memory` | `remember` : une ligne de plus dans `MEMORY.md` ou `USER.md` |
| `tasks` | `add_task` : une tâche, qui attend dans « À faire » sauf si vous demandez qu'un agent la prenne ; `comment_task` : un commentaire sur une tâche |

**Vous validez chaque ajout.** L'agent ne peut pas répondre à votre place : son programme (Claude Code, Cursor…) vous montre le texte entier, et rien n'est écrit sans votre « accepter ». Un refus, une question fermée ou cinq minutes sans réponse, et rien n'est écrit.

- Le programme doit savoir poser une question au nom d'un serveur MCP (l'*élicitation* du protocole). S'il ne sait pas, l'outil le dit à l'agent et n'écrit rien.
- Lisez avant d'accepter, surtout un souvenir : chaque nouvelle conversation de neo commence avec lui.
- Rien ne se modifie ni ne s'efface par là : ces outils ajoutent, le reste se fait dans neo.
- Sans `--server`, une tâche à prendre tout de suite attend que le serveur de neo tourne.

## Limiter

| Option | Effet |
|---|---|
| `--write` | ajoute les outils qui écrivent, pour les groupes offerts |
| `--only documents,tasks` | n'offre que ces groupes ; les autres outils n'existent pas pour l'agent |
| `-p travail` | les conversations, la mémoire et les projets de ce profil. Par défaut : le profil `default`, jamais les autres. Le tableau de tâches est commun à tous les profils |

**Ce que l'agent lit part chez le fournisseur de son modèle.** C'est la différence avec neo, où vous avez choisi le vôtre. Si votre mémoire ou vos conversations ne doivent pas y aller, limitez avec `--only`, ou rangez-les dans un profil à part. Les clés et mots de passe que neo reconnaît sont masqués ; ne comptez pas dessus pour le reste.

## Limites

- La recherche dans les documents demande le démon d'outils (`tools.enabled`) et un projet qui a un espace partagé ou un dossier ouvert à neo ([documents](documents.md)). Sans lui, l'outil le dit.
- Une réponse fait 40 000 caractères au plus, un message 6 000. `read_conversation` rend les derniers messages et dit comment lire les précédents.
- Un texte à ajouter fait 2 000 caractères au plus : vous devez pouvoir le lire en entier avant d'accepter.
- `neo mcp serve` parle par l'entrée et la sortie standard, pas en HTTP.

Ce qui protège vos données, et ce qui reste à votre charge : [modèle de menace](contributing/security/threat-model-mcp-server.md).
