# Architecture

neo est un serveur d'agent IA. Il parle aux modèles, garde les conversations et fait exécuter les actions risquées par des processus séparés. Cette page décrit ses composants, leurs frontières et le trajet d'un message.

## 1. Vue d'ensemble

```text
navigateur, téléphone, éditeur          terminal
        │  WebSocket + REST                │  dans le même processus
        ▼                                  ▼
   neo-server ◄──── même assemblage ────► neo (CLI)
        │
        ├── modèles : OpenRouter, OpenAI, Anthropic, Ollama…
        ├── base : SQLite (défaut) ou PostgreSQL
        │
        ├── /run/neo/tools.sock ──► neo-toolrunner   fichiers, commandes, web     (compte neo-tools)
        └── /run/neo/mcp.sock ────► neo-toolrunner   serveurs MCP stdio           (compte neo-mcp)
```

Le dépôt :

| Dossier | Contenu |
|---|---|
| `crates/` | le code Rust : onze crates (§2) |
| `web/` | l'interface web (Next.js, export statique servi par `neo-server`) |
| `editors/vscode/` | l'extension VS Code |
| `deploy/` | installeurs, services systemd, Kubernetes, Docker Sandboxes |
| `scripts/` | vérifications, releases, captures d'écran, diagnostic |
| `site/` | le site de la documentation, construit à partir de `docs/` |
| `tests/contract/` | échanges enregistrés qui servent de référence au protocole |
| `docs/` | la documentation |

## 2. Les crates

| Crate | Rôle |
|---|---|
| `neo-protocol` | trames JSON-RPC, codes d'erreur, événements |
| `neo-core` | boucle d'agent, traits `Tool` et `Approval`, politique d'approbation, contexte, coûts |
| `neo-tools` | client des démons, et le démon `neo-toolrunner` (confinement des fichiers, cgroups, réseau) |
| `neo-store` | base de données, migrations, lecture de `config.yaml` |
| `neo-extensions` | skills, mémoire, client MCP |
| `neo-plugins` | découverte, analyse et installation des plugins ; n'exécute rien |
| `neo-desktop` | écran, souris et clavier, pour le bureau de l'agent et `neo computer share` |
| `neo-server` | assemble tout : routes REST, WebSocket, tâches planifiées, sous-agents, authentification |
| `neo-cli` | le binaire `neo` ; réutilise l'assemblage du serveur |
| `neo-gate` | la page de connexion de l'installation `docker compose` : clés d'accès, sessions, invitations ; ne dépend d'aucun crate interne |
| `neo-testkit` | faux modèle et vérifications du contrat, pour les tests |

### Règles de dépendances

`crates/testkit/tests/architecture.rs` les vérifie à chaque campagne de tests :

- `neo-protocol` ne dépend d'aucun crate interne ;
- `neo-core` ne dépend que de `neo-protocol` ;
- `neo-extensions` ne dépend que de `neo-core` et `neo-protocol` ;
- `neo-plugins` ne dépend ni de `server`, ni de `cli`, ni de `tools`, ni d'`extensions` ;
- seul `neo-cli` peut dépendre de `neo-server` ; aucun crate ne dépend de `neo-cli` ;
- `neo-testkit` n'est utilisé que pour les tests.

Le graphe permis :

```mermaid
graph TD
    protocol[neo-protocol] --> core[neo-core]
    protocol --> extensions[neo-extensions]
    protocol --> plugins[neo-plugins]
    protocol --> store[neo-store]
    protocol --> tools[neo-tools]

    core --> extensions
    core --> store
    core --> plugins

    extensions --> server[neo-server]
    store --> server
    plugins --> server
    tools --> server

    server --> cli[neo-cli]
```

```bash
cargo test -p neo-testkit workspace_dependency_rules
```

## 3. Le trajet d'un message

```mermaid
sequenceDiagram
    participant Client
    participant Serveur
    participant Modèle
    participant Démon

    Client->>Serveur: prompt.submit
    Serveur->>Modèle: conversation + outils
    Modèle-->>Serveur: appel d'outil
    alt action à risque
        Serveur->>Client: carte d'approbation
        Client-->>Serveur: approval.respond (once, session, always ou deny)
    end
    Serveur->>Démon: exec, une ligne JSON sur le socket
    Démon->>Démon: confinement du chemin, cgroup, réseau
    Démon-->>Serveur: résultat ou erreur
    Serveur->>Modèle: résultat
    Modèle-->>Serveur: réponse
    Serveur-->>Client: message.delta, puis message.complete
```

Le contrat complet : [méthodes et routes](contract/README.md), [formes relevées](contract/tier1.md).

