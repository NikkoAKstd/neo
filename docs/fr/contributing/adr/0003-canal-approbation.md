# 0003 — Canal d'approbation unifié (WebSocket + CLI)
- Date: 2026-12-13
- Statut: Proposé
- Décideurs: les mainteneurs
- Portée: Global, Crate:core, Crate:server, Crate:cli

## Contexte

Chaque action d'outil (shell, fichier, web, code) demande validation humaine. Deux interfaces : WebUI (navigateur) et CLI (terminal). L'utilisateur doit pouvoir approuver/refuser depuis les deux, avec :
- Contexte complet (commande, chemins, réseau, risque)
- Timeout configurable
- Historique traçable (qui, quand, quoi, décision)
- Pas de race condition (double approbation, timeout vs action)

Existant : trait `ApprovalChannel` dans `crates/core`, implémentations `WebSocketApproval` (server) + `CliApproval` (CLI).

## Décision

**Unifier le flux d'approbation via un canal unique `ApprovalChannel` (trait), avec deux transports : WebSocket (server → navigateur) et stdin/stdout (CLI). Le serveur est l'autorité unique : il crée la demande, attend la réponse, applique la décision, loggue l'audit.**

Flux :
1. Outil → `ApprovalRequest { id, tool, params, risk, timeout }` → `ApprovalChannel::request()`
2. Transport WebSocket : push vers navigateur (toast/modal), réponse `ApprovalResponse { id, decision, comment? }`
3. Transport CLI : affiche dans REPL (`⚠ Approbation requise…`), lit stdin (y/n/always/never), renvoie réponse
3. Serveur valide : `id` match, `timeout` non dépassé, `decision ∈ {allow, deny, allow_always, deny_always}`
4. Audit log : `approval_log` table (id, session, tool, params_hash, decision, user, timestamp, provenance)

Provenance : `web` | `cli` | `api` (pour Oracle/sous-agents) — traçable.

## Conséquences

### Positives
- Cohérence UX : même décision, même info, peu importe l'interface
- Audit complet : chaque approbation tracée avec provenance
- Extensible : futur transport (mobile, API, Oracle) = nouvelle implémentation du trait
- Testable : mock `ApprovalChannel` pour tests unitaires outils

### Coûts / Risques
- WebSocket : reconnexion, message perdu → idempotence côté serveur (request id unique)
- CLI : pas de WebSocket → polling ou blocage stdin (choisi : blocage avec timeout)
- Race condition "always" : deux demandes simultanées → sérialisation par session

### Réversibilité
- **Facile** : trait stable, transports interchangeables. Changement transport = nouvelle implémentation seulement.

## Alternatives écartées

| Option | Pourquoi écartée |
|--------|------------------|
| Approximation locale (CLI décide seul) | Pas d'audit central, divergence Web/CLI, pas de "always" partagé |
| Polling HTTP pour CLI | Complexité, latence, pas de push temps réel |
| File d'attente externe (Redis, Kafka) | Dépendance lourde, overkill pour 1 VPS |

## Validation

- **Test automatisé** : `cargo test -p neo-core approval` + `cargo test -p neo-cli approval` (mock channel)
- **Métrique** : `neo_approval_latency_seconds` p99 < 30 s, `neo_approval_timeout_total` = 0
- **Revue** : tout changement `crates/core/src/approval.rs`, `crates/server/src/approval/`, `crates/cli/src/approval/`
- **Doc** : `docs/fr/contributing/security/threat-model-engine.md` (section approbation)