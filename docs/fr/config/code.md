# `code` : mode Code

Les sessions sur un dépôt GitHub ou GitLab : leur accès, leurs limites, qui peut s'en servir. Pour s'en servir : [mode Code](../web/code.md). [Toutes les sections](../config.md).

| Clé | Type | Défaut | Rôle |
|---|---|---|---|
| `enabled` | `bool` | `true` | Propose le mode Code (WebUI et `/code`). Il demande aussi `tools.enabled`, `git` sur le serveur et un démon d'outils qui peut [isoler ses commandes](../troubleshooting.md#le-mode-code-ne-peut-pas-isoler-ses-commandes) |
| `token_env` | `string` | `""` | NOM du secret qui porte le jeton GitHub partagé. Vide : `GITHUB_TOKEN`, puis `GH_TOKEN` |
| `client_id` | `string` | `""` | Identifiant d'une *OAuth App* GitHub avec le *device flow* activé : chacun se connecte alors avec son compte. Ce n'est pas un secret |
| `clone_depth` | `u32` | `50` | Commits d'historique d'un clone (`0` : tout) |
| `git_timeout_s` | `u64` | `300` | Durée maximale d'un clone ou d'un push (10..1800) |
| `keep_days` | `u32` | `14` | Le dossier d'une session inactive depuis ce nombre de jours est détruit si tout est poussé (1..365) |
| `branch_prefix` | `string` | `neo/` | Préfixe des branches créées pour une session |
| `api_url`, `web_url` | `string` | GitHub.com | Adresses de GitHub ; les changer toutes les deux pour GitHub Enterprise Server |
| `gitlab.token_env` | `string` | `""` | NOM du secret qui porte le jeton GitLab partagé. Vide : `GITLAB_TOKEN` |
| `gitlab.client_id` | `string` | `""` | Identifiant (*Application ID*) d'une application OAuth GitLab : chacun se connecte alors avec son compte. Ce n'est pas un secret |
| `gitlab.web_url` | `string` | `https://gitlab.com` | Adresse de GitLab ; la changer pour un GitLab hébergé chez vous. Son API est à `<adresse>/api/v4` |
| `watch.enabled` | `bool` | `true` | Propose de suivre la PR d'une session |
| `watch.interval_s` | `u64` | `120` | Pause entre deux passages sur les PR suivies (30..3600) |
| `watch.max_rounds` | `u32` | `5` | Relances de l'agent sans intervention de la personne avant la pause (1..50) |
| `issues.enabled` | `bool` | `true` | Permet de confier les issues d'un dépôt à l'agent, avec une étiquette |
| `issues.interval_s` | `u64` | `120` | Pause entre deux passages sur ces issues (30..3600) ; un webhook l'évite |
| `issues.max_per_day` | `u32` | `10` | Sessions ouvertes par 24 h pour des issues, tous dépôts confondus (1..500) ; les suivantes attendent |
| `watch.authors` | `[string]` | `[]` | Comptes écoutés en plus de ceux qui peuvent écrire dans le dépôt, par exemple un robot de relecture (`nom[bot]` sur GitHub, son nom d'utilisateur sur GitLab) |

**Accès à GitHub.** Le jeton doit pouvoir lire et écrire le contenu des dépôts, et ouvrir des pull requests. Pour suivre une PR il lit aussi ses contrôles (*Checks*, ou à défaut *Actions*) et ses commentaires ; pour les issues confiées à Neo, les issues et les droits des collaborateurs (*Issues* et *Metadata* en lecture).

**Accès à GitLab.** Deux façons, au choix ou ensemble :

- *Un jeton partagé* : dans GitLab, créez un jeton personnel, de projet ou de groupe avec le droit `api` et le rôle *Developer* au moins. Posez-le dans le secret `GITLAB_TOKEN` (Réglages › Configuration).
- *La connexion de chacun* : dans GitLab, *Applications*, créez une application **non confidentielle** avec le droit `api` (l'adresse de redirection est demandée mais ne sert pas : mettez l'adresse de neo). Copiez son *Application ID* dans `code.gitlab.client_id`. Il faut GitLab 17.9 ou plus récent. GitLab limite cette connexion à deux heures : neo la renouvelle seul.

**Où sont les jetons.** La connexion d'une personne passe avant le secret partagé ; elle est gardée dans le coffre (`NEO_VAULT_KEY`). Le jeton reste dans le processus du serveur, qui fait lui-même les clones et les push : ni l'agent ni le démon d'outils ne le voient.

**Secrets d'un environnement.** Ils sont dans le même coffre, un par variable, et exigent `security.redact_tool_output: true`. Règles et limite : [web.md](../web.md).