## 4. Frontières de confiance

Le serveur détient les secrets. Les actions pilotées par le modèle tournent ailleurs, sous d'autres comptes.

| Service | Compte | Ce qu'il fait | Secrets |
|---|---|---|---|
| `neo.service` | `neo` | conversations, modèles, approbations | clés des modèles, `.env`, coffre |
| `neo-tools.service` | `neo-tools` | fichiers, `shell_exec`, `execute_code`, web | aucun (environnement en liste blanche) |
| `neo-mcp.service` | `neo-mcp` | serveurs MCP stdio, un cgroup et un domaine Landlock chacun | ceux des serveurs MCP configurés |
| `neo-engine.service` (facultatif) | `neo-engine` | harnais externes (Claude Code, Codex…) | leurs propres identifiants |

Défenses superposées :

- **fichiers** : `openat2` interdit de sortir de l'espace de travail ; `InaccessiblePaths=` cache les données du serveur ;
- **réseau** : `IPAddressDeny=` coupe la boucle locale, les réseaux privés et le tailnet ; `tools.network` restreint encore chaque commande ;
- **ressources** : un cgroup par appel, avec mémoire, processus et durée bornés ;
- **processus** : `ProtectProc=` et `ProcSubset=pid` cachent les autres services ;
- **secrets** : écrits `${NOM}` dans la configuration, résolus par le serveur, masqués dans les réponses.

