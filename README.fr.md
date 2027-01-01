<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/brand/banner.png">
    <source media="(max-width: 767px)" srcset="docs/brand/banner-mobile.gif">
    <img src="docs/brand/banner.gif" width="100%" alt="neo : le mot composé en vert par la pluie de signes du mode Matrix">
  </picture>
</p>

**Un agent conversationnel auto-hébergé, privé et rapide, écrit en Rust.**

[English](README.md) · Français

![Chat : conversation avec réponse en Markdown (tableau, code)](docs/assets/screenshots/web/chat-conversation.png)

# neo

**neo** est un agent IA que vous hébergez vous-même : une personne technique l'installe, puis chacun s'en sert, seul ou en équipe. Vous lui parlez depuis un navigateur, un terminal ou votre éditeur. Il répond, mais il agit aussi : il lit et écrit des fichiers, lance des commandes, cherche sur le web, travaille sur vos dépôts. **Chaque action risquée attend votre accord.**

Vos conversations restent chez vous. Seuls les messages envoyés au modèle partent chez le fournisseur que vous avez choisi, ou nulle part avec un modèle local.

**[Installer neo](docs/fr/installation/README.md)** · **[Documentation](https://nikkoakstd.github.io/neo/fr/)** · **[Contribuer](CONTRIBUTING.fr.md)**

## Ce que vous pouvez faire

### Discuter

| | |
|---|---|
| **Reprendre où vous en étiez** | Fermez l'onglet : la réponse continue sur le serveur. Une conversation commencée dans le terminal se poursuit dans le navigateur. [Interface web](docs/fr/web.md), [CLI](docs/fr/cli.md) |
| **Retrouver, même sans réseau** | Une seule recherche dans vos conversations, documents, tâches et souvenirs. Vos dernières conversations se relisent hors connexion sur le téléphone. [Rechercher](docs/fr/web.md#chercher-partout-ctrl-k) |
| **Choisir vos modèles** | OpenRouter, OpenAI, Anthropic, Ollama, un proxy LiteLLM ou toute API compatible. Un modèle de secours prend le relais en cas de panne. [Modèles](docs/fr/config/providers.md#providers--providers-de-modèles) |
| **Créer plusieurs agents** | Chacun a sa personnalité, son modèle et ses droits. Réunissez-les dans un **salon** : ils se répondent par `@nom`. [Agents](docs/fr/web/agent-editor.md) |
| **Lui apprendre vos habitudes** | L'agent garde une mémoire que vous pouvez relire et corriger. Une procédure répétée devient un **skill**. [Skills et mémoire](docs/fr/skills.md) |

### Le faire travailler

| | |
|---|---|
| **Fichiers, commandes et web** | L'agent lit, écrit, lance des commandes et du Python, cherche sur le web et se sert d'un [navigateur isolé](docs/fr/config/web-and-screen.md#webbrowser--un-navigateur-pour-lagent). Tout tourne à l'écart de vos clés. [Outils isolés](docs/fr/administration/isolated-tools.md) |
| **Un écran** | Pour les programmes qui n'ont que des fenêtres : l'agent regarde, clique et écrit sur un **bureau isolé** que vous suivez en direct, ou sur **votre ordinateur**, le temps que vous le prêtez. [Un écran pour l'agent](docs/fr/computer-use.md) |
| **Vos documents** | Déposez des PDF, des documents Office ou des notes dans un projet : l'agent répond en citant la page, et un clic l'ouvre. Recherche par les mots, et par le sens si vous voulez. [Documents](docs/fr/documents.md) |
| **Mode plan** | `/plan` : l'agent explore sans rien modifier, puis vous soumet un plan à approuver. [Mode plan](docs/fr/web/chat.md#mode-plan) |
| **Mode Code** | Une session sur un dépôt GitHub ou GitLab : dépôt, branche, environnement, et c'est parti. Le serveur clone, pousse et ouvre la PR (ou la MR) sans donner le jeton à l'agent. Il peut ensuite **suivre la PR** : l'agent corrige les contrôles en échec et répond aux relectures. Une **étiquette sur une issue** suffit pour lancer une session, qui propose la PR. Il peut aussi **relire la PR d'un collègue**, ligne par ligne : vous validez avant l'envoi. [Mode Code](docs/fr/web/code.md) |
| **Sous-agents** | Il confie des tâches à d'autres agents, en parallèle. Le **mode Matrix** en lance des dizaines sur un gros travail et n'en rapporte que la synthèse. [Agents personnalisés](docs/fr/cli/customize.md#agents-personnalisés) |
| **Vos services** | Branchez des serveurs MCP (GitHub, tickets, bases…) et des plugins. [MCP](docs/fr/skills.md#2-mcp--model-context-protocol) |

### Le laisser avancer sans vous

| | |
|---|---|
| **Tâches planifiées** | « Chaque matin à 8 h 30, résume les nouveautés. » Le résultat arrive dans une boîte de réception ou un salon. [Récurrentes](docs/fr/web/projects.md#tâches-récurrentes). Une tâche peut aussi partir à l'appel d'une [adresse signée](docs/fr/webhooks.md) (alerte, formulaire, déploiement) |
| **Tableau de tâches** | Un Kanban dont les cartes sont confiées à vos agents. [Tâches](docs/fr/web/projects.md#tâches) |
| **Oracle** | Un seul interlocuteur qui répartit le travail entre des sessions, suit leur avancement et fait un brief chaque matin, avec vos rendez-vous et vos messages si vous les ajoutez. [Oracle](docs/fr/oracle.md) |

### L'utiliser où vous êtes

| | |
|---|---|
| **Navigateur** | Sur ordinateur et sur téléphone, en français ou en anglais. [Interface web](docs/fr/web.md) |
| **La voix** | Une conversation mains libres : vous parlez, Neo répond à voix haute. [Conversation vocale](docs/fr/web/voice.md) |
| **Comparer des modèles** | La même question à deux ou trois modèles, côte à côte, avec la durée et le coût ; vous continuez avec la meilleure réponse. [Comparer](docs/fr/web/compare.md) |
| **Savoir ce que cela coûte** | Chaque mois, ce qui a pesé, et où un modèle moins cher aurait pu suffire. `neo eval` compare vos modèles sur vos propres cas : qualité, durée, coût. [Bilan du mois](docs/fr/web/dashboard.md#bilan-du-mois), [cas de test](docs/fr/cli/eval.md#cas-de-test--neo-eval). |
| **Un lien à envoyer** | Une copie de la conversation à lire sans compte, secrets masqués, qui expire. [Partager](docs/fr/web/sharing.md#partager-une-conversation) |
| **Terminal** | Interactif, ou dans un script : `neo -q "…"` avec sortie JSON. `@fichier` joint un fichier, vos consignes répétées deviennent des commandes (`/deploy`), `neo commit` écrit le message, et `neo --server <adresse>` pilote le neo de votre serveur depuis votre poste. [CLI](docs/fr/cli.md) |
| **Éditeur** | VS Code, Zed et JetBrains. [Éditeurs](docs/fr/editors.md) |
| **Un autre agent** | Claude Code, Cursor ou Codex lisent vos conversations, votre mémoire et vos documents. Si vous le permettez, ils y ajoutent une tâche ou un souvenir, avec votre accord à chaque fois. [`neo mcp serve`](docs/fr/mcp-serve.md) |
| **Vos autres programmes** | Une messagerie, un éditeur ou un script qui parle le format OpenAI appelle vos agents, avec sa propre clé. [API](docs/fr/api.md) |
| **Slack et Teams** | Un message direct, ou une mention dans un canal que vous avez ouvert. Un fil est une conversation de neo, et vous y donnez votre accord. [Slack et Teams](docs/fr/chat.md) |

### Garder la main

| | |
|---|---|
| **Approuver** | Une carte montre l'action exacte. Vous acceptez une fois, pour la session, pour toujours, ou vous refusez. [Approbations](docs/fr/config/tools.md#approvals--quand-demander-un-accord) |
| **Limiter les dépenses** | Des plafonds par tour, par jour et par agent, en jetons ou en dollars. [Budget](docs/fr/config/spending.md#budget--plafonds-de-consommation) |
| **Choisir qui entre** | Tailscale, ou le SSO de votre entreprise. Rien n'est exposé sur Internet par défaut. [Installation](docs/fr/installation/README.md) |
| **Ouvrir à une équipe** | Conversations séparées par personne, rôles, journal d'audit, métriques, export et effacement des données. [Mode entreprise](docs/fr/enterprise.md) |

## Aperçu

L'interface web (servie par le serveur lui-même) et la CLI parlent au même noyau. Toutes les captures sont **générées** par [`scripts/screenshots`](scripts/screenshots/README.md) sur des données fictives ; leur liste complète est dans [`docs/assets/screenshots/manifest.json`](docs/assets/screenshots/manifest.json).

| | |
|---|---|
| ![Premier écran : profil, modèle, effort et mode se règlent avant d'écrire](docs/assets/screenshots/web/chat-home.png) | ![Dashboard : tableau de bord en widgets](docs/assets/screenshots/web/today.png) |
| **Chat** : profil, projet, modèle, effort et mode se règlent dès le premier écran. | **Dashboard** : un tableau de bord en widgets, enregistré sur le serveur. |
| ![Projet relié à un espace partagé : qui a accès, et salons](docs/assets/screenshots/web/workspaces.png) | ![Salons : plusieurs profils qui se répondent par @handle](docs/assets/screenshots/web/rooms.png) |
| **Espaces partagés** : dossiers partagés entre profils, avec leurs projets et leurs salons. | **Salons** : plusieurs profils (bots) qui se répondent par `@handle`. |
| ![Oracle : la conversation avec l'assistant qui pilote Neo, et le travail confié à des sessions](docs/assets/screenshots/web/oracle.png) | ![Tâches : tableau Kanban](docs/assets/screenshots/web/kanban.png) |
| **Oracle** : un seul interlocuteur ; le travail part dans des sessions et revient en rapports. | **Tâches** : un tableau Kanban de tâches confiées aux profils. |
| ![Récurrentes : tâches planifiées](docs/assets/screenshots/web/cron.png) | ![Code : une session sur un dépôt](docs/assets/screenshots/web/code-session.png) |
| **Récurrentes** : des tâches récurrentes (cron) qui livrent dans un salon. | **Code** : une session sur un dépôt GitHub ou GitLab, de la branche à la PR. |

![CLI : conversation dans le terminal (enseigne, ligne d'état, réponse, /sessions)](docs/assets/screenshots/cli/repl.png)

La **CLI** `neo` ouvre le même dossier de données que le serveur : une conversation commencée dans le terminal se poursuit dans le navigateur, et inversement. Toutes les pages et variantes (thème clair, téléphone) : [`docs/fr/web.md`](docs/fr/web.md) et [`docs/fr/cli.md`](docs/fr/cli.md).

## Installer

| Je veux… | Mode |
|---|---|
| mon agent partout, téléphone compris | [Serveur Linux](docs/fr/installation/vps-linux.md) |
| la même chose sans Tailscale : un nom de domaine et des clés d'accès | [docker compose](docs/fr/installation/docker-compose.md) |
| l'essayer dans mon terminal ou mon éditeur | [Poste local](docs/fr/installation/local.md) (sur un Mac : `brew install nikkoakstd/tap/neo`) |
| tout sur mon Mac ou mon PC, outils isolés compris | [Docker Sandboxes](docs/fr/installation/docker-sandboxes.md) |
| le déployer sur un cluster | Kubernetes, avec [Tailscale](docs/fr/installation/kubernetes-tailscale.md) ou un [SSO d'entreprise](docs/fr/installation/kubernetes-sso.md) |

Le plus courant, sur un serveur Debian ou Ubuntu (x86_64 ou arm64) déjà relié à [Tailscale](https://tailscale.com) (un réseau privé entre vos appareils) :

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | sudo bash -s -- --tailscale-login vous@example.com
```

Ouvrez ensuite `https://<votre-serveur>.<votre-tailnet>.ts.net/` depuis un appareil du même réseau. Prérequis, vérifications et retour en arrière : [la page complète](docs/fr/installation/vps-linux.md).

Kubernetes et Docker Sandboxes sont plus récents : le chart a été essayé sur un cluster K3s à un nœud, et le kit tourne avec `sbx` sur un Mac. Chaque page dit ce qui a été essayé.

> **Vous veniez de Hermes-rust ?** C'est le même programme, sous un nouveau nom. L'installateur reprend vos données, vos services et vos réglages ; la commande et le détail sont dans [`docs/fr/migration.md`](docs/fr/migration.md#de-hermes-rust-à-neo-10).

## Documentation

| Besoin | Page |
|---|---|
| Tout parcourir | [Index de la documentation](docs/fr/README.md) |
| Installer, mettre à jour | [Installation](docs/fr/installation/README.md), [migration et sauvegardes](docs/fr/migration.md) |
| Régler | [Configuration](docs/fr/config.md), [administration d'un serveur](docs/fr/administration/README.md) |
| Résoudre un problème | [Dépannage](docs/fr/troubleshooting.md) |
| Comprendre le code, proposer un changement | [Contribuer](CONTRIBUTING.fr.md), [documentation technique](docs/fr/contributing/README.md) |

## Licence

MIT — voir [`LICENSE`](LICENSE). L’[avertissement d’utilisation](DISCLAIMER.fr.md) précise les limites propres à un
agent IA auto-hébergé ; il ne remplace pas la licence et ne constitue pas un contrat d’utilisation.

neo est une réécriture en Rust de [hermes-agent](https://github.com/nousresearch/hermes-agent) (Nous Research,
également MIT) : leur avis de copyright est conservé dans `LICENSE`, comme la licence l'exige, et il est livré avec
les archives de release et l'image Docker.
