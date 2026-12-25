# Modèle de menace : commandes à identifiants (`cli_run`)

Complète le [modèle des outils](threat-model-tools.md) (T2 : un outil ne lit pas les secrets) et celui des [skills, de MCP et de la mémoire](threat-model-skills-mcp-memory.md). Mode d'emploi : `docs/administration/credential-commands.md`.

## 1. Actifs

- Les secrets des commandes déclarées (`GITHUB_TOKEN`…), dans `.env` (uid `neo`, 0600).
- Le périmètre des droits de ces jetons (dépôts, API) : c'est lui qui borne les dégâts d'une fuite.

## 2. Frontières

| Acteur | Peut | Ne peut pas |
|---|---|---|
| Modèle (et tout texte qui le pilote : prompts, fichiers, pages web) | nommer une commande déclarée et des arguments à préfixe autorisé, après approbation | lire un secret, écrire une ligne de shell, choisir le programme ou l'environnement |
| `shell_exec` (uid `neo-tools`) | tout ce que son confinement permet | voir l'environnement d'un `cli_run` (pas de processus concurrent, rien ne survit) |
| Serveur (uid `neo`) | lire `.env`, envoyer les secrets au démon à chaque appel | — (de confiance) |
| Démon d'outils (uid `neo-tools`) | lancer le programme confiné, expurger la sortie | choisir une autre politique que celle revérifiée |

## 3. Menaces

**T1 — Le modèle lit le jeton.** Via `env`, `echo`, `cat /proc/self/environ`, ou une sortie qui le cite.
Exigence : le secret n'est jamais dans l'environnement du shell ; les programmes qui afficheraient leur environnement
ne sont pas déclarables (`FORBIDDEN_PROGRAMS`) ; la sortie est expurgée deux fois (démon, serveur) avant le modèle,
le flux, la base et le fournisseur LLM. *Test* : `crates/server/tests/cli_run.rs::an_approved_call_…` (le démon factice
affiche le secret ; mutation vérifiée : sans l'expurgation serveur le test échoue).

**T2 — Un processus de même uid lit `/proc/<pid>/environ` du programme.** Exigence : un appel `cli_run` s'exécute seul
(porte d'exclusivité) et aucun processus ne survit à son appel. *Test* : `crates/tools/tests/cli_run.rs` (porte) ;
`shell_limits.rs::the_shell_never_sees_…` (banc privilégié, **non exécuté**).
Reste : un autre démon du même uid ne partage pas l'espace de noms ; seul `neo-tools` exécute des commandes.

**T3 — Injection d'arguments ou de commande.** Exigence : pas de shell, arguments en tableau, préfixes exacts mot à
mot, bornes (64 arguments de 4 Kio, sans NUL). *Test* : `cli_policy.rs`, `shell_limits.rs::arguments_are_never_interpreted…`
(**non exécuté**).

**T4 — Détournement de la politique par un sous-processus.** Un alias `gh`, une extension, un hook `git`, `-c` exécutent
du code que la politique d'arguments ne voit pas. Exigence : documentée comme limite ; l'opérateur ne déclare pas ces
sous-commandes. Pas de garde technique.

**T5 — Fuite par les traces.** `Debug` d'un `Exec cli_run` masque les arguments ; les refus du démon ne citent pas les
valeurs (message de désérialisation fixe) ; la progression n'est pas diffusée. *Test* : `cli_run.rs` (démon).

**T6 — Déni de service.** `cli_run` attend jusqu'à 30 s les autres appels puis est refusé ; il retient les nouveaux
appels pendant son exécution (au plus `timeout_s` ≤ 300 s). Un flot continu d'appels ordinaires peut priver `cli_run`
(refus après 30 s, jamais d'attente infinie). Interblocage avec `execute_code` (entrée imbriquée) exclu et testé.

**T7 — Auto-contribution détournée** (issue #6, `docs/fr/contributing/notes/self-improvement.md`) : injection par du contenu lu (issue, PR,
fichier, page), tentative de fusion, de push sur `main`, de force, de suppression, de ciblage d'un autre dépôt, de
modification du confinement ou de la CI. Exigence : le jeton est à portée minimale (barrière réelle), `deny` et `allow`
refusent ces cas en profondeur, chaque appel est approuvé et audité, les fichiers de sécurité sont sous `CODEOWNERS`.
*Tests* : `cli_policy.rs` (mots refusés), `config_credentials.rs::the_example_never_lets_the_agent_merge_or_touch_main`,
`server/tests/cli_run.rs::a_contributor_can_push_…`, `tools/tests/cli_audit.rs`. Les protections de branche et les droits du
jeton sont des réglages GitHub : **non testés ici**.

## 4. Risques résiduels acceptés

- **Expurgation par valeur exacte** : base64, découpage ou chiffrement par le programme échappent. Parade : jetons à
  portée minimale.
- **Fragment à la coupure** : sortie tronquée au-delà de 64 Kio, un secret à cheval sur le trou peut laisser un fragment.
- **Droits du jeton** : ce que `allow` permet, le modèle le fait. `[api]` = tout l'API.
- **Secrets en mémoire** du serveur et du démon le temps de l'appel ; `.env` lisible par root.
- **Même uid pour tous les outils** (`neo-tools`) : l'exclusivité protège le temps d'un appel, pas contre un
  compromis du démon lui-même.
- **Banc privilégié non exécuté** dans cet environnement : l'exécution réelle (cgroup, `/proc`) reste à prouver sur le
  banc et sur le VPS avec `scripts/linux-test.sh --privileged`.
- **`deny` est une liste de mots, pas une analyse de `git` ou de `gh`** : `--force-with-lease`, un alias, une extension ou
  un hook peuvent faire autre chose que ce que les mots laissent croire. C'est une aide, pas une frontière : la frontière
  est la protection de branche et le jeton.
- **Tous les profils** ont `cli_run` dès qu'il est configuré (déclaration à la racine).
- **Extension de `verify-isolation.sh`** non faite : le script vérifie l'unité systemd réelle, que cet environnement ne
  peut pas exécuter ; à ajouter avec un canari (`GITHUB_TOKEN` fictif) quand un banc systemd est disponible.
