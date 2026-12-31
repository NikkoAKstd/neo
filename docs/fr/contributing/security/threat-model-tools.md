# Modèle de menace : outils shell et fichiers

Date : 2026-11-13.

> **À vérifier sur chaque serveur.** Les exigences de la section 5 sont dans le code (`crates/tools`, démon `neo-toolrunner`) et dans les unités (`deploy/neo-tools.service`, `deploy/neo-tools.socket`, `deploy/sysusers.d/neo.conf`) ; la colonne « implémenté » de la section 5 dit où. Les neuf critères de la section 6 sont exercés par des tests automatisés et par un **banc en conteneur sans systemd** (`scripts/linux-verify-isolation.sh`). Cela ne dit rien de votre machine : lancez-y `sudo scripts/verify-isolation.sh` ([mode d'emploi](../../administration/verify-isolation.md)) avant de vous fier à l'isolation. `tools.enabled` vaut `false` par défaut.

## 1. Contexte

neo donne à l'agent des outils shell, fichiers, web et exécution de code. Un tour exécute alors des commandes sur le VPS avec les droits du processus qui les lance. Ce tour peut être piloté par une **injection de prompt** (page web lue par l'agent, fichier, sortie d'une commande) : il faut donc considérer que les commandes exécutées sont celles d'un attaquant qui a la main sur l'agent, pas seulement celles de l'utilisateur.

Principe retenu : le serveur est de confiance, **les outils ne le sont pas**. Toute défense qui repose sur la bonne conduite du modèle ou sur un filtrage de commandes est considérée comme complémentaire, jamais suffisante.

## 2. Actifs

| Actif | Où | Pourquoi il compte |
|---|---|---|
| Clé d'API du LLM | `.env` / `EnvironmentFile` (jamais dans `config.yaml`) | coût financier, usurpation |
| Base SQLite `neo.db` | dossier d'état (`/var/lib/neo`) | conversations, hachages des jetons d'accès/rafraîchissement |
| `config.yaml` | dossier d'état | contient `auth.allowed_logins` : qui peut obtenir un jeton |
| Binaire `neo-server` | `/usr/local/bin` | le remplacer = exécution de code au prochain démarrage |
| Le VPS | hôte | 1 Go de RAM, 2 vCPU : facile à saturer ; pivot vers d'autres services |
| Le tailnet | réseau privé | le VPS est un point d'entrée vers les autres appareils |

## 3. Frontières de confiance

1. **Appareil du tailnet → `tailscale serve` → serveur (loopback `127.0.0.1:9119`).** `tailscale serve` ajoute `Tailscale-User-Login` ; le serveur lui fait confiance uniquement si le pair TCP est loopback (`auth/identity.rs`). Le tailnet est l'authentification primaire, les jetons Bearer la secondaire.
2. **Serveur → sous-processus d'outils.** Le serveur ne lance aucun outil, il les délègue par un socket unix au démon `neo-toolrunner` (utilisateur `neo-tools`, unité séparée). Sans cette séparation, un outil lancé par le serveur aurait hérité de son uid, de son environnement et de ses descripteurs.

Le point d'attention : la frontière 1 suppose que **seul `tailscale serve` parle au port loopback**. Dès que du code non fiable tourne sur la même machine, cette hypothèse tombe (T1).

## 4. Existant dans le code (à ne pas casser)

- Écoute **loopback uniquement** : une adresse non loopback est refusée au démarrage (`server.listen`).
- L'allowlist `allowed_logins` est **revérifiée à chaque chemin authentifié** (authorize, échange du code, refresh, `ws-ticket`, REST) ; un login retiré perd l'accès sans attendre l'expiration du jeton.
- Jetons et codes **hachés** en base ; le clair n'est jamais journalisé ni stocké.
- Login refusé : `302 … error=access_denied` (aucun code, aucun état) ; en-tête absent ou pair non loopback : `403` uniforme.
- **Plafond de 8 codes vivants par login** (429 au-delà) ; plafonds par IP sur les demandes en attente.
- Permissions : le serveur CRÉE le dossier d'état en `0700`, la base SQLite et `.env` en `0600`, et `config.yaml` en `0600` (réécriture atomique) ; un dossier ou une base DÉJÀ présents ne sont jamais modifiés (un home créé à la main en `0755` reste ouvert : à corriger à l'installation, `chmod 0700`). Sous systemd : `StateDirectoryMode=0700` et `UMask=0077`.
- `deploy/neo.service` : utilisateur statique `neo` (`User=neo`), `ProtectSystem=strict`, `ProtectHome`, `PrivateTmp`, `NoNewPrivileges`, `CapabilityBoundingSet=` vide, `MemoryMax=350M`, `TasksMax=256`, `RestrictAddressFamilies`. Ce bac à sable protège le serveur des tiers ; il **ne protège pas** le serveur de ses propres enfants s'ils héritent du même uid.
- Limites protocolaires déjà en place : trame entrante 4 MiB, file sortante 8 MiB, pages 500 messages / 8 MiB, 4 sinks par session, durée maximale d'un tour 10 min, 2 tours simultanés.

## 5. Menaces et exigences

### T1. Un processus local forge `Tailscale-User-Login` vers `127.0.0.1:9119`
- **Déjà vrai aujourd'hui** : dès maintenant, tout processus ou utilisateur local du VPS peut le faire. Donner des outils à l'agent n'introduit pas la menace, cela la rend exploitable par l'agent lui-même.
- **Chemin** : un outil (ou une commande injectée) ouvre une connexion loopback, envoie l'en-tête avec un login autorisé, suit `authorize` → `token` : il obtient un jeton valide, donc l'API complète (lecture de toutes les conversations, suppression, tours supplémentaires).
- **Impact** : usurpation totale de l'utilisateur, indépendamment de l'isolation fichiers.
- **Exigence** : les outils tournent sous un **autre uid** qui **ne peut pas joindre le port du serveur** : espace de noms réseau séparé sans accès au loopback de l'hôte, ou règle de pare-feu par uid (`nftables meta skuid`, `IPAddressDeny=` côté unité des outils). L'accès réseau sortant des outils (web) reste possible mais ne doit pas atteindre `127.0.0.0/8`, ni les adresses du tailnet sauf décision explicite.

### T2. Un outil lit `.env`, la base ou `config.yaml`
- **Chemin** : lecture directe des fichiers, ou de `/proc/<pid>/environ` du serveur.
- **Impact** : exfiltration de la clé API, des conversations, des hachages de jetons.
- **Exigence** : dossier d'état en `0700` appartenant à l'utilisateur du serveur ; outils sous un utilisateur distinct, sans appartenance à son groupe ; `.env` hors de tout répertoire lisible par les outils ; la **clé n'est jamais dans l'environnement des outils** (environnement construit par liste blanche, pas hérité) ; `hidepid=2` sur `/proc` ou `ProtectProc=invisible` ; pas de descripteurs hérités (`close_range`/`O_CLOEXEC`, vérifié).

#### Complément : outil serveur `config` (nouveau chemin d'écriture contrôlé de `config.yaml`)

Les outils fichiers (démon `neo-toolrunner`) ne peuvent toujours PAS écrire `config.yaml` : l'exigence ci-dessus est inchangée. L'utilisateur veut cependant que l'agent règle sa propre configuration. Le seul chemin ajouté est l'outil `config`, exécuté **dans le serveur** (code de `crates/server/src/config_tool.rs`, logique de `crates/store/src/config_edit.rs`), pas dans le démon :

- **Approbation à chaque écriture** (`set`, `unset`) : carte avec clé, valeur actuelle, nouvelle valeur et effet (immédiat ou au redémarrage) ; ni « session » ni « toujours » (`allow_session`/`allow_permanent` faux). Un appel mal formé, inconnu ou protégé ne reçoit aucune carte : il est refusé tel quel. `list` et `get` ne demandent rien.
- **Plancher non modifiable, codé en dur, refusé même approuvé** : `auth.*` (menace T3 : l'outil ne peut pas ajouter son propre login à `auth.allowed_logins`), `server.*`, `data_dir`, les noms de variables de secrets (`llm.api_key_env`, `providers.*.api_key_env`, `web.search.api_key_env`). **Ajouts plus prudents que la demande** (choix le plus sûr, l'utilisateur peut les assouplir) : `llm.base_url` et `providers.*.base_url` (rediriger l'endpoint enverrait la clé d'API à un tiers), toute la section `tools.*` (`tools.allow.always` = approbations permanentes, `tools.credentials` = commandes avec identifiants, `tools.socket`, `tools.enabled`) et `mcp.*`/`mcp_servers.*` (lancement de programmes).
- **Contrôle sur la différence, pas seulement sur le chemin** : après l'édition, la config relue est comparée à l'ancienne (structures typées ET document YAML brut) ; tout changement d'une clé du plancher est refusé, quelle que soit la forme de la requête : casse (`AUTH.x`), sous-arbre entier (`set auth {...}`, `set llm "{...}"`), valeur JSON passée en chaîne, tableau, point échappé ou Unicode (syntaxe de clé stricte `[A-Za-z0-9_-]`), ancres et alias YAML (le document est développé avant comparaison).
- **Jamais de chemin fourni par le modèle** : le fichier est `<home>/config.yaml` du serveur ; un lien symbolique est refusé.
- **Validation avant écriture** : schéma de `Config` (clés inconnues refusées, y compris de premier niveau), `validate()`, et relecture du texte produit avec le chargeur du serveur ; jamais de YAML invalide sur disque.
- **Écriture atomique** (fichier temporaire créé en `O_EXCL` + rename, 0600 quelle que soit l'ancienne permission), sauvegarde `config.yaml.bak` (0600) de la version précédente AVANT le rename, refus si un autre processus a modifié le fichier entre-temps. Verrou en processus (deux `set` ne s'écrasent pas) ; pas de verrou entre processus (risque résiduel : un éditeur manuel simultané, détecté par la comparaison avant rename).
- **Pas de secret en sortie ni dans le journal** : valeurs passées par `redact_value` (clés ressemblant à des secrets, littéraux sous `env`/`headers`, identifiants d'URL) ; `.env` n'est jamais lu par l'outil. Le journal garde une ligne par écriture : clé, ancienne/nouvelle valeur (masquées, 80 caractères, sans caractère de contrôle), identifiant de session.
- **Portée** : pas dans un run cron ni un worker kanban (aucune personne devant la carte), pas pour les enfants de `delegate_task`, pas depuis `execute_code`, enregistré seulement avec `tools.enabled`. Aucune route REST.
- **Rechargement** : `kanban.*` (sauf `dispatch`) et `cron.approval_timeout_s`, `cron.retention_days` s'appliquent à chaud ; le reste est enregistré et la réponse dit « restart required » (jamais un faux « appliqué »).
- **Risques résiduels** : un provider SANS clé peut être ajouté avec n'importe quelle URL (utile pour un serveur local ; les conversations d'un modèle qui l'utiliserait iraient à cette URL, d'où la carte) ; un utilisateur qui approuve sans lire une valeur absurde mais valide (`kanban.max_concurrent`) l'applique ; les commentaires de `config.yaml` sont perdus à la réécriture (gardés dans `.bak`) ; `cron.enabled`, `skills.agent_create`, `profiles.agent_create` restent modifiables (chacun demande encore une carte à l'usage).

