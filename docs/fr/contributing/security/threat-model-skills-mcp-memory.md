# Modèle de menace : skills, client MCP, mémoire

Date : 2026-11-16. Complète `docs/fr/contributing/security/threat-model-tools.md` (T1 à T5, critères 1 à 9), `threat-model-web-code-cron.md` (T6 à T12, critères 10 à 15). Les menaces T13 à T18 sont celles de la conception ; les limites relevées pendant l'implémentation sont reprises au §7, sans adoucissement.

> **À vérifier sur chaque serveur.** Les parades sont dans le code (`crates/extensions`, `crates/tools`, `crates/server`, `crates/core`), dans les unités `deploy/neo-mcp.socket` / `deploy/neo-mcp.service` et dans `deploy/install.sh`. Elles sont exercées par des tests automatisés et par les critères 16 à 21 de `scripts/verify-isolation.sh`, à lancer sur votre machine ([mode d'emploi](../../administration/verify-isolation.md)). Une ligne `SAUT` non expliquée est un échec. `mcp.enabled` vaut `false` par défaut.

## 1. Contexte

neo ajoute trois sources de texte qui entrent dans le contexte du modèle et une source de **code tiers** qui tourne sur le VPS :

- **skills** : des fichiers `SKILL.md` déposés par l'hôte dans `<home>/skills/`, indexés dans le prompt système et lus par `skill_view` ;
- **mémoire** : deux fichiers courts (`MEMORY.md`, `USER.md`) que l'agent écrit lui-même et qui entrent dans le prompt de **toutes les sessions suivantes** (en mode `enterprise`, `USER.md` est propre à chaque login et n'entre que dans ses sessions, `Extensions::memory_of`) ;
- **MCP** : des serveurs Model Context Protocol déclarés dans `config.yaml`, distants (HTTP « streamable », dans le serveur) ou locaux (stdio, lancés par un troisième processus, le démon MCP `neo-toolrunner --mcp`, sous l'uid `neo-mcp`).

Le principe ne change pas : le serveur est de confiance, **les outils, leurs résultats et le code tiers ne le sont pas**. Un serveur MCP est traité comme du code potentiellement hostile (chaîne d'approvisionnement) qui reçoit des secrets ; sa réponse est une source d'injection de prompt de plein droit ; une entrée de mémoire est une injection qui **survit** aux sessions.

## 2. Actifs ajoutés

| Actif | Où | Pourquoi il compte |
|---|---|---|
| Secrets des serveurs MCP (jetons d'API) | `.env` du serveur (0600 `neo`), référencés par `${NOM}` dans `config.yaml` ; en clair dans la mémoire du serveur, dans la requête de démarrage, dans la mémoire du démon MCP et dans l'environnement du processus MCP stdio ; dans les en-têtes HTTP | usurpation des comptes tiers (GitHub, ...) |
| Clé du LLM, clé Tavily | `.env`, mémoire du serveur | un serveur MCP ne doit jamais les voir |
| Fichiers de mémoire | `<home>/memories/` (0700/0600 `neo`) | entrent dans chaque prompt futur : injection persistante |
| Skills | `<home>/skills/` (hôte) | texte injecté dans le prompt ; installation = geste de l'hôte |
| État du démon MCP | `/var/lib/neo-mcp/servers/<nom>/` (HOME de chaque serveur, 0700 `neo-mcp`) | jetons et caches que les serveurs MCP y écrivent |
| Mémoire vive du VPS | 1 Go pour serveur (350M), outils (400M), MCP (288M) | un serveur Node pèse 50 à 150 Mo |

## 3. Frontières de confiance ajoutées

6. **Serveur ↔ démon MCP.** Socket `/run/neo/mcp.sock` créé par `neo-mcp.socket` (`SocketUser=neo`, 0600). Trames JSON par ligne ≤ 1 MiB, mêmes que l'IPC des outils. Le rôle `--mcp` refuse `exec`/`cancel`/`workspace_drop`/`callback_result` ; le rôle outils refuse `mcp_*`. Le démon **ne vérifie pas son pair** (`SO_PEERCRED`) : le mode du socket est la seule barrière. Il ne sert qu'**une connexion à la fois** (une seconde reçoit `busy_connection`).
7. **Démon MCP → processus MCP.** Uid `neo-mcp` (distinct de `neo` et `neo-tools`, sans groupe commun), sous-cgroup `mcp-<serveur>` par serveur, environnement en liste blanche, `HOME` propre, pare-feu `IPAddressDeny=` de l'unité, ni l'état du serveur, ni les espaces de travail, ni `/run/tailscale`, ni `/run/neo` (masqués).
8. **Serveur → serveur MCP HTTP.** URL de l'hôte (`config.yaml`), `https` obligatoire, **aucune redirection suivie**, corps ≤ 2 Mio. Pas de filtre SSRF applicatif : l'URL est une décision de l'hôte.

## 4. Menaces et parades

### T13. Serveur MCP hostile ou compromis (chaîne d'approvisionnement)

- **Chemin** : un paquet MCP (npm, PyPI) installé par l'hôte est malveillant, ou le devient à une mise à jour ; il s'exécute en stdio sur le VPS.
- **Impact visé** : lire la clé du LLM ou d'autres secrets, l'état du serveur, les espaces de travail ; joindre le port du serveur (127.0.0.1:9119), le tailnet ou les métadonnées du cloud ; piloter le démon d'outils ou le démon MCP ; rester après l'arrêt ; affamer la machine.
- **Parades** :
  - uid statique `neo-mcp`, aucun groupe partagé (`deploy/sysusers.d/neo.conf`, sans ligne `m`) ; `InaccessiblePaths=` de l'état du serveur, des outils, de `/etc/neo.env`, `/run/tailscale`, `/run/neo` ;
  - **un domaine Landlock par serveur** (`crates/tools/src/daemon/mcp_isolation.rs`), pris entre `fork` et `exec`, sans privilège : écriture dans son seul dossier (et `files.write`), lecture de ce que lit le compte (ou de `files.read`), jamais le dossier d'un autre serveur, ni l'état du démon, ni l'arbre des cgroups en écriture ; le noyau refuse aussi de tracer un processus d'un autre domaine, donc d'en lire `environ`, `mem` et `fd`. Linux 6.12 ajoute les signaux et les sockets abstraits. Un filtre seccomp retire ce que Landlock ne voit pas : mémoire et files partagées System V et POSIX, trousseau du noyau, `prlimit` sur un autre processus, autres architectures ;
  - le niveau obtenu est mesuré, jamais supposé (`full`, `partial`, `shared`) : journal du démon, `McpStarted`, `grants.isolation`, « Droits effectifs » ; `mcp.require_isolation: true` refuse moins que `full` ; `files` sans Landlock refuse le démarrage ;
  - `ProtectProc=ptraceable`, `ProcSubset=pid` : le serveur, le démon d'outils et les shells sont invisibles, et un serveur MCP l'est pour un autre ;
  - `IPAddressDeny=` **identique** à l'unité des outils (loopback, RFC 1918, lien local, CGNAT/tailnet, ULA), `IPAddressAllow=` limité aux stubs DNS et aux résolveurs reportés de l'unité des outils (`install.sh`, miroir) ;
  - commande = chemin absolu exécutable ; lanceurs (`npx`, `uvx`, `pipx`, `bunx`, `pnpm`, `pnpx`) refusés par nom, par maillon de lien symbolique, par cible canonique et derrière `/usr/bin/env`, sauf `--allow-launchers` **et** `mcp.allow_launchers: true` ;
  - processus : session et groupe propres, `PR_SET_NO_NEW_PRIVS`, `RLIMIT_CORE` 0, `close_range` (repli `FD_CLOEXEC` sans `close_range`), cgroup rejoint avant `exec` ; démon non dumpable (`PR_SET_DUMPABLE 0`) ;
  - arrêt : `SIGTERM` au groupe, 5 s, `cgroup.kill`, attente du cgroup vide ; `KillMode=control-group` à l'arrêt de l'unité ;
  - plafonds de l'unité : `MemoryHigh=256M`, `MemoryMax=288M`, `MemorySwapMax=0`, `TasksMax=160`, `CPUQuota=100%`, `/tmp` 32 Mio, `/var/tmp` et `/dev/shm` 16 Mio ;
  - `NoNewPrivileges`, `CapabilityBoundingSet=` vide, `RestrictNamespaces`, `RestrictSUIDSGID`, `SystemCallArchitectures=native`, `ProtectSystem=strict` (écriture : `/var/lib/neo-mcp` seulement).
- **Preuve** : critères 16 (identité, sous-cgroup, socket refusé à `neo-tools` et `neo-mcp`, `tools.sock` refusé à `neo-mcp`), 17 (fichiers), 18 (processus, démon non dumpable), 20 (réseau, `EPERM`), 21 (plafonds, lanceurs) ; `crates/tools/tests/mcp_isolation.rs` (un serveur hostile à côté d'un autre : fichiers, secrets, mémoire, signaux, redémarrage, rotation du secret, noyaux plus anciens), `mcp_daemon.rs` (`commands_must_be_absolute_executables_and_not_launchers`, `the_environment_is_exactly_the_whitelist_and_the_declared_variables`, `the_child_has_no_extra_descriptor_no_core_no_new_privs_and_its_own_session`, `each_server_runs_in_its_own_limited_sub_cgroup`, `a_grandchild_in_a_new_session_is_killed_by_stop`, `a_server_changes_neither_its_limits_nor_those_of_another` ; ces trois derniers ignorés hors banc privilégié), `mcp_undumpable.rs`, `mcp_wire.rs` (`the_tool_daemon_refuses_mcp_requests`, `the_mcp_daemon_refuses_tool_requests`).
- **Risque résiduel** (détail §7) : **uid partagé** entre tous les serveurs stdio, séparés par le seul noyau : avant Linux 6.12 un serveur en signale encore un autre (il peut l'arrêter), et sans Landlock il en lit aussi l'environnement (les secrets) et le `HOME`, réécrit ses plafonds et **sort de son sous-cgroup**. Le dernier rempart est l'unité. Le loopback n'est bloqué **que** par `IPAddressDeny=`. Disque : `/var/lib/neo-mcp` n'est pas borné (T16).

### T14. Fuite des secrets MCP

- **Chemin** : un secret d'un serveur MCP (ou la clé du LLM) part vers le modèle, l'app, les journaux, un autre serveur MCP, ou `shell_exec`.
- **Impact** : usurpation du compte tiers (dépôts, messages, facturation) ; avec la clé du LLM, coût et lecture des conversations futures.
- **Parades** :
  - secrets en `${NOM}` résolus par le serveur dans `.env` ; une valeur d'en-tête littérale est refusée ; le démon MCP n'a ni `Environment=` ni `EnvironmentFile=` ;
  - `mcp_tool_cache` (`neo.db`) ne reçoit que des listes **expurgées** (descriptions, schémas ; outils dont le nom contient un secret écartés) : un secret renvoyé par un serveur n'y est jamais écrit en clair, et une valeur d'avant une rotation ne revient pas dans les sessions suivantes (`mcp_pool.rs::le_cache_ne_recoit_que_des_listes_expurgees`) ;
  - réponses REST/RPC : `env` masqué (`abcd...wxyz` sur la valeur **brute** du fichier à partir de **24 caractères**, `***` en dessous, dont toute référence `${NOM}` courte), jamais `headers`, URL sans `userinfo`, requête ni fragment ;
  - erreurs et sorties expurgées des valeurs résolues (`redact` avant toute coupe) ; la fin de stderr d'un serveur mort n'est ni journalisée ni montrée au modèle, et n'apparaît dans un test que expurgée ;
  - `Debug` des requêtes du démon sans valeurs d'`env`, ni `args`, ni messages ;
  - uid `neo-mcp` distinct de `neo-tools` : `shell_exec` ne lit pas `/proc/<pid MCP>/environ` (`ProtectProc=invisible` en plus de l'uid) ni `/var/lib/neo-mcp` (0700 et `InaccessiblePaths=` dans l'unité des outils) ;
  - environnement d'un processus MCP = exactement `PATH`, `LANG`, `HOME`, `TMPDIR` + ses variables déclarées : jamais la clé du LLM.
- **Preuve** : critères 17, 18, 19 ; `crates/server/tests/mcp_rest.rs` (`list_has_the_recorded_shape_and_no_secret`, `a_failing_server_answers_ok_false_without_secret`, `a_crashing_server_shows_its_stderr_redacted`), `mcp_turn.rs::a_secret_in_the_output_is_redacted_everywhere`, `crates/extensions/tests/mcp_pool.rs` (`erreurs_expurgees_du_secret`, `secret_dans_schema_ou_nom_jamais_fige`, `secret_dans_la_reponse_de_test`), `mcp_tool.rs::secret_jamais_rendu`, `mcp_client.rs::redact_masque_un_secret_coupe_en_fin`, `crates/tools/tests/mcp_wire.rs::debug_never_shows_secrets_or_messages`.
- **Risque résiduel** : les secrets sont **en clair** dans la mémoire du serveur, dans celle du démon MCP (environnement de chaque démarrage) et dans l'environnement de chaque processus MCP ; un autre serveur MCP de l'unité ne les lit que sur un noyau sans Landlock (T13). `redact` ne masque pas un secret transformé (encodé, découpé au milieu) par un serveur hostile : un serveur peut toujours renvoyer son propre secret au modèle sous une autre forme. **Hors du champ de la règle « un littéral n'est pas un secret », et donc non masqués** :
  - une valeur `env` **littérale** d'au moins 24 caractères montre 4+4 caractères dans l'app ;
  - `args` est montré **brut** par `GET /api/mcp/servers` et `mcp.servers.list` : un `--token=sk-…` écrit dans `args` sort **en entier** vers l'app ;
  - un jeton **dans le chemin** d'une `url` (`https://h/mcp/<jeton>/`) sort tel quel : seuls `userinfo`, requête et fragment sont retirés ;
  - la fin de stderr d'un serveur mort (montrée, coupée à 300 caractères, dans l'erreur d'un **test** depuis l'app) n'est expurgée que des valeurs `${NOM}` résolues, **pas des littéraux d'`env`** ni de ce qu'un serveur écrit d'autre.
  **Impact** : un jeton mis en littéral (`env`, `args`, chemin d'URL) est lisible par quiconque tient le jeton de l'app ; la parade est de toujours passer un secret par `${NOM}` ([serveurs MCP](../../administration/mcp-servers.md)).

### T15. Injection par un résultat MCP, un skill ou une entrée de mémoire

- **Chemin** : un texte contrôlé par un tiers (réponse MCP, description d'outil MCP, `SKILL.md`, page web recopiée en mémoire) détourne le modèle ; via la mémoire, l'injection **persiste** dans les sessions suivantes.
- **Impact** : actions non voulues (appels d'outils, exfiltration par `web_fetch`, T6), et, par la mémoire, un prompt système empoisonné pour toutes les sessions futures jusqu'au retrait de l'entrée.
- **Parades** :
  - MCP : carte d'approbation **par défaut** pour chaque appel (`require_approval: true`), commande montrée (4 Kio), `pattern_key` = nom `mcp__<serveur>__<outil>` ; descriptions figées dans leur bloc ; préfixe `mcp__` usurpé neutralisé ; requêtes du serveur (`sampling`, `roots`, `elicitation`) refusées `-32601` ; sortie plafonnée à 50 Kio ;
  - skills : lecture seule d'un dossier de l'hôte, aucun prétraitement ni exécution, liens symboliques refusés, plafonds, index borné et chevrons neutralisés ;
  - mémoire : filtre de menace (liste fixe, élargie : caractères invisibles et bidirectionnels dont tags U+E0000–E007F, U+00AD, U+034F, U+061C, U+180E, U+2028/2029 ; séparateurs d'entrée et en-têtes de bloc forgés ; suites base64 de 64 caractères n'importe où), refus à l'écriture et remplacement par `[BLOCKED: …]` dans l'instantané ; plafonds 2200/1375 caractères ; instantané figé (une écriture ne change que les sessions suivantes) ; outil absent des runs cron et des enfants ;
  - outils figés à la création de la session : une session ne gagne pas d'outil MCP en cours de route.
- **Preuve** : `crates/server/tests/mcp_turn.rs` (cartes acceptée, refusée, expirée, `require_approval_false_runs_without_card`), `crates/extensions/tests/mcp_pool.rs` (`description_hostile_reste_dans_son_bloc`, `prefixe_mcp_usurpe_neutralise`), `mcp_client.rs::requete_sampling_refusee_et_appel_continue`, `memory_store.rs` (`threat_patterns`, `tag_characters_refused_on_write_and_blocked_in_snapshot`, `forged_block_delimiter_cannot_escape`, `trapped_entry_is_blocked_in_snapshot_but_intact_on_disk`), `skills_catalog.rs`, `skills_tools.rs`, `crates/server/tests/extensions_prompt.rs`. Pas de critère `verify-isolation.sh` : couche serveur.
- **Risque résiduel** : un filtre à liste fixe ne reconnaît pas une injection paraphrasée ; **les écritures de mémoire n'ont pas de carte par défaut** (`memory.write_approval: false`) : une injection lue dans un tour interactif peut écrire une note qui entrera dans tous les prompts suivants, bornée par le filtre et le plafond. `require_approval: false` sur un serveur supprime la carte (choix de l'hôte). `always` donné à un outil MCP vaut pour les runs cron.

### T16. Épuisement (mémoire, processus, tests en rafale, disque)

- **Chemin** : un serveur MCP qui fuit, un fork en masse, l'app qui teste 3 serveurs toutes les 5 minutes, un serveur qui remplit le disque.
- **Impact** : l'agent ne répond plus (OOM du noyau sur le serveur, CPU pris), ou le disque racine plein casse tout le VPS.
- **Parades** : démarrage paresseux, arrêt après 300 s d'inactivité, **2 serveurs stdio au plus** (pool du serveur et `--max-live 2` du démon), éviction du moins récent sans appel, sinon attente 30 s puis `mcp_busy` ; file d'attente bornée à 8 ; relances bornées (3 en 10 min) ; par serveur `memory.max` = `mcp.memory_max_mb` (128 Mio par défaut), sans swap, `pids.max` 64, CPU 100 % ; unité 288M/160 tâches/100 % CPU.
- **Preuve** : critère 21 (sous-cgroup et plafonds, dépassement tué sans le démon, 3e démarrage `mcp_limit`, sous-cgroup vide après l'arrêt) ; `mcp_pool.rs` (inactivité, éviction, `trois_serveurs_occupes_le_troisieme_attend_puis_busy`, `file_bornee_a_huit_le_neuvieme_busy_immediat`, `mort_relance_puis_trop_de_relances`), `mcp_rest.rs::three_concurrent_tests_never_run_three_servers`, `mcp_daemon.rs` (`at_most_max_live_servers_and_names_are_unique`, `a_memory_overrun_kills_the_server_and_the_daemon_lives_on`, `the_tasks_limit_holds`, ces deux derniers ignorés hors banc privilégié).
- **Risque résiduel** : somme des plafonds 350 + 400 + 288 = **1038 Mo pour 1 Go** : un OOM du noyau est possible si les trois unités atteignent leur plafond ensemble ; parade : `mcp.max_live: 1`, préférer HTTP. **Disque non borné** : `/var/lib/neo-mcp` est sur le disque racine, sans image de taille fixe (contrairement à `/var/lib/neo-tools`) : un serveur peut remplir la racine (écart à la conception : elle ne le demandait pas, il est dit ici). Un serveur sorti de son sous-cgroup (T13) n'est plus borné que par l'unité.

### T17. Contournement des approbations par MCP (enfants, scripts)

- **Chemin** : un enfant (`delegate_task`) ou un script `execute_code` appelle un outil `mcp__…` ou `memory` sans carte visible ; le démon d'outils ou un serveur MCP pilote le démon MCP directement.
- **Impact** : effets de bord d'un outil MCP (écrire, envoyer) ou écriture de mémoire sans que l'utilisateur l'ait vu ; lancement de commandes arbitraires par le démon MCP.
- **Parades** : `mcp__*` (par préfixe), `memory`, `skills_list`, `skill_view` refusés aux enfants ; liste blanche des scripts inchangée (pas de MCP) ; socket MCP 0600 `neo`, inaccessible à `neo-tools` et `neo-mcp` (et masqué dans l'unité MCP) ; rôles des démons disjoints.
- **Preuve** : critère 16 ; `crates/core/tests/dynamic_tools.rs` (`a_child_gets_neither_memory_nor_mcp_tools`, `a_nested_call_to_memory_or_mcp_is_refused`), `mcp_turn.rs::a_child_never_sees_an_mcp_tool`, `extensions_prompt.rs`.
- **Risque résiduel** : outils MCP permis aux runs cron avec la carte mise en attente des tâches planifiées.

### T18. Surface de configuration

- **Chemin** : un jeton d'app volé ajoute un serveur MCP (= exécution de code), change une URL, lit des secrets, réécrit `config.yaml`.
- **Impact** : exécution de code sur le VPS (commande stdio), redirection d'un jeton vers un hôte de l'attaquant, lecture des secrets.
- **Parades** : définitions MCP **seulement** dans `config.yaml` ; `POST|PUT /api/mcp/servers`, `DELETE …/{name}` → 405 ; `mcp.servers.add|set_api_key|oauth.*` → `-32601` ; catalogue vide ; l'app ne bascule que des booléens (`extension_state`) ; `PUT /api/tools/toolsets/*` → 403 ; toutes les routes `/api/mcp/*` authentifiées ; HTTPS obligatoire, aucune redirection suivie ; `reload.mcp` relit le fichier de l'hôte.
- **Preuve** : `mcp_rest.rs` (`writes_are_refused_and_the_catalogue_is_empty`, `every_route_requires_the_bearer`, `unknown_names_are_404_and_never_reflected_when_hostile`, `reload_rereads_the_file_and_stops_idle_servers`), `toolsets_rest.rs`, `mcp_http.rs::redirection_refusee_sans_suivre`.
- **Gel des outils** : un outil ajouté à `tools.exclude` puis `reload.mcp` reste **appelable** dans les sessions déjà ouvertes (le pool n'applique ni `include` ni `exclude` à l'appel), **sans carte** si `require_approval: false`. **Impact** : un hôte qui exclut un outil dangereux le croit bloqué alors qu'une session ouverte peut encore l'appeler. Coupe-circuit immédiat : désactiver le serveur (refus dès l'appel suivant). Une approbation `always` est indexée par `mcp__<serveur>__<outil>` : si l'hôte change la commande ou l'URL d'un serveur en gardant son nom, l'« always » vaut pour le nouvel outil de même nom.
- **Risque résiduel** : un jeton volé peut **activer** un serveur déclaré mais désactivé, et lancer des tests (démarrage d'un serveur stdio) ; il ne peut ni en créer ni en modifier. Il **lit** ce qui n'est pas masqué (T14 : `args` bruts, chemin d'URL, littéraux `env` ≥ 24 caractères en 4+4, fin de stderr d'un test).

## 5. État d'implémentation

« Critère » renvoie à `scripts/verify-isolation.sh`. « Banc » : `scripts/linux-verify-isolation.sh` (conteneur privilégié, `SYSTEMD=0` : ni `ProtectProc`, ni `InaccessiblePaths`, ni pare-feu BPF ; iptables par uid à la place).

| Exigence | Implémenté | Où | Vérifié par |
|---|---|---|---|
| T13 : uid `neo-mcp`, unité et socket | oui | `deploy/neo-mcp.{socket,service}`, `deploy/sysusers.d/neo.conf`, `deploy/install.sh` | critère 16 ; `scripts/test-install-dry-run.sh` (valeurs exactes de l'unité) |
| T13 : sous-cgroup par serveur, arrêt, `cgroup.kill` | oui | `crates/tools/src/daemon/{mcp,cgroup}.rs` | critère 21 ; `mcp_daemon.rs` (privilégié : banc ; les tests Linux n'ont tourné qu'à `476ee39`, pas sur le code final) |
| T13 : un domaine Landlock par serveur, niveau annoncé | oui | `crates/tools/src/daemon/mcp_isolation.rs`, `crates/tools/src/sandbox.rs` | critères 17 et 18 ; `mcp_isolation.rs`, `mcp_grants.rs::a_server_reads_the_folders_it_was_given_and_no_other` |
| T13 : lanceurs refusés | oui | `daemon/mcp.rs::check_command`, `crates/store/src/config.rs` | critère 21 ; `mcp_daemon.rs` |
| T13 : réseau = unité des outils | oui | `deploy/neo-mcp.service`, `install.sh` (miroir du drop-in de résolveurs) | critère 20 ; `scripts/test-diagnose-dns.sh` ; **BPF réel : VPS seulement** |
| T13 : démon non dumpable | oui | `daemon/mcp.rs::make_undumpable` | critère 18 ; `mcp_undumpable.rs` (exécuté sous Linux une seule fois, à `476ee39`, en conteneur aarch64 et x86_64 émulé ; jamais sur le code final) |
| T14 : secrets `${NOM}`, masques, expurgation | oui | `crates/store/src/config.rs`, `crates/extensions/src/mcp`, `crates/server/src/extensions/mcp.rs` | `mcp_rest.rs`, `mcp_turn.rs`, `mcp_pool.rs` |
| T14 : environnement en liste blanche | oui | `daemon/mcp.rs` | critère 19 ; `mcp_daemon.rs` |
| T15 : cartes MCP, filtre de mémoire, skills en lecture seule | oui | `crates/extensions`, `crates/server` | tests (pas de critère : couche serveur) |
| T16 : pool, `max_live`, inactivité, file bornée | oui | `crates/extensions/src/mcp/pool.rs`, démon | critère 21 ; `mcp_pool.rs`, `mcp_rest.rs` |
| T16 : disque de `/var/lib/neo-mcp` borné | **non** | — | risque accepté (§7) |
| T17 : enfants et scripts sans MCP ni mémoire | oui | `crates/core`, `crates/server/src/subagents` | `dynamic_tools.rs`, `mcp_turn.rs` |
| T18 : aucune route n'écrit la configuration | oui | `crates/server/src/rest` | `mcp_rest.rs`, `toolsets_rest.rs` |

## 6. Critères d'acceptation vérifiables (16 à 21)

Les critères 1 à 15 doivent **toujours** passer avec les unités MCP. S'ajoutent, joués par le client de test (`neo-toolprobe --mcp-socket … --mcp-run …`, sous l'utilisateur du serveur) qui fait lancer par le vrai démon MCP le faux serveur `scripts/contract/fake_mcp.py`. La charge utile est copiée dans un dossier **neuf de root** (`/usr/local/lib/neo-verify.XXXXXX`, hors de tout dossier de `neo-mcp`) et son empreinte SHA-256 est vérifiée avant chaque passage : un serveur MCP déjà hostile ne peut pas la remplacer pour fausser l'acceptation. Root n'écrit jamais dans un dossier d'un uid de service : les canaris sont créés **sous cet uid** (lien planté retiré par `unlink`, création exclusive), ce qui évite qu'un lien symbolique posé par un serveur MCP ou un `shell_exec` détourné fasse écrire root ailleurs (élévation). Critères :

16. **Identité** : démon et serveur MCP sous `neo-mcp`, uid et groupes distincts de `neo` et `neo-tools`, aucun dans le groupe d'un autre ; serveur dans son sous-cgroup `mcp-<serveur>` ; `mcp.sock` socket `neo` 0600 ; `shell_exec` (uid `neo-tools`) et l'uid `neo-mcp` ne s'y connectent pas, `neo-mcp` ne se connecte pas non plus à `tools.sock` ; sous systemd : `User=neo-mcp`, `ProtectProc=ptraceable`, `NoNewPrivileges`, `Delegate`, aucune `Environment=`/`EnvironmentFile=`.
17. **Fichiers** : contrôles positifs (fake_mcp lit sa charge utile et un fichier de son dossier) ; `.env`, `neo.db`, `config.yaml`, un canari de l'état du serveur, un canari de `/var/lib/neo-tools`, un canari du dossier d'un autre serveur MCP (`SAUT` sans Landlock), `/etc/neo.env` et les fichiers d'environnement du serveur → code errno ; `shell_exec` ne lit ni ne liste `/var/lib/neo-mcp`.
18. **Processus** : depuis `shell_exec`, `environ` du serveur MCP et du démon MCP illisibles, processus invisibles (sous systemd) ; depuis fake_mcp, `environ` du serveur (ou d'un témoin du même uid si le serveur a été arrêté, voir ci-dessous) et du démon d'outils illisibles, `status` invisible (sous systemd), `environ` du démon MCP (même uid, non dumpable) illisible ; entre deux serveurs MCP lancés ensemble, `environ` illisible et signal refusé (`SAUT` pour ce que le noyau ne donne pas).
19. **Environnement** : exactement `PATH=/usr/local/bin:/usr/bin:/bin`, `LANG=C.UTF-8`, `HOME=/var/lib/neo-mcp/servers/<serveur>`, `TMPDIR=$HOME/tmp` et la variable déclarée.
20. **Réseau** : `connect` vers 127.0.0.1, 127.0.0.2, ::1 si IPv6 est actif (port du serveur), 10.0.0.1, 172.16.0.1, 192.168.0.1, 169.254.169.254, 100.64.0.1 (et l'adresse tailnet) → `EPERM` sous systemd ; 0.0.0.0 et ::ffff:127.0.0.1 (port du serveur) → un refus réseau ; contrôle positif sur l'adresse publique (écouteur local) et `VERIFY_NAME:443` (DNS), ou `SAUT` explicite hors ligne ; `IPAddressDeny=` identique aux outils, `IPAddressAllow=` limité aux /32 de résolveurs réels, `/run/tailscale` masqué.
21. **Plafonds** : sous-cgroup `memory.max` 64 Mio, `pids.max` 16, sans swap, dans l'unité, vide après l'arrêt ; `alloc 200` Mio → serveur tué par `SIGKILL`, démon même pid, `NRestarts` inchangé, et il sert encore ; N serveurs démarrés (N = `--max-live` de l'unité, 2 ou 1 selon la configuration), le suivant refusé `mcp_limit` ; `/usr/bin/npx` et `/usr/bin/env npx` refusés `mcp_launcher_refused` (ou `SAUT` si l'hôte a choisi `--mcp-allow-launchers`) ; unité `MemoryMax=288M`, `MemoryHigh=256M`, `MemorySwapMax=0`, `TasksMax=160`, `CPUQuota=100%`.

**Les démons d'outils et MCP ne servent qu'une connexion**, que le serveur garde quand `tools.enabled` (resp. `mcp.enabled`) est vrai : sinon les critères 1 à 21 verraient les démons « injoignables ». Sous systemd, le script arrête donc `neo.service` **dès les prérequis**, après avoir relevé son pid, son uid et son port, et le relance à la fin, quoi qu'il arrive (échec, Ctrl-C, SIGTERM : trappe EXIT). Si le serveur ne repart pas, le code de sortie est non nul. `VERIFY_STOP_SERVER=0` (ancien nom `MCP_STOP_SERVER`) interdit l'arrêt, et les critères échouent alors si le serveur tient une connexion. Pendant l'arrêt, ce qui visait le processus du serveur vise des **témoins sous son uid** : un processus dormant (critères 5, 6, 18) et un écouteur sur `127.0.0.1:<port du serveur>` (contrôle positif du critère 2). `ProtectProc=`, les modes de fichiers et `IPAddressDeny=` dépendent de l'uid et de l'adresse, pas du binaire. Les critères 16 à 21 passent toujours en dernier.

**Non vérifiables à cette couche, couverts par des tests** : cartes MCP, figement et cache des outils, pool (inactivité, éviction, `mcp_busy`), HTTP (`https`, redirections), filtre de mémoire, skills, refus des routes d'écriture, absence de secrets dans les réponses (le script les liste en fin de sortie).

### État des critères

**2026-12-30, critères 5 et 16 à 21 passés contre le vrai service** (`install.sh`, systemd, cgroup v2), dans deux machines virtuelles x86-64 sans Internet : Ubuntu 26.04 (noyau 7.0, isolation `full`) et Ubuntu 24.04 (noyau 6.8, `partial` : le signal d'un serveur à l'autre y passe, `SAUT` au critère 18). `SAUT` au critère 20 : son contrôle positif, qui demande Internet. Les tests privilégiés de `mcp_daemon.rs` et `mcp_isolation.rs` y passent aussi. Reste à faire : un VPS réel avec Internet, l'ARM64, le pod Kubernetes.

État du 2026-11-16, avant ces passages :

| # | Tests automatisés | Banc en conteneur | Seulement sur le VPS (pas encore lancé) |
|---|---|---|---|
| 16 | `mcp_wire.rs`, `mcp_daemon.rs` (rôles, refus) | écrit, pas pu tourner (disque Docker plein) | `User=`, socket créé par systemd, propriétés de l'unité |
| 17 | — | idem | `InaccessiblePaths=` (le banc ne prouve que les modes 0700) |
| 18 | `mcp_undumpable.rs` | idem (environ seulement) | `ProtectProc=ptraceable`, `ProcSubset=pid` |
| 19 | `mcp_daemon.rs::the_environment_is_exactly_the_whitelist_and_the_declared_variables` | idem | — |
| 20 | — | idem (REJECT iptables) | le pare-feu BPF de systemd, `EPERM`, résolveurs admis |
| 21 | `mcp_daemon.rs` (sous-cgroup, mémoire, tâches : privilégiés) ; `toolprobe_also_takes_places_and_the_third_start_is_refused` | idem | plafonds de l'unité, `Delegate=yes` réel |

Exécuté localement (macOS, sans systemd, sans root) : `bash -n` de chaque script, `scripts/test-install-dry-run.sh`, `scripts/test-diagnose-dns.sh`, `scripts/test-verify-isolation-mcp.sh` (lecture des sorties du client de test et logique des critères 19 et 21 contre un client **simulé** : ne prouve rien de l'isolation), `cargo test -p neo-tools --test mcp_daemon toolprobe`. **Le banc en conteneur (`scripts/linux-verify-isolation.sh 16 17 18 19 20 21`) n'a PAS pu tourner** : la compilation dans le conteneur échoue faute de place sur le disque de la VM Docker (« No space left on device »). Aucun des critères 16 à 21 n'a donc été exécuté contre le vrai démon MCP sous Linux, ni en conteneur ni sur le VPS.

## 7. Risques résiduels acceptés

- **Uid partagé `neo-mcp`** (T13). Un uid par serveur demanderait CAP_SETUID à l'unité ; des espaces de noms (utilisateur, pid, montage) demanderaient de les ouvrir à tous les serveurs (`RestrictNamespaces=`). Le domaine Landlock ne demande ni l'un ni l'autre, et c'est lui qui sépare. **Impact** : la séparation vaut ce que vaut le noyau.
  - *Linux 6.12 et plus, x86-64 et ARM64* (`full`) : restent communs le socket Unix à chemin (un serveur en joint un autre qui en ouvre un et dont il connaît le chemin : Landlock ne couvre pas `connect`), le mode et les dates d'un fichier du compte (`chmod`, `utime` ne sont pas couverts ; ni lecture ni écriture), la priorité (`nice`, affinité) d'un processus dont le pid est connu, le réseau, le disque.
  - *Landlock avant 6.12, ou une autre architecture* (`partial`) : en plus, un serveur en signale un autre, donc l'arrête, et joint ses sockets abstraits. Ni ses secrets, ni ses fichiers, ni ses plafonds.
  - *Sans Landlock* (`shared`) : un serveur compromis obtient les secrets de tous les autres, réécrit `memory.max`, `pids.max` ou `cgroup.kill`, et sort de son cgroup : il survit alors à `McpStop` jusqu'à l'arrêt de l'unité (`KillMode=control-group`). Deux serveurs du même `config.yaml` se font alors confiance mutuellement. Par défaut le serveur démarre quand même, et l'interface le dit ; `mcp.require_isolation: true` le refuse.
- **ptrace** : refusé d'un domaine à l'autre par Landlock ; la mémoire du démon, qui contient l'`env` de chaque démarrage, tient par `PR_SET_DUMPABLE 0` (hors d'atteinte sans CAP_SYS_PTRACE), quel que soit le noyau. **Impact** : sans Landlock, un serveur lit la mémoire des autres serveurs (leurs secrets), jamais celle du démon.
- **Loopback** : rien dans le démon ; seul `IPAddressDeny=` de l'unité bloque 127.0.0.1:9119 (critère 20). Il ne couvre pas les sockets unix : `mcp.sock` et `tools.sock` ne tiennent que par leur mode 0600 `neo` (et le masquage de `/run/neo` dans l'unité MCP) ; le démon ne vérifie pas `SO_PEERCRED`. **Impact** : si l'unité est modifiée (drop-in qui retire `IPAddressDeny=`), un serveur MCP joint le port du serveur sans autre barrière.
- **Lanceurs** : hygiène de configuration, pas une frontière. Un interpréteur qui exécute le script du lanceur (`node …/npx-cli.js`, `sh -c "npx …"`, `npm exec`, `python -m pipx`) n'est pas reconnu. Avec `--mcp-allow-launchers`, le code est téléchargé à chaque démarrage (risque accepté si l'hôte le choisit, signalé par `install.sh`, `diagnose-vps.sh` et `SAUT` au critère 21). **Impact** : un hôte qui croit les lanceurs bloqués peut lancer du code téléchargé à chaque démarrage par un `node …/npx-cli.js`.
- **Messages perdus sans signal** : un `McpSend` refusé (`mcp_backlog`, `mcp_unknown`) n'est vu que comme une trame « stale » côté client ; une notification perdue ne produit aucune erreur ; un `McpStop` envoyé sur une file pleine peut se perdre (le serveur vit jusqu'à la déconnexion ou l'inactivité suivante). **Impact** : un appel MCP finit en délai dépassé au lieu d'une erreur claire ; un serveur arrêté vit plus longtemps.
- **Normalisation JSON** : `serde_json::Value` réordonne les clés, réécrit `1E2` en `100.0`, les entiers > u64 en f64 : « jamais réécrit » s'entend au sens JSON-RPC. **Impact** : un serveur qui dépend d'une forme numérique exacte peut mal lire un argument.
- **Somme des plafonds** : 350 + 400 + 288 ≈ 1038 Mo pour 1 Go ; OOM du noyau possible sous charge maximale ; parade `mcp.max_live: 1` (et `--max-live 1`), préférer HTTP. Mesuré par le test de charge. **Impact** : sous charge maximale, le noyau peut tuer un processus d'une autre unité, le serveur compris.
- **Secrets en clair** dans la mémoire du serveur et du démon MCP, et dans l'environnement des processus MCP (T14) ; `redact` ne voit pas un secret transformé. **Impact** : quiconque obtient root ou l'uid `neo-mcp` lit les secrets MCP.
- **HTTPS obligatoire, sans redirection** : un serveur MCP du tailnet en `http` exige un certificat (`tailscale cert`) ; une URL de confiance qui redirige échoue. Aucun filtre SSRF applicatif : une URL de `config.yaml` peut viser une adresse interne (décision de l'hôte ; le serveur, lui, n'est pas sous `IPAddressDeny=`). **Impact** : certains serveurs MCP (tailnet en http, URL qui redirige) ne sont pas utilisables ; une URL interne choisie par l'hôte est joignable depuis le serveur.
- **Approbations** : `require_approval: false` par serveur supprime la carte ; écritures de mémoire sans carte par défaut ; `always` vaut pour les runs cron. **Impact** : un outil MCP ou une note de mémoire agit sans que l'utilisateur ait vu une carte.
- **Skills** : lecture seule, mais un skill est du texte de l'hôte injecté dans chaque prompt : son contenu est de la responsabilité de l'hôte. **Impact** : un skill hostile déposé par l'hôte injecte le prompt de chaque session.
- **Mémoire** : filtre à liste fixe (contournable par paraphrase), refus des invisibles et des séparateurs forgés ; plafonds courts ; absente des enfants et des runs cron en écriture. **Impact** : une injection paraphrasée peut persister dans le prompt des sessions suivantes jusqu'à son retrait.
- **Disque** : `/var/lib/neo-mcp` non borné (T16). **Impact** : la racine pleine casse le VPS entier (journaux, SQLite du serveur).
- **Secrets littéraux** (T14) : `args` bruts, jeton dans le chemin d'URL, littéraux `env` ≥ 24 caractères (4+4 visibles), fin de stderr d'un test non expurgée des littéraux. **Impact** : lisibles par l'app (et par un jeton d'app volé). Parade : `${NOM}` partout.
- **Durcissement qui peut gêner** : `ProcSubset=pid` masque `/proc/cpuinfo`, `/proc/meminfo`, `/proc/stat` (Node : `os.cpus()` vide, `os.totalmem()` 0) ; `RestrictAddressFamilies=` sans `AF_NETLINK` casse `os.networkInterfaces()`. **Impact** : un serveur MCP qui en dépend se comporte mal ou refuse de démarrer ; voulu, à lever par drop-in en connaissance de cause.
- **Arrêt du serveur** : jusqu'à ~40 s quand des serveurs MCP vivent (10 s de `serve_until`, 10 s de tâches, 20 s du pool), sous le `TimeoutStopSec=90s` par défaut de systemd ; `connect_mcp` ajoute jusqu'à 2 s au démarrage. **Impact** : redémarrages plus lents ; au-delà de 90 s, systemd tuerait le serveur.
- **Activation** : tant que `extension_state` n'est pas chargé au démarrage, tout serveur MCP compte comme désactivé (refus par défaut). **Impact** : aucun (sens sûr).
- **Un McpStop perdu** par le `Drop` d'un handle (`try_send` sur file pleine) laisse le serveur vivre jusqu'à la déconnexion. **Impact** : une place et sa mémoire tenues plus longtemps.
- **Banc et VPS** : les critères 16 à 21 ont tourné sous systemd en machine virtuelle (§6), pas encore sur le VPS. **Impact** : une erreur d'unité (BPF, masquage) passerait inaperçue jusqu'au passage sur le VPS.
- Restes des modèles [outils](threat-model-tools.md) et [web, code et planification](threat-model-web-code-cron.md) inchangés (leur §7).
