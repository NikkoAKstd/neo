# Outils et accords

Ce que l'agent peut lancer, et quand il doit demander. [Toutes les sections](../config.md).

## `tools` — Outils isolés

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | **Activer les outils** (fichiers, shell, web, code). Nécessite `neo-tools.service` actif. |
| `socket` | `String` | `"/run/neo/tools.sock"` | Socket Unix du démon outils |
| `root_socket` | `String?` | `null` | **Développement seulement.** Socket du démon d'outils **root** (`neo-tools-root.socket`). Voir `docs/fr/contributing/security/root-tools.md` |
| `root_profiles` | `Vec<String>` | `[]` | **Développement seulement.** Profils dont le shell et les fichiers tournent sous **root** sur l'hôte (ex. `[default]`). Vide : aucun. Exige `root_socket` ; 8 profils au plus. Jamais modifiable par l'agent ni par `config.set` |
| `approval_timeout_s` | `u32` | `300` | Délai réponse carte (10..600) |
| `max_rounds` | `usize` | `50` | Tours d'outils au plus par tour (1..200) |
| `max_turn_s` | `u64` | `1800` | Durée maximale (protection, pas une contrainte) d'un tour (s) avant annulation (« turn exceeded the maximum duration »), 60..14400. Le temps passé à attendre une approbation ou une réponse ne compte pas. Pris en compte au redémarrage du serveur |
| `max_turns_share` | `usize` | `0` | La plus grande part des emplacements qu'une personne peut occuper, en pourcentage (0..100) ; `0` : tous. Avec `max_turns_per_person` ou la limite d'un groupe, la plus basse s'applique ; un emplacement au moins. |
| `max_turns_per_person` | `usize` | `0` | Tours qu'une même personne peut avoir en cours à la fois (0..64) ; `0` : pas de limite. Les suivants attendent pendant que les autres passent, et elle est prévenue que c'est sa limite. Le travail propre au serveur n'est pas limité. Pris en compte au redémarrage du serveur. |
| `max_waiting_per_person` | `usize` | `0` | Messages qu'une même personne peut avoir en attente d'un emplacement (0..1000) ; `0` : pas de limite propre. Au-delà, son nouveau message est refusé aussitôt et elle est prévenue que c'est sa limite. |
| `max_concurrent_turns` | `usize` | `2` | Tours en même temps sur tout le serveur (1..64) : le chat, le Kanban, les tâches planifiées et les salons se partagent ces places, le message d'une personne d'abord. Un tour qui attend une approbation ou une réponse rend sa place. Pris en compte au redémarrage du serveur. Comment choisir : [capacité](../capacity.md). |
| `max_waiting_turns` | `usize` | `100` | Messages qui peuvent attendre une de ces places (1..1000). Au-delà, un nouveau message est refusé aussitôt avec une explication, et rien n'est écrit. Les tâches planifiées et les autres tours de fond ont autant de place à eux. Pris en compte au redémarrage du serveur |
| `shell.timeout_s` | `u32` | `60` | Timeout commande shell (1..300) |
| `shell.compact_output` | `bool` | `true` | Raccourcit la sortie des commandes courantes (tests, compilation, git…) avant que le modèle la lise, avec rtk s'il est installé. Voir [compact-output.md](../administration/compact-output.md) |
| `limits.memory_mb` | `u64` | `0` | Mémoire d'une commande, en Mio (64..1048576) ; au-delà, la commande est arrêtée. `0` : la moitié de la mémoire du démon d'outils, 256 au moins. Jamais plus que ce que le démon a : [plus de mémoire pour les commandes](../administration/isolated-tools.md#plus-de-mémoire-pour-les-commandes) |
| `limits.processes` | `u64` | `0` | Processus et fils d'exécution d'une commande (16..32768). `0` : selon la mémoire, 64 au moins |
| `limits.cpu_percent` | `u64` | `0` | Temps processeur d'une commande, en pourcentage d'un cœur (10..25600 ; 200 : deux cœurs). `0` : la moitié des cœurs, un au moins |
| `code_intel.enabled` | `bool` | `false` | Offre `code_intel` : où un nom est défini ou utilisé, et les erreurs de syntaxe, d'après un index du code. En lecture seule. Voir [code-intelligence.md](../code-intelligence.md) |
| `code_intel.language_server` | `bool` | `false` | Seulement là où les outils tournent sur votre machine (`neo acp`, `neo --tools local`) : demander d'abord à rust-analyzer. Il peut exécuter du code du dépôt : dépôts de confiance uniquement |
| `lazy` | `Vec<String>` | sept outils | Outils qui ne sont pas décrits au modèle à chaque appel, ce qui économise environ 3 000 tokens : il les trouve avec `tool_search` quand il en a besoin. Par défaut `artifact_live`, `cronjob_manage`, `interview`, `session_search`, `send_message`, `skill_create`, `skill_manage` ; `[]` : tous les outils sont décrits |
| `allow.always` | `Vec<String>` | `[]` | Accords donnés pour de bon (64 au plus). Se remplit par « toujours » sur une carte ; chaque clé vaut pour une action exacte, **y compris dans les tâches planifiées**, sans personne devant l'écran |

L'agent n'a pas à lire un long fichier en entier : `read_file` peut lister ce qu'il définit (fonctions, types, sections, avec leurs lignes), puis n'en lire qu'un élément. Cela marche pour Rust, Python, JavaScript, TypeScript, Go, Java, C, C++, C#, Ruby, PHP et Markdown, sans réglage. Sur le code de neo, une telle liste pèse environ 8 % de la taille des fichiers.

Ce que rendent les outils est court, sans réglage : une recherche écrit le chemin de chaque fichier une seule fois, au-dessus de ses lignes, et un fichier relu peu après sans avoir changé donne une ligne qui le dit (l'agent reçoit le texte de nouveau s'il insiste, ou s'il a modifié un fichier entre-temps).

`tools.share_socket` (`/run/neo-share/share.sock`, écrit par l'installateur) : le [dossier de partage](../administration/host-folders.md). Dossiers de l'hôte (`tools.roots`) : [dossiers-hote.md](../administration/host-folders.md). Réseau et paquets (`tools.network`, `tools.packages`) : [reseau-et-paquets.md](../administration/network-and-packages.md). Un démon par profil (`tools.profile_socket`) : [outils-isoles.md](../administration/isolated-tools.md#6-un-compte-par-agent).

> Le quota d'espace de travail (200 Mio par profil) n'est **pas** dans ce fichier : c'est `--quota-bytes` dans le service `neo-tools` (voir [outils-isoles.md](../administration/isolated-tools.md#1-ce-quun-outil-peut-faire)).

## `approvals` — Quand demander un accord

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `mode` | `String` | `manual` | `manual` : une carte pour chaque action à risque. `smart` : carte seulement si un motif dangereux est reconnu. `off` : aucune carte, sauf le plancher de sécurité |
| `deny` | `[String]` | `[]` | Commandes toujours refusées, sans carte (motifs avec `*`, 64 au plus) |
| `allow` | `[String]` | `[]` | Commandes toujours acceptées (texte exact ou motif), après le plancher |
| `cron_mode` | `String` | `card` | Pour les tâches sans personne devant l'écran : `card`, `smart`, `deny` (conseillé) ou `approve` |
| `suggest_rules` | `bool` | `true` | Quand une personne accepte toujours la même commande, lui proposer de [ne plus demander](../web.md). `false` : les règles déjà acceptées ne s'appliquent plus non plus |

# Harnais sous un uid dédié (`engines`)

Par défaut, un harnais externe est lancé par le serveur, sous son uid, et seul un administrateur peut s'en servir. La section `engines:` (réservée à
un humain : plancher de l'outil `config`, jamais modifiable par l'agent) le fait tourner dans un démon à part, sous l'uid `neo-engine`, qui ne voit
ni le coffre, ni la base, ni les sessions du serveur.

```yaml
engines:
  sandbox: true                              # défaut false : le harnais tourne dans neo-toolrunner --engine
  socket: /run/neo/engine.sock       # défaut ; sous Kubernetes : /run/neo-engine/engine.sock
  allow_operators: false                     # true : les opérateurs (jamais les lecteurs) peuvent aussi s'en servir ; exige sandbox
```

- Avec `sandbox: true`, `command:` du provider est un **nom nu** (`claude`) cherché par le démon dans ses propres dossiers ; la CLI installée depuis l'application
  (sous les données du serveur) n'est pas utilisée. Installez-la pour l'uid `neo-engine` (voir `deploy/neo-engine.service`).
- Le dossier de travail est une racine déclarée **`rw`** du démon (`/etc/neo/engine-roots`, ou `--root`) correspondant au `cwd` de la session, sinon un
  espace privé par session. Une racine `ro` est refusée au harnais.
- `limits.timeout_secs` est plafonné à 7200 s dans ce mode (0 vaut 7200 s) ; `limits.memory_mb` fixe `NODE_OPTIONS` et le sous-cgroup en prend le quadruple (au moins 1 Gio).
- Installation : `sudo deploy/install.sh --engine` (VPS), `engine.enabled: true` du chart Helm (Kubernetes). Modèle de menace, limites et ce qui n'a pas été
  vérifié : `docs/fr/contributing/security/threat-model-engine.md`.