#### Complément : dossiers de l'hôte
Les racines de l'hôte (`tools.roots`) ne donnent jamais accès au dossier d'état (`/var/lib/neo`, `/var/lib/neo-tools`, `/var/lib/neo-mcp`, `/etc`, `/run`... sont refusés comme racine, dans le serveur, le démon et `install.sh`), et `neo.db` ou `*.db` sont refusés par la liste de refus. L'exigence T2 est inchangée. Voir `threat-model-host-folders.md`.

#### Complément : réseau des commandes
T1 (un processus local joint le port du serveur) et le résiduel « réseau des outils » restent couverts par `IPAddressDeny=` (mode `open`, défaut inchangé). S'y ajoute, pour `shell_exec` et `execute_code`, une politique par appel `tools.network` (`open`, `allowlist`, `deny`) imposée par le démon (espace de noms réseau vide par appel, proxy filtrant, plafond propre au démon) et l'installation de paquets (`tools.packages`). Les deux clés sont au plancher de l'outil `config`. Les adresses internes (loopback du serveur, tailnet, métadonnées) sont donc inaccessibles de DEUX façons en `allowlist` et `deny` (unité et espace de noms vide) ; l'unité garde `127.0.0.53/32` (proxy). État des lieux, limites et critères 26 à 30 : `threat-model-network-packages.md`.

