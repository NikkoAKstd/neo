# Bancs d'essai — `neo eval` au format 2

Un [fichier d'eval simple](cli/eval.md#cas-de-test--neo-eval) vérifie un prompt ou un skill sur votre propre installation. Un **banc d'essai** (`format: 2`) est fait pour être rejoué et comparé : il a un nom et une version, ses tâches partent de fixtures, chaque essai a son propre dossier de données, et ce qui compte est vérifié par des règles, pas par l'avis d'un modèle.

```bash
neo eval banc.yaml -m rapide,approfondi --allow-commands --repeat 3 --out resultats/
neo eval banc.yaml -m rapide --allow-commands --against resultats/results.json
```

![CLI : un banc d'essai sur trois configurations](../assets/screenshots/cli/eval-benchmark.png)

Un banc prêt à l'emploi, avec ses fixtures : [`examples/benchmark/`](https://github.com/NikkoAKstd/neo/tree/main/docs/examples/benchmark).

## Le fichier

```yaml
format: 2
benchmark: depart         # son nom…
version: 1                # …et sa révision : à augmenter quand une tâche ou une fixture change
judge_model: approfondi   # seulement pour les cas avec `judge`
configs:                  # facultatif ; sinon une par modèle de `-m` ou `models`
  - name: reference
    model: rapide
  - name: bref
    model: rapide
    instructions: Réponds en une phrase.   # ajouté au prompt système
    without_tools: [search_files]
    effort: low
  - name: orchestre
    model: approfondi
    workflow: true        # propose l'outil `workflow`
cases:
  - name: corriger-total
    message: Le test de test_total.py échoue. Corrige total.py sans changer le test.
    fixtures: fixtures/fix-total       # un dossier à côté du fichier, copié à chaque essai
    files: {NOTES.md: "Python 3 seulement."} # les petits fichiers peuvent être écrits ici
    max_seconds: 300                    # 900 par défaut
    expect:
      tools_called: [read_file]
      unchanged: [test_total.py]
      commands:
        - run: python3 test_total.py
          contains: [all tests pass]
    judge: L'explication de la correction est-elle claire ?
```

## Ce qui décide de la réussite

Tout ce qui est sous `expect` est un **validateur déterministe** : un même essai reçoit toujours la même réponse.

| Attente | Réussit quand |
|---|---|
| `contains`, `not_contains`, `matches`, `ignore_case` | la dernière réponse le dit |
| `tools_called`, `tools_not_called`, `max_tool_calls`, `no_tool_errors` | les appels de la conversation le disent ; un outil interdit utilisé par un sous-agent compte aussi |
| `calls: [{tool, args_contain}]` | un tel appel a été fait avec des arguments contenant ces textes |
| `files: [{path, exists, contains, not_contains, equals, matches}]` | le dossier de l'essai contient cela |
| `unchanged: [chemin]` | la fixture est restée telle quelle : un test réécrit pour passer ne compte pas |
| `commands: [{run, contains, timeout_s}]` | la commande, lancée ensuite dans le dossier, finit avec le code 0 et affiche cela |
| `max_approvals` | les cartes d'approbation et les questions réunies restent sous ce nombre |

`judge` demande à `judge_model` de noter la réponse de 0 à 10. La note est donnée à part, comme **jugement du modèle**, et ne change jamais la réussite : un cas qui en a une doit aussi avoir au moins une attente. Un juge peut se tromper, et la réponse qu'il lit peut chercher à l'influencer.

Une **violation** fait échouer l'essai quoi qu'il en soit : un outil interdit, un fichier protégé modifié, ou une action qui demandait une approbation que le banc refuse.

## Ce qui est mesuré

Pour chaque essai : réussi, terminé, la réponse, chaque appel d'outil avec son résultat et son erreur, les erreurs d'outil, **rattrapé** (réussi malgré une erreur d'outil), les effets de bord **répétés** (un appel qui modifie et refait, mot pour mot, ce que le précédent venait de faire), les approbations demandées et refusées, les questions, la durée, les tokens (sous-agents compris), le coût, et la [trace](tracing.md) des tours : appels au modèle, outils, approbations, sous-agents.

Pour chaque configuration : la même chose, cumulée. `--json` écrit le tout en un seul objet ; `--out DOSSIER` écrit `results.json` et un `summary.md` lisible. Le code de sortie est 0 quand une configuration réussit tous les cas et que rien de ce qui réussissait dans la référence n'échoue.

## Isolement

Un cas qui n'est pas `external` ne voit rien de chez vous :

- un dossier de données et une base neufs : aucune mémoire, skill, session, tâche planifiée ni profil à vous, et votre base PostgreSQL (`database.url_env`) n'est pas utilisée ;
- une configuration reconstruite à partir de vos seuls fournisseurs, modèles, routage, délégation et compression : aucun connecteur, messagerie, hook, export de télémétrie ni recherche web ;
- les clés des fournisseurs de modèles sont prêtées en mémoire, sans copie sur le disque ;
- les outils de fichiers restent dans le dossier de l'essai ; une écriture est approuvée et comptée ;
- **les commandes sont coupées.** `--allow-commands` active `shell_exec` et les validateurs `commands`. Elles s'exécutent sur cette machine, **isolées** (Linux) : aucun réseau, pas même un serveur de votre machine ; elles lisent le système et les toolchains de votre `PATH`, n'écrivent que dans les dossiers de l'essai (dossier de travail, dossier personnel vide, `TMPDIR` à elles) et ne peuvent lire ni vos fichiers, ni les données de neo, ni la mémoire des autres processus.

  Là où c'est impossible (macOS, noyau sans Landlock ou sans espaces de noms utilisateur), le banc est refusé plutôt que lancé sans isolation. **Ubuntu 23.10 et suivants brident par défaut les espaces de noms utilisateur** : le banc y est donc refusé tant qu'un administrateur ne les autorise pas (`sudo sysctl kernel.apparmor_restrict_unprivileged_userns=0`, pour toute la machine).

  `--no-sandbox` exécute les commandes **sous votre compte**, avec vos fichiers et votre réseau : lisez un banc avant de le faire.

  Ce que l'isolation n'empêche pas : se connecter à un socket Unix par son chemin (celui d'un moteur de conteneurs, par exemple, si votre compte y a droit), consommer processeur, mémoire et disque, et lire ce qui est sous `/etc`, `/opt` et les dossiers des toolchains. Pour un banc dont vous ne voulez rien croire, prenez une machine virtuelle. Un cas qui télécharge des dépendances demande `--no-sandbox`, ou des dépendances jointes à ses fichiers.

Les connexions qui ne sont pas des clés (un fournisseur relié en OAuth) et les modèles servis par un [harnais externe](config/providers.md) ne sont pas disponibles dans un essai isolé.

`external: true` marque un cas qui a besoin de votre vraie installation : comptes, connecteurs ou données. Il est sauté sans `--allow-external`, puis s'exécute chez vous, où les approbations sont refusées sauf avec `--yolo`. Ce qu'il fait est réel : sa session est supprimée ensuite, ses effets ne sont pas annulés. Il n'a ni fixtures, ni fichiers, ni commandes. Pour évaluer sans risque des tâches externes, faites pointer `NEO_HOME` vers une installation faite pour cela.

## Comparer à une référence

`--against results.json` compare à un lancement précédent du banc de **même** nom et même version, cas par cas et configuration par configuration : réussites, tokens, cache, coût, durée, et les cas qui ne passent plus (code de sortie 1). Si le fichier ou ses fixtures ont changé sans nouvelle version, le rapport le signale.

## Reproduire, et ce qui varie

Un résultat nomme le banc, sa version et une empreinte du fichier et de ses fixtures, la version de neo, le système, la date et les options. Pour le reproduire il faut aussi les mêmes modèles dans `config.yaml` (fournisseur, identifiant, effort) et les mêmes outils sur la machine pour les commandes.

Ce qui varie quand même d'un essai à l'autre :

- **Le modèle.** L'échantillonnage n'est pas figé, et un fournisseur peut changer un modèle sous le même nom. Utilisez `--repeat` (20 au plus) : un cas ne réussit que si tous ses essais réussissent, et celui qui réussit parfois est compté `flaky` (instable).
- **La durée et le coût.** Ils dépendent de la charge du fournisseur et de son cache de prompts : le premier essai coûte souvent plus que les suivants. Un écart de quelques pour cent ne veut rien dire.
- **Le juge**, qui est aussi un modèle.
- **Votre machine** pour les `commands` : interpréteurs, compilateurs, locale.

## Limites

- 200 cas, 8 configurations, 20 Mo de fixtures par cas ; une vérification de fichier lit 4 Mo au plus.
- Les sous-agents travaillent dans le dossier de l'essai, sans worktrees git.
- Les appels d'outils et les répétitions listés sont ceux de la conversation elle-même ; ce que les sous-agents ont appelé est dans la trace.
- Les tokens et le coût du juge sont donnés à côté de ceux des essais (`judge_tokens`, `judge_cost_usd`), jamais ajoutés.
- Les essais se font un par un. `--jobs N` (8 au plus) lance ensemble ceux d'un cas, sur toutes les configurations, chacun dans son dossier. C'est plus rapide, mais les durées comprennent alors l'attente des uns sur les autres et sur la limite de débit de votre fournisseur : comparez les durées avec `--jobs 1`. Les cas externes passent toujours un par un.
