# Cas de test avec `neo eval`

Vérifier vos agents et comparer des modèles sur vos propres cas. [La CLI](../cli.md).

## Cas de test : `neo eval`

Pour valider un prompt, un skill ou un agent personnalisé avant de l'activer, sur un modèle bon marché :

```yaml
model: rapide                 # facultatif (sinon le modèle du profil) ; `profile:` aussi
cases:
  - name: capitale
    message: "Quelle est la capitale de la France ?"   # `/nom-de-skill …` teste un skill
    then: ["En un mot ?"]     # facultatif : la suite de la conversation ; `expect` porte sur la dernière réponse
    expect:
      contains: [Paris]       # chacun doit apparaître dans la réponse
      not_contains: [Lyon]
      matches: "(?i)^paris"   # une expression régulière
      ignore_case: true       # pour contains / not_contains
      tools_called: [read_file]
      tools_not_called: [terminal]
      max_tool_calls: 5
      no_tool_errors: true
```

Chaque cas tourne dans une session neuve, supprimée ensuite (`--keep` la garde ; `model:` peut aussi se poser par cas). Sans `--yolo`, une action qui demande une approbation est refusée : rien n'est modifié sans l'avoir voulu. Le rapport est une ligne `PASS`/`FAIL` par cas (avec les attentes non tenues), puis un total : tokens, part relue du cache, coût ; `--json` écrit un seul objet `{type:"eval", passed, failed, cases:[…]}`. Au plus 200 cas, 512 Ko.

Un agent ne répond pas deux fois pareil. `--repeat 3` joue chaque cas trois fois : un cas qui ne passe que parfois est montré `FLAKY 2/3` et compte comme raté. Les tokens, le coût et la durée sont ceux de tous les essais.

`--max-cost 0.50` ne lance plus aucun cas une fois cette somme en dollars US dépensée : le lancement dit combien de cas restaient et sort avec le code 1. Le cas en cours est terminé, le total peut donc dépasser un peu. Il faut le prix des modèles (donné par le fournisseur ou `config.yaml`).

### Comparer des modèles sur vos cas

Pour choisir un modèle, donnez-en plusieurs : `neo eval cas.yaml -m rapide,approfondi,local`, ou `models: [rapide, approfondi, local]` dans le fichier. Chaque cas est joué sur chacun (huit modèles au plus).

![CLI : neo eval sur trois modèles](../../assets/screenshots/cli/eval.png)

Le premier tableau donne le résultat et la durée de chaque cas, le second le total de chaque modèle : cas réussis, durée moyenne, tokens, part relue du cache, coût. La dernière ligne nomme le moins cher de ceux qui réussissent tout ; si un prix manque, le plus rapide.

- `-m` remplace tous les modèles du fichier, y compris le `model:` d'un cas. Un nom inconnu est refusé avant le premier appel.
- Une réponse donnée par un modèle de secours compte comme un échec : elle ne dit rien du modèle essayé.
- Le coût vient du montant facturé quand le fournisseur le rapporte, sinon des prix de `config.yaml`. Un cas joué une fois ne prouve pas tout : relancez avant de décider.
- Code de sortie 0 dès qu'un modèle réussit tous les cas. Avec `--json` : `{type:"eval", models:[…], cases:[…]}`.

### Mesurer un changement : `--against`

Un réglage, un modèle ou une nouvelle version de neo dépense-t-il moins, avec d'aussi bonnes réponses ? Gardez un essai, changez une chose, comparez :

```bash
neo eval cas.yaml --yolo --json > avant.json
neo config set tools.shell.compact_output false
neo eval cas.yaml --yolo --against avant.json
```

Le tableau donne, pour les cas joués les deux fois : cas réussis, tokens, part relue du cache, coût, durée, et l'écart de chacun. Un cas qui ne réussit plus est nommé.

[`eval-tokens.yaml`](../../examples/eval-tokens.yaml) est un jeu tout prêt : un long fichier de code, une longue sortie de commande, une conversation, un outil cherché à la demande, une question répartie sur beaucoup de fichiers. Il n'écrit que dans le dossier `token-check` de l'espace de travail, d'où `--yolo`. Les modèles sont vraiment appelés, et facturés. Les réponses varient d'un essai à l'autre : un écart de quelques pour cent ne veut rien dire.

Pour comparer des configurations sur des tâches avec des fichiers, dans des dossiers isolés, avec des validateurs et une référence, écrivez un [banc d'essai](../benchmarks.md) (`format: 2`).