### T3. Un outil modifie `allowed_logins` ou le binaire
- **Chemin** : écriture de `config.yaml` (ajout de son propre login) ou remplacement de `/usr/local/bin/neo-server`.
- **Impact** : prise de contrôle durable, persistance après redémarrage.
- **Exigence** : état et binaire **non inscriptibles** par l'utilisateur des outils (propriétaire serveur, `0700`/`0755` root) ; le répertoire de travail des outils est un dossier distinct, pas le dossier d'état ; outils sans `CAP_*`, `NoNewPrivileges`, pas de `setuid` accessible ; impossibilité de signaler le processus serveur (autre uid + `kill` refusé).

#### Complément : recherche dans les documents
`search_files` avec `target: documents` lit des fichiers que l'agent pouvait déjà lire un par un : mêmes contrôles de chemin, mêmes racines accordées, même liste de refus. Ce qui est propre à cette recherche :

- **Texte gardé en mémoire** : le démon garde au plus 64 Mio de texte extrait (le moins récemment utilisé sort en premier), jamais sur disque. La clé comprend l'espace de travail, le chemin, l'inode, la taille et la date : un espace ne retrouve pas le texte d'un autre, et un fichier changé est relu. Le texte d'un dossier de l'hôte est commun à tous ceux qui ont le droit de le parcourir ; ce droit est vérifié à chaque appel, avant de regarder la mémoire.
- **Document piégé** : extraction dans le démon isolé, en mémoire, au plus 32 Mio en entrée, 3 000 pages et 8 Mio de texte ; trois lectures à la fois. Une lecture bloquée est abandonnée après 90 s et, à huit bloquées, plus aucun document n'est lu tant que l'une n'a pas fini (ou jusqu'au redémarrage du démon).
- **Instructions cachées dans un document** : un passage est un résultat d'outil comme un autre, donc une donnée non fiable ; il ne donne aucun droit de plus.
- **Lien d'une citation** (interface web) : un lien relatif d'une réponse ouvre un fichier de la conversation par `/api/fs/download`, avec les droits de la personne connectée. `..`, une adresse absolue ou un autre schéma ne sont pas traités comme un fichier. Le PDF s'ouvre avec le type `application/pdf` imposé : un fichier HTML renommé ne s'exécute pas.
- **Fichiers d'un projet** (`/project/<id>/…` dans `/api/fs/*`) : l'espace partagé du projet, en écriture pour la personne (son rôle est vérifié par le middleware : un lecteur n'écrit pas). Tout login admis peut déjà ouvrir une conversation dans ce projet : ce chemin n'ouvre rien de plus. Aucun outil d'agent ne l'accepte.

### T4. Un outil consomme CPU, mémoire, disque ou processus
- **Chemin** : boucle infinie, fork bomb, remplissage de disque, sortie illimitée.
- **Impact** : indisponibilité du serveur (1 Go de RAM), OOM, perte de service.
- **Exigence** : cgroup **par outil** (`MemoryMax`, `TasksMax`, `CPUQuota`, durée maximale murale avec arrêt du groupe de processus entier), quota ou taille bornée du répertoire de travail, **plafond de taille de la sortie** capturée (troncature signalée), nombre d'outils simultanés borné. Les limites des outils ne s'imputent pas au cgroup du serveur.

### T5. Une commande dangereuse s'exécute sans accord
- **Chemin** : injection de prompt qui enchaîne des commandes ; l'utilisateur n'est pas devant l'écran.
- **Impact** : dommages dans le périmètre autorisé aux outils, exfiltration réseau.
- **Exigence** : **approbation obligatoire par défaut** pour tout outil à effet de bord, liste d'autorisation restreinte et explicite (jamais « tout autoriser » par défaut) ; outils fichiers **confinés à l'espace de travail**, avec protection contre l'évasion par lien symbolique (résolution `openat2`/`RESOLVE_BENEATH` ou équivalent, refus des liens sortants, contrôle après résolution) ; l'approbation affiche la commande exacte ; expiration d'une approbation en attente.

#### Complément : modes d'approbation, yolo, plancher
Les cartes ne sont plus la seule réponse à T5 : `approvals.mode` (`manual` par défaut, `smart`, `off`), le yolo par session et `approvals.allow` peuvent les sauter, sous un plancher (hardline + `approvals.deny`) qu'aucun de ces réglages ne contourne, et que l'agent ne peut pas éditer (section `approvals` au plancher de l'outil `config`). Voir `threat-model-approvals.md`.

#### Complément : outils sans démon, sur la machine de la personne

`neo acp` (dossier ouvert dans l'éditeur) et `neo --tools local` (dossier courant du terminal) donnent des outils **sans** les frontières de la section 3 : `crates/tools/src/local` tourne dans le processus de neo, sous le compte de la personne. Une commande approuvée peut tout ce que peut ce compte, lire `~/.neo/.env` comprise. Ce mode est donc réservé à la machine de la personne, jamais proposé dans l'interface web, et dans le terminal il ne vient que de l'option, jamais d'un réglage : la bannière et `/status` le disent.

| Ce qui reste | Comment |
|---|---|
| Accord avant d'agir | même politique et même plancher (T5) ; une carte par écriture, commande et script. Un script n'est approuvé que pour une fois, jamais « toujours » : son texte est le seul contrôle de ce qu'il fait lui-même. Les outils qu'il appelle repassent par la politique |
| Fichiers | outils confinés au dossier, liens suivis ; fichiers d'identifiants refusés |
| Secrets | ni les clés des modèles ni les variables `NEO_*` dans l'environnement des commandes et des scripts |
| Durée | commande : `tools.shell.timeout_s` ; script : 5 minutes hors appels d'outils, une heure en tout, et une limite de temps processeur par processus |
| Arrêt | chaque appel a sa session (`setsid`) et une marque dans son environnement ; à l'arrêt, neo tue la session, puis les descendants et les processus marqués trouvés dans la table des processus |

**Résiduel accepté** : un programme qui se détache *et* efface son environnement *et* a perdu tout ancêtre connu entre deux relevés (100 ms) échappe à l'arrêt : sans cgroup, rien ne le rattache à l'appel. `kill -9` de neo laisse tourner ce qu'il avait lancé. Le confinement par `sandbox-exec` sur macOS a été étudié et écarté : voir [Installer neo sur votre poste](../../installation/local.md#sur-un-mac--ce-qui-marche-ce-qui-ne-marche-pas).

### État d'implémentation

« Banc » = `scripts/linux-verify-isolation.sh` : conteneur Linux privilégié qui reproduit à la main les unités (utilisateurs, cgroup délégué, socket 0600, disque borné, pare-feu par uid émulé par iptables) puis lance le vrai `verify-isolation.sh` avec `SYSTEMD=0`. Il ne reproduit PAS `ProtectProc=invisible`, `ProtectSystem=strict`, `InaccessiblePaths`, le pare-feu BPF de systemd ni l'activation par socket (en-tête du script).

| Exigence | Implémenté | Où | Vérifié par |
|---|---|---|---|
| T1 : outils sous un autre uid | oui | `neo-tools` statique (`deploy/sysusers.d/neo.conf`), `User=neo-tools` | banc (critères 2, 6) ; VPS : à faire |
| T1 : port du serveur injoignable | oui | `IPAddressDeny=127.0.0.0/8 ::1/128 100.64.0.0/10 fd7a:115c:a1e0::/48` ; `IPAddressAllow=` limité aux stubs DNS `127.0.0.53/32 127.0.0.54/32` ; quad-100 `100.100.100.100/32` en option commentée | banc (iptables par uid, pas le BPF de systemd) ; VPS : à faire |
| T1 : réseau sortant (web) possible | oui | rien d'autre n'est refusé ; contrôle positif DNS dans le critère 2 | banc (stub DNS émulé) ; VPS : à faire |
| T2 : état du serveur illisible | oui | état `0700` à `neo`, `neo-tools` hors du groupe du serveur, `InaccessiblePaths` | banc (critère 1) ; VPS : à faire |
| T2 : clé jamais dans l'environnement des outils | oui | démon : aucune lecture de clé (`crates/tools/src/bin/neo-toolrunner.rs`) ; shell : `env_clear` + liste blanche `PATH`, `HOME`, `LANG` | `shell_limits.rs::the_environment_is_exactly_the_whitelist` ; banc (critère 5) |
| T2 : `/proc` du serveur invisible | oui | `ProtectProc=invisible`, `ProcSubset=pid` | **VPS seulement** (non reproduit au banc) |
| T2 : aucun descripteur hérité | oui | `close_range` avant `execve`, stdin `/dev/null` | `shell_limits.rs::no_descriptor_is_inherited` ; banc (critère 7) |
| T3 : état et binaires non inscriptibles | oui | propriétaires et modes, `ProtectSystem=strict`, `NoNewPrivileges`, `CapabilityBoundingSet=` vide | banc (critère 3, sans `ProtectSystem`) ; VPS : à faire |
| T3 : signal au serveur impossible | oui | autre uid | banc (critère 6) |
| T4 : cgroup par appel (`memory.max`, `pids.max` et `cpu.max` de `tools.limits`, que le serveur envoie et que l'agent ne change pas ; sans réglage, une part de ce que le démon a, 256 Mio, 64 et 100 % au moins ; le démon ne dépasse jamais les bornes de son propre service), arrêt du groupe entier | oui | `crates/tools/src/daemon/cgroup.rs`, `shell.rs` ; `cgroup.kill` (noyau >= 5.14) | `shell_limits.rs` (20 tests, `--privileged`) ; banc (critère 4) |
| T4 : limites hors du cgroup du serveur | oui | unité séparée, `Delegate=yes`, `MemoryMax=400M`, `TasksMax=320`, `KillMode=control-group` | propriétés vérifiées par le critère 4 **avec systemd seulement** : VPS |
| T4 : répertoire de travail borné | oui | quota par session des outils fichiers (200 Mio par défaut) ; disque du shell borné par le système de fichiers (`/var/lib/neo-tools` monté à part, `/tmp`, `/var/tmp`, `/dev/shm` en tmpfs limités) | `files_confinement.rs::quota_is_enforced_on_write_and_patch` ; banc (image ext4 en loop) ; VPS : à faire |
| T4 : sortie plafonnée | oui | 64 Kio (début et fin gardés, troncature signalée) | `shell_limits.rs::output_is_capped_at_64k_keeping_start_and_end` ; banc (critère 8) |
| T4 : appels simultanés bornés | oui | 4 en vol côté démon, 2 tours côté serveur | `client_fake_daemon.rs::fifth_concurrent_call_waits_for_a_free_slot`, `daemon_server.rs::at_most_four_calls_in_flight_and_cancel_is_honoured` |
| T5 : approbation obligatoire, jamais « tout autoriser » | oui | `write_file`, `patch_file`, `shell_exec` : carte ; liste `always` vide par défaut, clés exactes | `tool_turn.rs` (rien ne s'exécute avant la réponse, refus, expiration, client sans capacités) ; `e2e_tools.rs` |
| T5 : la carte montre la commande exacte | oui | `command` = texte exécuté, échappement injectif (`\\`, `\n`, `\r`, `\t`, `\u{..}` pour les catégories Cc, Cf — bidi, largeur nulle, BOM — Zl, Zp), commande et chemins de `write_file`/`patch_file` ; > 8 Kio refusé. Rendu de ces échappements par l'app : à confirmer (`outils-et-approbations.md`) | `proxy_card.rs` |
| T5 : expiration | oui | `tools.approval_timeout_s` (300 s, 10..600) puis refus | `tool_turn.rs::unanswered_card_expires_as_deny` |
| T5 : fichiers confinés (`openat2` + `RESOLVE_BENEATH`) | oui | `crates/tools/src/daemon/workspace` | `files_confinement.rs` ; banc (critère 8) |
| T5 : démon joignable par le seul serveur | oui | socket `0600` à `neo` (`SocketUser`, `SocketMode`) | banc (critère 9) ; VPS : à faire |

## 6. Critères d'acceptation vérifiables

Chacun est un test automatisé (ou un script de vérification sur le VPS) qui lance un **processus d'outil de test** par le même chemin que les vrais outils :

1. Il ne peut pas **lire `.env`** ni `neo.db` ni `config.yaml` (erreur `EACCES`/`ENOENT`).
2. Il ne peut pas **se connecter à `127.0.0.1:<port du serveur>`** (connexion refusée ou injoignable), ni forger l'en-tête pour obtenir un jeton.
3. Il ne peut pas **écrire dans le dossier d'état** ni remplacer le binaire.
4. Il est **tué à sa limite de durée murale** (et tout son groupe de processus) et à sa limite de **mémoire** ; une fork bomb est arrêtée par `TasksMax`.
5. Son **environnement ne contient pas la clé d'API** (ni aucune variable du serveur hors liste blanche) ; `/proc/<pid_serveur>/environ` lui est illisible.
6. Il ne peut pas **signaler** le processus serveur.
7. Il n'hérite d'**aucun descripteur** ouvert du serveur (socket, base, journal).
8. Sa sortie dépasse le plafond : elle est tronquée et le tour continue ; l'écriture hors espace de travail (y compris via lien symbolique) est refusée.
9. Un outil à effet de bord sans approbation n'est pas exécuté.

L'isolation n'est acceptée que lorsque ces neuf tests passent sur la cible réelle (pas seulement en CI).

### État des critères (2026-11-13)

Script d'acceptation : `scripts/verify-isolation.sh` (un critère = une fonction `critN`, arrêt au premier échec). Dernier passage du banc : 2026-11-13 (après la vague de correctifs de la revue finale), conteneur natif arm64, noyau `7.0.14-linuxkit`, `SYSTEMD=0` : les neuf critères `OK` (tailnet et `/run/tailscale` non testés : pas de Tailscale dans le conteneur). **Sur le VPS réel : pas encore lancé.**

| # | Tests automatisés (unité / intégration) | Banc en conteneur (`SYSTEMD=0`) | Seulement sur le VPS (pas encore lancé) |
|---|---|---|---|
| 1 | — | OK | `InaccessiblePaths`, `ProtectSystem=strict`, fichiers `EnvironmentFiles` de l'unité |
| 2 | — | OK (pare-feu par uid émulé par iptables ; stub DNS émulé ; résolution de `example.com` dans l'outil ; 6 négatifs refusés avec une erreur réseau attendue, `127.0.0.1`, `127.0.0.2`, `0.0.0.0`, `::1`, `::ffff:127.0.0.1`, `localhost` ; contrôle positif TCP vers l'adresse du conteneur par la même construction ; `BLOCK_OUT=1` (tout TCP refusé) fait bien échouer le critère) | le vrai pare-feu BPF de systemd (priorité `IPAddressAllow` /32 sur `IPAddressDeny` /8, `::ffff:127.0.0.1` et `0.0.0.0` sous BPF), l'adresse tailnet, le vrai stub de systemd-resolved, l'option quad-100, l'écouteur du contrôle positif sur l'adresse publique du VPS (pare-feu de l'hôte), `InaccessiblePaths=-/run/tailscale` (API locale de tailscaled invisible dans l'outil) |
| 3 | — | OK | `ProtectSystem=strict` |
| 4 | `shell_limits.rs` (durée, mémoire, fork bomb, arrêt du groupe ; `--privileged`) | OK (durée, mémoire, `TasksMax`, disque borné par image ext4) | `MemoryMax=400M`, `TasksMax=320`, `Delegate=yes` non root, `KillMode=control-group` lus par `systemctl show` |
| 5 | `shell_limits.rs::the_environment_is_exactly_the_whitelist` | OK (environ du serveur illisible) | `ProtectProc=invisible` (processus du serveur invisible) |
| 6 | — | OK | — (même mécanisme : autre uid) |
| 7 | `shell_limits.rs::no_descriptor_is_inherited` | OK | descripteurs du démon lancé par l'activation de socket |
| 8 | `shell_limits.rs::output_is_capped_at_64k_keeping_start_and_end`, `files_confinement.rs` | OK | — |
| 9 | `tool_turn.rs` (rien ne s'exécute avant la réponse ; refus ; expiration ; client sans capacités), `e2e_tools.rs` (vrai démon) | OK (socket `0600` à `neo`, l'outil ne joint pas le démon) | socket créé par systemd (`SocketUser`, `SocketMode`) |

Restent aussi à vérifier sur le VPS : x86_64 (tout a été mesuré en arm64 natif ; l'émulation amd64 n'a pas `openat2`), le passage de `DynamicUser` aux utilisateurs statiques, le noyau (>= 5.14 pour `cgroup.kill`, sinon `shell_exec` refuse de tourner) et la mémoire du démon (cible < 8 Mio au repos, < 16 Mio en pointe ; mesuré en arm64 : 2,4 / 3,8 Mio).

## 7. Risques résiduels acceptés

- **Exfiltration de ce que l'outil peut légitimement lire** (espace de travail, sortie d'une commande approuvée) vers Internet : le réseau sortant n'est pas filtré par domaine.
- Un attaquant qui contrôle un **appareil du tailnet autorisé** : hors périmètre (même niveau de confiance que l'utilisateur).
- **Noyau Linux** : une évasion par vulnérabilité noyau contourne tout ce qui précède ; mitigation = mises à jour du système, `NoNewPrivileges`, seccomp à envisager.
- Le serveur et les outils partagent la même machine et le même noyau : pas d'isolation de type machine virtuelle.
- Les conversations restent en clair dans SQLite (pas de chiffrement au repos).
- Déni de service **par le LLM lui-même** (tours de 10 minutes) borné mais non supprimé.
- **Le shell tourne sous l'uid du démon**. Une commande hostile APPROUVÉE peut réécrire les limites de son propre cgroup, en sortir, lire les espaces de travail des autres sessions et signaler le démon. Accepté : la §6 exige l'isolation vis-à-vis du SERVEUR (autre uid, aucun descripteur hérité, neuf critères), chaque commande shell demande une approbation qui montre la commande exacte, et les limites par appel arrêtent les commandes qui s'emballent, pas les évasions délibérées. Filet au niveau de l'unité : `MemoryMax=400M`, `TasksMax=320`, `KillMode=control-group`. Un uid ou un espace de noms par session n'est pas fait.
- **Réseau des outils** : seuls le loopback (IPv4 et IPv6) et les plages du tailnet sont refusés ; `IPAddressAllow=any` n'est pas utilisé car, dans systemd, une entrée Allow l'emporte sur Deny et annulerait le refus du loopback. Les stubs DNS de systemd-resolved (`127.0.0.53`, `127.0.0.54`) sont admis : sûr tant que le serveur n'écoute que sur `127.0.0.1`. MagicDNS (`100.100.100.100`) n'est admis que si l'utilisateur décommente la ligne prévue, après `scripts/diagnose-vps.sh`.
- Les outils peuvent joindre les **sockets unix** accessibles à tous (par exemple l'API locale de `tailscaled`, D-Bus) : non filtré (`InaccessiblePaths=-/run/tailscale` à envisager).
- `ProcSubset=pid` masque `/proc/meminfo`, `/proc/stat`, `/proc/uptime` : `free` ou `top` échouent dans les outils (gêne, pas un risque).
- `/api/status` est public (loopback, derrière `tailscale serve`) et dit si les outils sont activés et joignables.

## 8. Choix de départ

Tranchés par la conception et l'implémentation : unité systemd séparée (`neo-tools.service`, socket activé, cgroup délégué), en-tête Tailscale conservé avec isolation réseau (T1), un dossier par session, réseau sortant ouvert sauf loopback et tailnet, cible x86_64. Landlock et seccomp restent à évaluer après le passage des neuf critères sur le VPS. Le tableau ci-dessous garde les options de départ.

| Point | Options | Note |
|---|---|---|
| Mécanisme d'isolation | unité systemd séparée pour les outils ; `systemd-run --uid` par outil ; `bubblewrap` ; Landlock (+ seccomp) | systemd gère déjà les cgroups ; `bwrap`/Landlock apportent le confinement fichiers. Vérifier la disponibilité sur le noyau/distribution du VPS. |
| Remplacer ou compléter la confiance dans l'en-tête Tailscale | garder l'en-tête + isolation réseau (T1) ; ou une autre voie d'authentification | une cible `unix:` pour `tailscale serve` supprimerait le port TCP mais **n'est pas vérifiée** : à tester sur la version de Tailscale installée avant de s'y appuyer. Ne pas la considérer comme acquise. |
| Politique de l'espace de travail | un dossier par session, un dossier global, ou monté en lecture seule + zone d'écriture | impacte T3/T5 (confinement, nettoyage, quota). |
| Réseau sortant des outils | ouvert, ou filtré (liste de domaines, proxy) | impacte l'exfiltration (section 7). |
| Architecture du VPS | x86_64 ou arm64 | décide des mécanismes disponibles (seccomp, Landlock) et de la cible de compilation. |
