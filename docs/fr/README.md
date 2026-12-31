# Documentation de neo

neo est un agent IA que vous hébergez vous-même. Première visite ? Commencez par [choisir un mode d'installation](installation/README.md).

## Utiliser neo

### Installer

| Page | Pour |
|---|---|
| [Choisir son mode](installation/README.md) | comparer et décider |
| [Serveur Linux](installation/vps-linux.md) | votre agent partout, par Tailscale |
| [docker compose](installation/docker-compose.md) | un serveur et un nom de domaine, connexion par clé d'accès |
| [Kubernetes + Tailscale](installation/kubernetes-tailscale.md) | un cluster, une équipe sur Tailscale |
| [Kubernetes + SSO](installation/kubernetes-sso.md) | un cluster, l'annuaire de l'entreprise |
| [Docker Sandboxes](installation/docker-sandboxes.md) | tout sur votre poste, outils isolés compris |
| [Poste local](installation/local.md) | le terminal et l'éditeur, sans serveur |

Pour aller plus loin sur Kubernetes : [au quotidien, LiteLLM, haute disponibilité](installation/kubernetes-options.md), [activer les outils](installation/kubernetes-tools.md), [les commandes dans d'autres pods](installation/kubernetes-tools-pods.md), [serveurs MCP stdio](installation/kubernetes-mcp.md).

### S'en servir au quotidien

| Page | Contenu |
|---|---|
| [Interface web](web.md) | les écrans, puis une page pour chacun : [chat](web/chat.md), [artefacts](web/artifacts.md), [projets et tâches](web/projects.md), [dashboard](web/dashboard.md), [mode Code](web/code.md), [réglages](web/settings.md), [sur téléphone](web/phone.md)… |
| [Ligne de commande](cli.md) | `neo` dans le terminal et dans les scripts : [sous-commandes](cli/commands.md), [REPL](cli/repl.md), [commandes et agents personnalisés](cli/customize.md), [serveur distant](cli/remote.md)… |
| [Éditeurs](editors.md) | VS Code, Zed, JetBrains |
| [Donner accès à un autre agent](mcp-serve.md) | Claude Code, Cursor ou Codex lisent vos conversations, votre mémoire et vos documents |
| [Un écran pour l'agent](computer-use.md) | il se sert d'un tableur ou d'un logiciel à fenêtres, sur un bureau isolé ou sur votre ordinateur |
| [Oracle](oracle.md) | un seul assistant qui répartit le travail |
| [Workflows](workflows.md) | enchaîner des tâches dépendantes entre sous-agents, chacune vérifiée avant la suivante |
| [Bancs d'essai](benchmarks.md) | des tâches versionnées dans des dossiers isolés, comparées entre modèles et configurations |
| [Intelligence de code](code-intelligence.md) | où un nom est défini ou utilisé, d'après un index du code ou rust-analyzer |
| [Tours interrompus](runs.md) | ce que devient un tour quand le serveur s'arrête, et comment reprendre |
| [Traçage](tracing.md) | suivre une demande à travers les appels modèle, les outils et les sous-agents |
| [Interroger vos documents](documents.md) | des PDF et des notes dans un projet, des réponses qui citent la page |
| [Webhooks entrants](webhooks.md) | une alerte, un formulaire ou un déploiement déclenche une tâche |
| [API pour d'autres programmes](api.md) | une messagerie, un éditeur ou un script appelle vos agents, au format OpenAI |
| [Slack et Teams](chat.md) | parler à vos agents, et donner votre accord, depuis un fil |
| [Skills, MCP et mémoire](skills.md) | apprendre à l'agent vos procédures, brancher vos services |

### Régler et administrer

| Page | Contenu |
|---|---|
| [Configuration](config.md) | `config.yaml`, une page par sujet : [providers](config/providers.md), [dépense](config/spending.md), [outils et accords](config/tools.md), [MCP](config/mcp.md)… ; [exemple complet](../examples/config.example.yaml) |
| [Administrer un serveur Linux](administration/README.md) | outils isolés, dossiers, réseau, MCP, vérification de l'isolation |
| [Mode entreprise](enterprise.md) | rôles, audit, métriques, données personnelles |
| [Haute disponibilité](high-availability.md) | PostgreSQL et serveurs de secours |
| [Capacité](capacity.md) | Combien de personnes un serveur sert, et quels réglages changer |

### Mettre à jour, dépanner

| Page | Contenu |
|---|---|
| [Migration et sauvegardes](migration.md) | mettre à jour, sauvegarder, revenir en arrière |
| [Dépannage](troubleshooting.md) | par symptôme |

## Contribuer à neo

Pour les personnes et les agents qui modifient le code :

| Page | Contenu |
|---|---|
| [Guide de contribution](../../CONTRIBUTING.fr.md) | cloner, tester, proposer |
| [Documentation technique](contributing/README.md) | par où commencer, selon ce que vous changez |
| [Architecture](contributing/architecture.md) | composants et frontières |
| [Vérifications et releases](contributing/ci-cd.md) | `scripts/ci-local.sh`, publication |
| [Contrats](contributing/contract/README.md) | méthodes, routes, événements |
| [Modèles de menace](contributing/security/README.md) | ce qu'on protège, et comment |
| [Décisions d'architecture](contributing/adr/README.md) | les choix et leurs raisons |
| [Écrire la documentation](contributing/documentation.md) | où écrire, avec quelles règles |

## Licence et avertissement

neo est distribué sous licence [MIT](../../LICENSE). Consultez aussi l'[avertissement d'utilisation](../../DISCLAIMER.fr.md) pour connaître les limites propres aux réponses d'IA, aux actions et aux intégrations tierces.
