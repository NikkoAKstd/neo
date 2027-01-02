# Commandes à identifiants

Laisser l'agent se servir d'une commande qui demande un compte (`gh`, `git push`…) **sans que le modèle voie jamais le secret**.

## Pourquoi pas dans le terminal

Le modèle lit tout ce qu'un shell affiche. Un jeton dans l'environnement du shell est un jeton qu'il peut lire (`env`, `echo $GH_TOKEN`), puis envoyer ailleurs. Le shell de l'agent ne reçoit donc que `PATH`, `HOME` et `LANG`.

À la place, l'outil `cli_run` lance **un programme que vous avez déclaré, sans shell**, avec ses secrets dans son seul environnement. Conséquence directe : un `git push`, ou un `git fetch` sur un dépôt privé, échoue dans le terminal de l'agent (`could not read Username`). Il faut passer par une commande `git` déclarée.

## Avec l'installeur

`install.sh` déclare `gh` et `git` dans `config.yaml` si aucune commande n'est encore déclarée. Une déclaration existante, même vide (`credentials: {}`), n'est jamais modifiée.

1. Installez `gh` là où le démon d'outils le voit : `/usr/local/bin`, `/usr/bin` ou `/bin`.
2. Choisissez le dépôt sur lequel l'agent travaille : `sudo ./install.sh update --cli-repo PROPRIÉTAIRE/DÉPÔT`.
3. Mettez un jeton dans le `.env` du serveur. Préférez un jeton à granularité fine, limité aux dépôts et aux droits utiles :

   ```bash
   read -rs -p 'GITHUB_TOKEN: ' T; printf 'GITHUB_TOKEN=%s\n' "$T" | sudo -u neo sh -c 'umask 077; cat >> /var/lib/neo/.env'; unset T
   ```

`--no-cli-credentials` laisse ces commandes de côté.

Ce qui est déclaré : lire et ouvrir des issues et des pull requests, `git clone`, `fetch`, `pull --ff-only`, et `push` sauf vers `main` et `master`. Fusionner, fermer, supprimer et forcer sont refusés. La liste complète : [`deploy/cli-credentials.yaml`](../../../deploy/cli-credentials.yaml).

## Déclarer une commande

Sans `tools.credentials`, l'outil n'existe pas : il n'est pas proposé à l'agent.

```yaml
tools:
  enabled: true
  credentials:
    github:                       # le nom que le modèle utilise
      program: gh                 # nom simple, cherché dans le PATH fixe du démon (jamais un chemin)
      env:
        GH_TOKEN: ${GITHUB_TOKEN} # variable vue par le programme ← NOM du secret dans .env
      allow:                      # préfixes d'arguments autorisés, mot à mot (obligatoire)
        - [pr]
        - [issue, list]
        - [repo, view]
      deny: [merge, --admin]      # mots refusés n'importe où dans les arguments
      read: [[pr, view]]          # préfixes qui ne font que LIRE (ils doivent être dans allow)
      deny_write: [main]          # mots refusés partout SAUF dans les appels `read`
      timeout_s: 60               # 1 à 300
```

| Règle | Détail |
|---|---|
| `program` | un nom simple ; les shells, les interpréteurs et les outils qui afficheraient leur environnement (`sh`, `env`, `python`, `node`, `cat`, `sudo`…) sont refusés |
| `env` | des noms en `A-Z0-9_`, hors `PATH`, `HOME`, `LANG` et `LD_*` |
| `allow` | comparaison exacte, mot à mot : un drapeau placé avant la sous-commande (`-R x/y pr list`) ne passe pas |
| `deny`, `deny_write` | un mot vaut aussi pour un segment coupé sur `: / = +` : `main` refuse `HEAD:main` et `refs/heads/main` |
| Limites | 8 commandes, 64 préfixes, 16 variables |

Une déclaration invalide arrête le démarrage et dit pourquoi.

**Par agent.** La `config.yaml` d'un agent (`profiles/<nom>/config.yaml`) peut avoir sa propre section `tools.credentials`. Elle **remplace** celle du général, sans fusion ; `credentials: {}` retire l'outil à cet agent. Les secrets viennent du même `.env`. La liste est figée à la création d'une conversation.

**La connexion de chaque personne.** Écrivez `${CODE_GITHUB_TOKEN}` ou `${CODE_GITLAB_TOKEN}` à la place d'un secret de `.env` : la commande s'exécute alors avec la [connexion du mode Code](../web/code.md) de la personne pour qui est la conversation (ou sa tâche planifiée).

```yaml
      env:
        GH_TOKEN: ${CODE_GITHUB_TOKEN}
```

Qui n'est pas connecté est invité à le faire, et rien ne s'exécute : le jeton du serveur ne prend jamais sa place. Aucune connexion personnelle n'est utilisée dans une conversation où plusieurs personnes écrivent. Il faut le mode Code. La carte d'approbation dit que la commande part sous votre propre connexion. Un commit Git fait par la commande porte le nom et l'adresse de ce compte, comme en mode Code ; si GitHub ou GitLab ne dit pas qui c'est, Git refuse de commiter. Une variable `GIT_AUTHOR_*` ou `GIT_COMMITTER_*` que vous déclarez vous-même est conservée. Une commande dont le `program` est `git` lit et pousse aussi avec cette connexion, à l'adresse de GitHub ou de GitLab réglée pour le mode Code (`code.web_url`, `code.gitlab.web_url`) et nulle part ailleurs.

## Ce qui se passe pendant un appel

1. Le serveur compare les arguments à `allow`, `deny` et `deny_write`. Si l'appel est refusé, le modèle lit pourquoi et aucune carte ne s'affiche.
2. Une carte montre la commande, par exemple `gh pr list`. « Toujours » ne couvre que cet appel exact.
3. Le serveur relit les secrets (`.env`, puis son environnement, puis le coffre chiffré). S'il en manque un, le message donne son nom, et rien ne s'exécute.
4. Le démon vérifie les règles une seconde fois, puis lance le programme confiné, sans shell.
5. Les valeurs des secrets sont remplacées par `[REDACTED]` dans la sortie, dans le démon puis dans le serveur.

Un appel `cli_run` s'exécute seul : il attend la fin des autres appels, pour qu'aucun processus de l'agent ne puisse lire l'environnement du programme. Ni `execute_code` ni les sous-agents n'y ont accès.

Chaque appel laisse une ligne dans le journal du serveur, avec le nom de la commande et le préfixe retenu, jamais un argument ni un secret :

```text
neo-server: cli_run github pr create: ok
neo-server: WARNING cli_run github refused (denied)
```

## Limites

- **Ce que `allow` autorise, le modèle peut le faire** avec les droits du jeton : `[api]` ouvre toute l'API. Déclarez le strict nécessaire, et protégez `main` côté GitHub.
- Le masquage reconnaît les valeurs exactes. Une valeur transformée par le programme (base64, découpage) n'est pas reconnue.
- Un programme qui lance lui-même des commandes (alias et extensions de `gh`, hooks de `git`, `-c`) échappe aux règles sur les arguments : n'autorisez pas les sous-commandes qui les ouvrent.

Modèle de menace : [`cli_run`](../contributing/security/threat-model-cli-run.md).
