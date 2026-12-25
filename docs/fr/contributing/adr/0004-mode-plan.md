# 0004 — Mode plan (lecture seule, proposition, validation)
- Date: 2026-12-13
- Statut: Proposé
- Décideurs: les mainteneurs
- Portée: Global, Crate:core, Crate:server, Crate:cli

## Contexte

L'utilisateur doit pouvoir demander à l'agent d'analyser, explorer, proposer un plan — **sans exécuter** — puis valider avant action. Deux entrées : `--plan` (CLI) et `/plan` (WebUI/Chat). Exigence : zéro effet de bord en mode plan (pas d'écriture, pas de shell, pas d'API externe payante).

Existant : flag `PlanMode` dans `SessionConfig`, vérifié dans `Tool::execute()` et `ApprovalChannel`.

## Décision

**Mode plan = mode lecture seule global, appliqué au niveau `Session` et propagé à tous les outils via `ToolContext::plan_mode`. Tout outil voyant `plan_mode=true` doit : retourner un plan structuré (étapes, fichiers touchés, commandes, estimation), ne rien exécuter, ne rien écrire.**

Mécanique :
1. CLI : `neo --plan "objectif"` ou `/plan` dans REPL → `SessionConfig::plan_mode = true`
2. WebUI : bouton "Mode plan" ou `/plan` → même flag via WebSocket
3. Boucle agent : avant chaque `Tool::execute()`, vérification `ctx.plan_mode` → si true, appelle `Tool::plan()` au lieu de `execute()`
4. `Tool::plan()` retourne `Plan { steps: Vec<PlanStep>, files: Vec<Path>, commands: Vec<String>, cost_estimate: CostEstimate }`
5. Présentation : WebUI = carte interactive, CLI = tableau Markdown
6. Validation utilisateur → `plan_mode = false` + ré-exécution normale

Outils concernés : **tous** (shell, fichier, web, code, MCP, sous-agents). Compétences (skills) : lues, pas exécutées.

## Conséquences

### Positives
- Confiance : l'utilisateur voit *exactement* ce qui va se passer
- Sécurité : zéro surprise (pas d'écriture accidentelle, pas de facturation LLM)
- Réutilisable : même mécanisme pour Oracle (plan → délégation → rapport)

### Coûts / Risques
- Double implémentation : chaque outil doit avoir `plan()` + `execute()` cohérents
- Sous-agents en mode plan : délégation simulée (pas de vraie exécution)
- MCP externe : pas de `plan()` standard → fallback heuristique ou refus

### Réversibilité
- **Facile** : flag booléen, trait `Tool` avec méthode optionnelle. Désactivation = ignorer le flag.

## Alternatives écartées

| Option | Pourquoi écartée |
|--------|------------------|
| Dry-run par outil (flag par appel) | Fuite possible (un outil oublié), UX fragmentée |
| Simulation complète (VM, snapshot) | Trop lourd, latence, pas interactif |
| Audit a posteriori seulement | Pas de prévention, découverte trop tard |

## Validation

- **Test automatisé** : `cargo test -p neo-core plan_mode` + `cargo test -p neo-tools plan_mode` — chaque outil a un test `plan_mode` qui vérifie : aucune écriture FS, aucun processus spawn, aucune requête HTTP sortante
- **Métrique** : `neo_plan_mode_activations_total`, `neo_plan_approval_rate`
- **Revue** : tout nouvel outil → implémentation `plan()` obligatoire + test
- **Doc** : `docs/fr/cli.md` (section `--plan`), `docs/fr/web.md` (section Mode plan)