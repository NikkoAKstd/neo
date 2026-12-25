# 0001 — Isolation des outils (démon séparé, utilisateur distinct, cgroups v2, réseau borné)
- Date: 2026-12-13
- Statut: Proposé
- Décideurs: les mainteneurs
- Portée: Global, Crate:tools, Crate:server

## Contexte

L'agent doit exécuter du code non fiable (shell, Python, fichiers, web) à la demande de l'utilisateur. Sans isolation, une action malveillante ou bugguée peut :
- Lire/écrire hors du workspace projet
- Accéder au réseau sans contrôle (exfiltration, pivot)
- Consommer CPU/RAM sans limite (DoS local)
- Élever ses privilèges (escape container/cgroup)

Le produit promet "outils sécurisés, validation humaine, démon isolé (autre utilisateur, cgroups, réseau borné)" — cette promesse doit être **argumentée, testée, documentée**, pas seulement implémentée.

Contraintes :
- Linux only (cgroups v2, systemd, user namespaces)
- Pas de conteneur lourd (Docker/Podman) : latence, complexité, root requis
- Démarrage < 100 ms par outil (REPL interactif)
- Compatible systemd (services/sockets existants : `neo-tools@.service`, `neo-tools-root.service`)

## Décision

**Isoler chaque exécution d'outil dans un processus enfant du démon `neo-toolrunner`, lancé sous un utilisateur dédié (`neo-tools`), dans un cgroup v2 dédié avec limites CPU/mémoire/pids, et un namespace réseau restreint (allowlist CIDR/IP).**

Architecture :
1. `neo-server` → IPC (Unix socket) → `neo-toolrunner` (démon root, gère le cycle de vie)
2. `neo-toolrunner` → `systemd-run --user --scope -p Delegate=yes -p MemoryMax=… -p CPUQuota=… -p IPAccounting=yes -p IPAddressAllow=…` → processus outil (utilisateur `neo-tools`)
3. Communication : JSON-RPC sur stdin/stdout (binaire `neo-toolrunner` côté serveur, même binaire côté client via `cli_run`)

Frontières :
- **Fichiers** : `tools.allowed_paths` (config) → bind-mount read-only ou read-write dans le scope
- **Réseau** : `tools.network.allowlist` (CIDR) + `tools.network.denylist` → `IPAddressAllow`/`IPAddressDeny` systemd
- **Ressources** : `tools.limits.cpu_pct`, `memory_mb`, `pids_max` → propriétés cgroup
- **Temps** : `tools.limits.timeout_s` → `RuntimeMaxSec` systemd + timeout applicatif

Preuve d'isolation : job CI `privileged` (`scripts/linux-test.sh --privileged`) qui tente escapes (fichier, réseau, fork bomb, privilege escalation) et doit échouer.

## Conséquences

### Positives
- Isolation forte sans conteneur : overhead ~5 ms, pas d'image, pas de root pour l'outil
- systemd gère le cycle de vie, logs (journald), restart, accounting
- Configuration centralisée dans `config.yaml` → `tools.*`
- Testable en CI (job `privileged` avec cgroup v2 délégué)

### Coûts / Risques
- Exige cgroup v2 + systemd + `Delegate=yes` (pas sur tous les VPS par défaut)
- Utilisateur `neo-tools` + `neo-tools-root` à provisionner (`sysusers.d/`)
- Complexité IPC (timeouts, reconnexion, backpressure)
- Debug plus difficile (namespace réseau, utilisateur différent)

### Réversibilité
- **Coûteuse** : tout le flux outils (server → toolrunner → systemd-run → outil) est câblé dans `crates/tools`, `crates/server`, `deploy/*.service`, `install.sh`. Retour à "pas d'isolation" = réécrire la moitié du produit.

## Alternatives écartées

| Option | Pourquoi écartée |
|--------|------------------|
| Pas d'isolation (in-process) | Rupture promesse sécurité, surface d'attaque totale |
| Conteneur Docker/Podman par outil | Latence > 500 ms, root requis, images à maintenir, overhead disque |
| Firejail / bubblewrap | Moins intégré systemd, moins standard, moins de contrôles ressources (CPUQuota, IPAccounting) |
| WASM (wasmtime) pour tout | Ne couvre pas shell_exec, CLI, fichiers hors sandbox ; maturité écosystème insuffisante |

## Validation

- **Test automatisé** : `scripts/linux-test.sh --privileged` (job CI `privileged`) — 100% des cas d'échappement échouent
- **Métrique surveillée** : `neo_tools_isolation_violations_total` (Prometheus) = 0 en permanence
- **Revue** : tout changement `crates/tools/`, `deploy/neo-tools*.service`, `config.yaml:tools.*` → revue dédiée
- **Doc** : `docs/fr/contributing/security/threat-model-engine.md` mis à jour à chaque release