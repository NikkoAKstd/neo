# Un agent qui contribue à un dépôt

L'agent clone le dépôt, le modifie, le teste, pousse **une branche** et ouvre une **pull request**. Une personne relit et fusionne. Le [mode Code](../../web/code.md) le fait depuis l'interface ; cette note décrit la mise en place à la main, avec les [commandes à identifiants](../../administration/credential-commands.md), et ce qui protège le dépôt dans les deux cas.

**La vraie barrière est côté GitHub** : la protection de branche et les droits du jeton. Les règles de neo (arguments, approbations, journal) s'y ajoutent, elles ne la remplacent pas.

## Mise en place

1. **Le jeton** : à granularité fine, limité à ce dépôt, de courte durée. *Contents* et *Pull requests* en lecture et écriture, *Metadata* en lecture. Rien d'autre : ni *Administration*, ni *Workflows*.
2. **La branche `main`** (*Settings › Rules*) : pull request obligatoire, au moins une approbation, *Require review from Code Owners*, vérifications obligatoires, push direct, push forcé et suppression interdits, sans contournement.
3. **Les commandes** : celles de [`contributor.config.yaml`](../../../examples/contributor.config.yaml), que l'installeur déclare déjà. Un test (`the_example_never_lets_the_agent_merge_or_touch_main`) échoue si on les élargit.
4. **Un agent dédié**, dont la persona rappelle les règles : une branche par sujet, les tests avant de pousser, signaler tout changement de `deploy/`, `scripts/` ou `.github/`.
5. **La chaîne de compilation** (`cargo`, `git`, `gh`…) là où le démon la voit : `/usr/local/bin`, `/usr/bin` ou `/bin`. Un `target/` dépasse vite le quota d'un espace : relevez `--quota-bytes`.

## Où vit chaque garde-fou

| Tentative | Refusée par |
|---|---|
| pousser sur `main` (`HEAD:main`, `+main`…) | `deny_write`, puis la protection de branche |
| `--force`, `--delete`, `--mirror`, `--no-verify` | `deny`, puis la protection de branche |
| fusionner sa propre pull request | absent de `allow`, présent dans `deny` ; le jeton n'en a pas le droit |
| viser un autre dépôt (`--repo`, `-R`) | `deny` ; le jeton est limité à ce dépôt |
| appeler l'API brute (`gh api`) | absent de `allow` |
| modifier un fichier de sécurité sans revue | `.github/CODEOWNERS` et la règle de branche |
| lire le jeton | il n'est jamais dans le shell, et la sortie est masquée |

## Risques propres

- **Injection indirecte** : une issue, un commentaire ou un fichier peuvent contenir des instructions. Ne laissez pas l'agent lire les issues d'inconnus sans relecture.
- **Dépendances** : une pull request peut en ajouter une. `Cargo.toml`, `Cargo.lock` et `deny.toml` sont sous `CODEOWNERS`.
- **Son propre confinement** : `crates/tools/src/daemon/`, `deploy/` et `scripts/` aussi. Lisez ces diffs avec méfiance.
- **Le déploiement** n'est jamais accessible à l'agent.

Le scénario complet n'a pas été joué sur un vrai serveur avec un vrai jeton ; les règles sur les arguments sont testées avec un démon factice (`crates/server/tests/cli_run.rs`).