Menaces, preuves et risques restants : [modèles de menace](security/README.md). Contrôle sur une vraie machine : `sudo scripts/verify-isolation.sh` (33 critères, [mode d'emploi](../administration/verify-isolation.md)).

## 5. Données

Le dossier de données (`$NEO_HOME`, sinon `~/.neo`) contient `config.yaml`, `.env`, la base `neo.db`, `skills/`, `memories/`, `profiles/` et `plugins/`.

- La base est SQLite par défaut. PostgreSQL sert à la [haute disponibilité](../high-availability.md).
- Les migrations sont dans `crates/store/migrations/` ; celles de PostgreSQL dans `postgres/`. Elles s'appliquent au démarrage, dans un seul sens.
- Un réglage fait dans l'interface (skill, serveur MCP, jeu d'outils activé) va dans la table `extension_state`. Il l'emporte sur `config.yaml`.

## 6. Configuration

Un seul fichier, `config.yaml`, lu au démarrage par `crates/store/src/config*.rs`. Une clé inconnue arrête le démarrage. Un profil peut remplacer des clés dans `profiles/<nom>/config.yaml`, sans jamais élargir ses droits.

Le **plancher** est la liste des sections que l'outil `config` de l'agent ne peut pas modifier, même avec un accord : authentification, outils, réseau, approbations, plugins… Une nouvelle clé qui touche à la sécurité doit y entrer.

Référence : [`config.yaml`](../config.md).

## 7. Ce qui est figé à la création d'une session

1. les outils proposés au modèle ;
2. l'index des skills activés ;
3. un instantané de la mémoire ;
4. les outils MCP des serveurs activés ;
5. la politique de droits du profil.

Changer un réglage ne touche donc que les sessions **suivantes**. C'est voulu : le début du prompt reste identique d'un tour à l'autre, ce qui préserve le cache des fournisseurs, et une session ne gagne pas de droits en cours de route.

Tout ce qui change d'un tour à l'autre (souvenirs rappelés, mode plan, annonce d'une limite) va dans `ChatRequest.notes`, écrit après la partie en cache, jamais dans le message système : un caractère modifié au début, et le fournisseur refacture toute la conversation au plein tarif. `crates/core/tests/prompt_cache.rs` rejoue ce cache et échoue si une nouvelle note le casse.

## 8. Mode Code (`crates/server/src/code/`)

Une session de code est liée à un dépôt GitHub ou GitLab, une branche et un environnement. Son dossier est jetable.

Un dépôt s'écrit `propriétaire/nom` (GitHub) ou `gitlab:groupe/…/nom` (GitLab), en base comme à l'écran. `forge.rs` choisit le client d'après ce nom : `github.rs`, `pull.rs` et `issues.rs`, ou `gitlab.rs`. Un accès porte sa forge, et un dépôt de l'autre lui est refusé. Le reste du mode ne connaît que des types communs.

| Étape | Qui la fait |
|---|---|
| **Clone** | Le serveur lance `git` dans un dépôt nu temporaire (le jeton n'est que dans l'environnement de ce `git`), puis envoie le résultat au démon, qui le déballe dans un workspace à part (`c_…`) |
| **Travail** | L'agent commite dans son shell, sans accès à la forge |
| **Push, PR** | Le démon rend un *bundle* ; le serveur le vérifie objet par objet, refuse un commit qui contient un secret de l'environnement, puis pousse. L'outil `code_remote` et les boutons passent par le même chemin |
| **Suivi de la PR** | `watch.rs` : une boucle du serveur lit la PR ou la MR toutes les `code.watch.interval_s` ; ce qui est nouveau devient un tour de l'agent, qui lit le détail avec `code_review`. Le message du tour ne reprend jamais un texte venu de la forge ; ce texte arrive par l'outil, marqué non fiable. Seuls les auteurs qui peuvent écrire dans le dépôt sont lus |
| **Relecture d'une PR** | `review.rs` : le clone prend `refs/pull/N/head` (ou `refs/merge-requests/N/head`). L'agent a `code_review` et `review_comments`, qui n'écrit qu'un brouillon en base (`code_reviews`), et pas `code_remote`. Chaque ligne est vérifiée dans le diff de la forge. L'envoi est un appel de la personne (`code.review.send`) : une *review* sur GitHub, une discussion par commentaire sur GitLab |
| **Fin** | Le workspace est supprimé, sauf s'il reste du travail non poussé et que la personne n'a pas confirmé |

L'environnement (`e_…`) est le seul élément gardé : réseau (il restreint `tools.network`, ne l'élargit jamais), variables, script, dossier des paquets et `HOME`. Ses secrets sont dans le coffre ; ils rejoignent l'environnement des commandes et sont masqués dans les sorties d'outils (valeur, base64, hexadécimal, URL). Le masquage n'est pas une barrière contre une commande qui transforme volontairement la valeur.

## 9. Sous-agents et tâches planifiées

| Sujet | Détail |
|---|---|
| **Délégation** | `delegate_task` : 1 à 5 tâches en parallèle (`delegation.max_children`, 3 par défaut), un seul niveau. Un sous-agent n'a ni `delegate_task`, ni `clarify`, ni `execute_code`, ni la mémoire, ni les outils MCP |
| **Dispersion** (mode Matrix) | `fan_out` (`crates/server/src/fan_out/`) : jusqu'à 6 phases, un agent par élément puis par résultat, 6 à la fois, 60 au plus (`delegation.fan_out`) ; offert seulement si la personne a activé le mode (session ou message) ; seule la synthèse de la dernière phase revient. Sur le serveur, une exécution est écrite au fil de l'eau (`fan_out/saved.rs`, tables `fan_out_runs` et `fan_out_agents`, jusqu'à la remise du rapport) et reprise au démarrage. Nom affiché : `neo_core::fan_out::NAME` et `FAN_NAME` (`web/src/lib/fanOut.ts`), les identifiants restent `fan_out` |
| **Exploration** | `explore` (`crates/server/src/subagents/explore.rs`) : un sous-agent en lecture seule répond dans le même tour ; seule sa réponse entre dans la conversation, ses tokens y comptent. Permis en mode plan |
| **Agents personnalisés** | `<dossier de données>/agents/*.md` : rôle, outils, modèle ; nommés par `delegate_task {agent}` (voir [`cli.md`](../cli/customize.md#agents-personnalisés)) |
| **Approbations** | la carte d'un sous-agent s'affiche dans la session parente |
| **Tâches planifiées** | chaque exécution est une session `source: "cron"`. Une carte en attente libère le créneau, puis expire (30 minutes par défaut) |

## 10. Mémoire vive

Plafonds des services sur un serveur Linux : 350 Mo pour le serveur, 400 Mo pour les outils, 288 Mo pour MCP. Leur somme dépasse 1 Go : sur une petite machine, préférez les serveurs MCP en HTTP, ou `mcp.max_live: 1`.

Tests de charge : `crates/server/tests/soak_tools.rs` (Linux, conteneur privilégié).

## 11. Tests

| Quoi | Commande |
|---|---|
| tout ce que vérifie la CI | `scripts/ci-local.sh` |
| règles de dépendances | `cargo test -p neo-testkit workspace_dependency_rules` |
| démon et confinement, sous Linux | `scripts/linux-test.sh --privileged` |
| isolation sur un vrai serveur | `sudo scripts/verify-isolation.sh` |

Détail : [vérifications et releases](ci-cd.md).

## 12. Pour aller plus loin

- [Décisions d'architecture](adr/README.md)
- [Installation](../installation/README.md) et [administration](../administration/README.md)
- [Notes de conception](notes/README.md) : espaces de travail, skills créés par l'agent, approbations…
