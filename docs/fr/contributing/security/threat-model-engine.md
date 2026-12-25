# Modèle de menace : harnais externes sous un uid dédié (`neo-engine`)

Date : 2026-12-13. Complète `threat-model-skills-mcp-memory.md` (démon MCP) et l'audit de sécurité du même jour (NEO-05).

> **Statut : implémenté, PAS ENCORE VÉRIFIÉ sur un hôte réel.** Le protocole, le démon (`neo-toolrunner --engine`), le client, la
> décision d'accès du serveur et les unités sont écrits et testés **sans cgroup ni changement d'uid** (`Confinement::UnconfinedForTests`,
> uid unique : `crates/tools/tests/engine_daemon.rs`, `crates/server/tests/role_gated_tools.rs`). Ce qui sépare réellement les uid
> (`User=`, `InaccessiblePaths=`, `Delegate=`, `IPAddressDeny=`, le composant Kubernetes) n'a **jamais été lancé** : ni `systemd-analyze
> verify`, ni `scripts/verify-isolation.sh`, ni `kubectl`. Aucune option n'ouvre les harnais aux opérateurs avant que cela ait été fait
> sur une machine de test.

## 1. Le problème

Un harnais externe (Claude Code, Codex, Kimi, Copilot, OpenCode) est un programme qui mène lui-même le tour : il a **sa propre boucle d'outils
et ses propres permissions**, hors des approbations, des hooks et du bac à sable de Neo. Lancé par le serveur, il tourne sous **l'uid du
serveur** et lit tout ce que lit le serveur : coffre (`vault`), base de sessions, `.env`, sessions de tous les logins. Un opérateur qui lui
parle lit donc, par lui, ce que l'API REST lui refuse. C'est pourquoi, par défaut, **seul un administrateur** peut s'en servir (NEO-05).

## 2. La parade

Le démon des harnais (`neo-toolrunner --engine`, unité `neo-engine.service`, ou conteneur `engine` sous Kubernetes) lance le programme sous
un **uid dédié** (`neo-engine`, 10004), distinct du serveur, du démon d'outils et du démon MCP. Avec `engines.sandbox: true`, le serveur ne
lance plus rien : il envoie la requête au démon (`EngineStart`) et lit les lignes de sortie (`EngineLine`). Seulement alors
`engines.allow_operators: true` ouvre les harnais aux **opérateurs** (jamais aux lecteurs). `allow_operators` sans `sandbox` est refusé au
chargement de la configuration.

| | Défaut | `engines.sandbox` | `+ engines.allow_operators` |
|---|---|---|---|
| uid du harnais | serveur | `neo-engine` | `neo-engine` |
| administrateur | oui | oui | oui |
| opérateur | **non** | **non** | oui |
| lecteur | non | non | non |

### Ce que voit un harnais sandboxé

- **Dossier de travail** : décidé par le **démon**, jamais par le serveur. Soit un dossier de SA liste de racines (`--root NOM:rw:/chemin`,
  fichier `/etc/neo/engine-roots` propriété de root, même format que `tools-roots`), nommé par le serveur d'après `tools.roots` et le
  `cwd` de la session ; soit un espace privé par session sous `/var/lib/neo-engine/workspaces/<session>` (0700).
  Un lien symbolique qui sort de la racine est refusé. **Une racine `ro` est refusée** (`engine_root_readonly`) : sans espace de noms de
  montage on ne peut pas empêcher un processus d'écrire ; elle n'est donc servie à un harnais que si elle est déclarée `rw`.
- **Programme** : un nom nu (`claude`, `codex`...) cherché par le démon dans ses propres dossiers (`--engine-path`, puis `/usr/local/bin:/usr/bin:/bin`).
  Pas de chemin. La CLI installée depuis l'application, sous les données du serveur, n'est **pas** utilisable (hors de portée de l'uid, voulu) :
  installez-la pour l'uid `neo-engine` (voir l'unité).
- **Environnement** : exactement `PATH`, `LANG`, `HOME` (`/var/lib/neo-engine/home`), `TMPDIR`, plus `NODE_OPTIONS`, `env:` du provider et le jeton
  d'abonnement que **le serveur** décide d'envoyer. `LD_*`, `PATH`, `HOME`, `LANG` sont refusés dans la requête.
- **Ressources** : un sous-cgroup par tour (mémoire, tâches, swap 0), `nice`, limite de durée (au plus 7200 s ; `limits.timeout_secs: 0` vaut 7200 s),
  pas de core, `no_new_privs`, aucun descripteur au-dessus de 2. Un harnais à la fois (`--max-live 1`).
- **Réseau** : Internet (l'API de son modèle), mais ni le loopback du serveur (qui prend pour argent comptant l'identité d'un pair loopback), ni
  les réseaux privés, ni les métadonnées du fournisseur (`IPAddressDeny=` ; `net-guard` sous Kubernetes).
- **Fichiers du serveur** : `InaccessiblePaths=` + uid distinct (état du serveur 0700 `neo`) ; sous Kubernetes, volumes distincts.

## 3. Ce qui reste exposé (risque résiduel, dit sans l'adoucir)

1. **Les harnais d'un même uid se voient.** Un seul tour à la fois, mais l'état `HOME` (jetons de connexion, historique de la CLI) est commun à
   **tous les utilisateurs** qui ont accès aux harnais : un opérateur peut, par son harnais, lire ce qu'un autre y a laissé (ses conversations avec
   la CLI, `~/.claude`). `allow_operators` suppose des opérateurs qui se font confiance entre eux, comme avec un compte Claude partagé.
2. **Le jeton d'abonnement est partagé** : tous les tours utilisent celui du serveur ; un opérateur le voit dans l'environnement du processus
   (`/proc/<pid>/environ` de SON harnais ; le démon est non vidable et les autres uid ne le voient pas).
3. **Les dossiers déclarés `rw` sont ouverts en écriture** à tout harnais de n'importe quel opérateur autorisé : qui y met un secret l'expose.
4. **Les permissions du harnais restent les siennes** (`--allow-all-tools`, etc. dans `args`) : le bac à sable borne ses dégâts à l'uid, aux
   dossiers déclarés et au réseau ; il ne remplace pas les approbations. Ce qu'il écrit dans un dossier `rw` est écrit pour de bon.
5. **Internet reste ouvert** : un harnais peut exfiltrer ce qu'il lit (ses dossiers, son `HOME`) vers n'importe quel hôte public. Seul le réseau interne
   est fermé.
6. **Un seul uid pour tous les harnais** de l'unité (comme `neo-mcp`). Le sous-cgroup borne les accidents, pas un harnais hostile.
7. **Pas de limite de disque** sur `/var/lib/neo-engine` (sur le disque racine, comme `neo-mcp`).
8. **Une racine `ro` ne peut pas être donnée à un harnais.**
9. **Sous Kubernetes** le garde réseau est une règle `iptables` du pod (uid 10004) : sans `NET_ADMIN` ou sur un nœud sans netfilter, le pod reste en Init.

## 4. Vérifications faites et non faites

Faites (automatiques, sans privilège) : refus d'un chemin ou d'un nom non nu, d'un `LD_PRELOAD`/`PATH`/`HOME`, d'un dossier hors liste, d'une racine
`ro`, d'un lien symbolique sortant, d'une session mal formée ; environnement exact ; arrêt par `EngineStop` et par fermeture de la connexion ;
limite de durée ; une seule exécution à la fois ; le serveur refuse l'opérateur sans `sandbox`, avec `sandbox` seul, et l'accepte avec les deux
(`engines.allow_operators`), le programme tournant alors dans le `HOME` du démon ; `allow_operators` sans `sandbox` refusé au chargement ; les
valeurs de `deploy/neo-engine.{service,socket}` et la liste `IPAddressDeny=` identique à celle de l'unité MCP (`scripts/test-install-dry-run.sh`).

**Non faites** (exigent root, systemd ou un cluster, absents ici) : le changement réel d'uid et l'accès refusé aux fichiers du serveur, la délégation
de cgroup et `cgroup.kill`, `IPAddressDeny=` et `net-guard` sur le pod, `systemd-analyze verify`, `kubectl kustomize`/`apply` du composant `engine`,
l'installation de la CLI de harnais pour l'uid dédié, un tour réel de Claude Code. Un critère `verify-isolation.sh` pour l'uid `neo-engine`
reste à écrire et à passer sur le VPS.
