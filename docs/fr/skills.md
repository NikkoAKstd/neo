# Skills, MCP et mémoire

Trois façons d'étendre ce que sait et ce que fait votre agent :

| | Ce que c'est | Exemple |
|---|---|---|
| **Skill** | une procédure écrite en Markdown, que l'agent suit quand elle s'applique | « comment nous relisons le code » |
| **Serveur MCP** | un programme ou un service qui donne de nouveaux outils à l'agent | lire vos tickets GitHub |
| **Mémoire** | des notes que l'agent garde d'une conversation à l'autre | « préfère les réponses courtes » |

**À retenir** : skills, outils MCP et mémoire sont fixés à l'ouverture d'une conversation. Après un changement, ouvrez-en une **nouvelle** (`/new`).

## 1. Skills

### Utiliser un skill

Dans le chat ou dans le terminal, tapez son nom, puis votre demande :

```
/revue-de-code regarde src/auth.rs
```

L'agent peut aussi en charger un de lui-même quand sa description correspond à la tâche. Pour les voir : *Réglages › Skills*, ou `/skills` dans le terminal.

### Créer un skill

Vous pouvez l'écrire, le demander à l'agent, ou lui [montrer la tâche](computer-use.md#montrer-une-tâche) sur un écran.

Un skill est un dossier avec un fichier `SKILL.md`, dans `skills/` du dossier de données (`~/.neo` sur un poste, `/var/lib/neo` sur un serveur) :

```
skills/
└── revue-de-code/
    ├── SKILL.md           # obligatoire
    ├── references/        # facultatif : documents lus au besoin
    ├── templates/         # facultatif : modèles
    └── scripts/           # facultatif : scripts
```

Exemple de `SKILL.md` :

```markdown
---
name: revue-de-code
description: À utiliser pour relire du code. Donne une revue classée par gravité.
tags: [dev]
---

# Revue de code

1. Lis les fichiers demandés.
2. Cherche les failles de sécurité, puis les erreurs, puis le style.
3. Réponds par une liste : critique, majeur, mineur. Cite le fichier et la ligne.
```

Sur un serveur Linux, le dossier doit appartenir au compte `neo` :

```bash
sudo chown -R neo: /var/lib/neo/skills/revue-de-code
```

Vous pouvez aussi demander à l'agent d'écrire le skill pour vous.

### Ce que l'agent écrit de lui-même

Par défaut, l'agent apprend de son travail : il écrit ses propres skills, dans `skills/agent/`, sans demander, et ils sont actifs tout de suite. Une relecture tous les dix appels d'outils décide s'il faut en créer un ou en améliorer un. Il ne touche jamais à un skill écrit par une personne sans carte d'approbation, et chacun passe par la même analyse qu'un skill installé.

Pour approuver chaque skill, avec son texte entier sur la carte, et l'activer vous-même (`config.yaml`) :

```yaml
skills:
  agent_create_approval: true
  agent_created_enabled: false
  creation_nudge_interval: 0     # aucune relecture automatique
```

### Bien écrire un skill

- **Un skill, une tâche.**
- **Soignez la description** : c'est elle qui décide l'agent à l'utiliser. « À utiliser quand… » marche bien.
- **Restez court.** Mettez les détails dans `references/`. La liste des skills envoyée au modèle est limitée (`skills.index_max_bytes`, 8 Kio).
- **Aucun secret** dans un skill.

### Installer, activer, supprimer

Dans *Réglages › Skills* :

- l'interrupteur active ou désactive un skill ; ce choix l'emporte sur `skills.disabled` de `config.yaml` ;
- **Supprimer** le retire, après une copie dans `skills/.backups/`. C'est refusé pour un skill verrouillé (`skills.locked`) ou fourni par un plugin ;
- le **hub** installe des skills depuis les sources que l'administrateur a permises. Chaque skill est analysé avant l'installation et arrive désactivé.

## 2. MCP — Model Context Protocol

MCP est un standard qui permet à un agent d'utiliser des outils externes.

| Type | Où il tourne | Quand le choisir |
|---|---|---|
| **HTTP** | chez le fournisseur, à une adresse `https://` | **de préférence** : rien à installer |
| **stdio** | sur votre serveur, dans un service isolé (`neo-mcp`) | pour un programme local de confiance |

### Ajouter un serveur

Le plus simple : *Réglages › MCP › Ajouter un serveur MCP*, puis **Tester** pour voir ses outils, et activez-le. Il faut être administrateur, et que MCP soit actif (`mcp.enabled: true`).

Le même réglage dans `config.yaml` :

```yaml
mcp:
  enabled: true
mcp_servers:
  github:
    url: https://api.githubcopilot.com/mcp/
    headers:
      Authorization: "Bearer ${GITHUB_TOKEN}"    # valeur dans .env
    tools:
      include: []            # vide : tous les outils
      exclude: []            # outils à cacher
    require_approval: true   # une carte à chaque appel
```

Toutes les clés : [`config.md`](config.md#mcp_servers--définition-des-serveurs-mcp). Les serveurs stdio sur un serveur Linux (installation, mémoire, sécurité) : [Serveurs MCP](administration/mcp-servers.md).

### Utiliser ses outils

Dans une nouvelle conversation, demandez simplement ce que vous voulez. Les outils s'appellent `mcp__<serveur>__<outil>` et une carte d'approbation s'affiche à chaque appel si `require_approval` vaut `true`.

Trop d'outils ? Ils sont alors chargés à la demande : l'agent les cherche quand il en a besoin.

### Rester prudent

- Un serveur MCP voit ce que l'agent lui envoie. Ne branchez que ceux en qui vous avez confiance.
- Les secrets s'écrivent `${NOM}`, avec la valeur dans `.env`. Jamais en clair dans `config.yaml`, ni dans `args`.
- Les serveurs stdio partagent le même compte et peuvent lire les secrets les uns des autres.
- `npx`, `uvx` et les autres lanceurs sont refusés par défaut, car ils téléchargent du code à chaque démarrage.

## 3. Mémoire

L'agent tient deux fichiers, `MEMORY.md` et `USER.md`, dans `memories/` du dossier de données :

| Fichier | Contenu | Taille par défaut |
|---|---|---|
| `MEMORY.md` | faits et conventions utiles à son travail | 8 000 caractères |
| `USER.md` | ce qu'il sait de vous et de vos préférences | 4 000 caractères |

Sur un serveur en [mode entreprise](enterprise.md#mémoire--celle-de-léquipe-et-celle-de-chacun), `MEMORY.md` est commun à l'équipe et chacun a son propre `USER.md`.

**Pour l'utiliser**, dites « retiens que… » ou « oublie que… ». L'agent note aussi de lui-même ce qui paraît durable, tous les six tours environ ; une ligne « Remembered » l'indique dans la conversation.

**Pour la relire et la corriger** : page *Mémoire* de l'interface, ou `/memory` dans le terminal.

**Pour garder la main** (`config.yaml`) :

```yaml
memory:
  write_approval: true     # une carte avant chaque écriture
  review_interval: 0       # aucune note automatique
  per_profile: true        # une mémoire par agent, au lieu d'une seule pour tous
```

`memory.memory_enabled: false` et `memory.user_profile_enabled: false` coupent l'une ou l'autre. Tous les réglages : [`config.md`](config.md#memory--mémoire-persistante).

N'y mettez pas de secret : ces fichiers sont envoyés au modèle à chaque conversation.

## En cas de problème

| Symptôme | Que faire |
|---|---|
| Le skill n'apparaît pas | Ouvrez une nouvelle conversation. Vérifiez qu'il est activé, et que `SKILL.md` commence par `name` et `description` |
| Un outil MCP n'apparaît pas | Nouvelle conversation ; puis **Tester** dans *Réglages › MCP* |
| « MCP server unavailable » | Une variable manque dans `.env`, ou le programme ne démarre pas : `journalctl -u neo-mcp -n 50` |
| La mémoire n'est pas prise en compte | Nouvelle conversation ; vérifiez `memory.memory_enabled` |

Sécurité : [modèle de menace des skills, de MCP et de la mémoire](contributing/security/threat-model-skills-mcp-memory.md).
