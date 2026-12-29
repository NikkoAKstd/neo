# Mode Code : travailler sur un dépôt GitHub ou GitLab

[Toutes les pages sur l'interface](../web.md).

L'entrée **Code** du rail ouvre des sessions liées à un dépôt GitHub ou GitLab. Une session travaille dans une copie neuve du dépôt ; le dossier est **détruit** quand elle se termine. Ce qui est poussé reste sur GitHub ou GitLab, l'environnement reste dans Neo, et rien d'autre.

Sur GitLab, on parle de *merge request* : l'écran écrit alors **MR** au lieu de **PR**. Tout ce qui suit vaut pour les deux.

![Code : les sessions en cours, et le choix de l'environnement, du dépôt et de la branche](../../assets/screenshots/web/code.png)

**Trois champs** au-dessus de la saisie : l'environnement, le dépôt, la branche. Le dernier choix est repris. Le dépôt se cherche par son nom ; un dépôt public hors de la liste s'écrit en entier : `propriétaire/nom` pour GitHub, `gitlab:groupe/sous-groupe/nom` pour GitLab. Si la branche choisie est la branche par défaut ou une branche protégée, Neo travaille sur une **nouvelle branche** (`neo/…`) ; sinon il travaille directement sur celle que vous avez choisie.

## Une session

Le clone est fait par le serveur avant le premier message, sans passer par l'agent. La barre au-dessus de la saisie dit où l'on est, ce qui a changé (un clic montre les fichiers et leur diff), et porte *Pousser* et *Créer la PR*. L'agent peut aussi pousser et ouvrir la PR lui-même, avec l'outil `code_remote` (une carte demande votre accord). Il n'a jamais le jeton.

![Code : une session et ses changements](../../assets/screenshots/web/code-session.png)

![Code sur téléphone](../../assets/screenshots/web/code-mobile.png)

**Terminer.** *Terminer la session* (ou l'archiver) détruit le dossier. S'il reste du travail non poussé, Neo le dit et propose de pousser d'abord. Une session restée sans activité `code.keep_days` jours perd son dossier seulement si tout est poussé ; il est recloné au message suivant.

## Suivre la PR

Une fois la PR ouverte, *Suivre* demande à Neo de la surveiller jusqu'à sa fusion, même page fermée. Il se remet au travail quand un contrôle échoue, qu'un conflit apparaît ou qu'une personne commente : il lit le journal, corrige, pousse et répond dans le fil.

![Code : une PR suivie](../../assets/screenshots/web/code-watch.png)

![Code : une MR de GitLab, suivie](../../assets/screenshots/web/code-gitlab.png)

- **Qui est écouté** : les personnes qui peuvent écrire dans le dépôt, et les comptes ajoutés dans `code.watch.authors` (un robot de relecture, par exemple). Les commentaires des autres sont comptés, jamais lus par l'agent. Sur GitLab, « pouvoir écrire » commence au rôle *Developer*, hérité d'un groupe ou non ; les notes internes sont laissées de côté.
- **Votre accord** : par défaut, une carte attend avant chaque push et chaque réponse. *Pousser et répondre sans me demander* lève ces deux cartes, pour cette session seulement. Les réponses sont publiées avec le compte du jeton.
- **La limite** : après `code.watch.max_rounds` relances sans vous (5 par défaut), le suivi se met en pause et le dit. *Reprendre*, ou un message de votre part, repart à zéro.
- Neo ne fusionne jamais la PR, et ne rouvre rien : c'est à vous.

## Relire la PR de quelqu'un d'autre

*Relire une PR*, dans l'accueil du mode Code : collez l'adresse de la PR (ou de la MR), ou choisissez-la dans un dépôt. Neo la lit et prépare des commentaires, chacun sur sa ligne. **Rien n'est publié à ce moment-là** : ouvrez le brouillon, corrigez, retirez, puis envoyez.

![Code : le brouillon d'une relecture](../../assets/screenshots/web/code-review.png)

- **Ce qui part** : exactement ce que vous voyez, sous votre compte. Neo commente ; il n'approuve pas et ne bloque pas la PR.
- **Pendant la relecture** : dites-lui ce qui compte (« regarde surtout la sécurité »), il complète le brouillon.
- **Si l'auteur pousse** : le dossier et le brouillon suivent. Un commentaire dont la ligne a disparu passe dans le message général.
- **Par prudence** : le code vient d'une autre personne. La session ne peut rien pousser, n'a pas les secrets de l'environnement, et ne lance pas le script de préparation.

## Confier des issues à neo

Un administrateur choisit un dépôt et une étiquette (`neo` par défaut) dans l'accueil du mode Code. Ensuite, poser cette étiquette sur une issue ouverte suffit : Neo ouvre une session, lit l'issue, fait le travail sur une nouvelle branche (`neo/issue-12-…`), propose une PR qui ferme l'issue, puis suit cette PR.

![Code : les issues confiées à Neo, et la session et la PR de chacune](../../assets/screenshots/web/code-issues.png)

- **Qui peut demander** : l'étiquette ne compte que si la personne qui l'a posée peut écrire dans le dépôt. Neo le vérifie auprès de GitHub ou de GitLab ; une étiquette mise par un formulaire d'issue, ou par une personne au rôle *triage* (*Reporter* ou *Planner* sur GitLab), est signalée et n'ouvre rien.
- **Votre accord** : par défaut, une carte attend avant chaque push et avant la PR. *Pousser, ouvrir la PR et répondre sans me demander* lève ces cartes pour ces sessions. Les autres commandes suivent votre politique d'approbation.
- **Relancer** : retirez l'étiquette et reposez-la. Une même pose n'ouvre jamais deux sessions.
- **La limite** : `code.issues.max_per_day` sessions par 24 heures (10 par défaut), tous dépôts confondus. Les issues suivantes attendent, et l'écran le dit.
- Les sessions appartiennent à la personne qui a choisi le dépôt, et utilisent son accès. Les issues confidentielles de GitLab ne sont pas prises.

**Être prévenu tout de suite.** Neo regarde le dépôt toutes les `code.issues.interval_s` secondes. Pour ne pas attendre, ouvrez une adresse dans le même écran et collez-la avec son secret dans *Settings › Webhooks* du dépôt :

| | Réglages du webhook | Événements |
|---|---|---|
| **GitHub** | type `application/json` | *Issues*, *Check runs*, *Issue comments*, *Pull request reviews* |
| **GitLab** | le secret va dans *Secret token* | *Issues events*, *Pipeline events*, *Comments*, *Merge request events* |

L'appel ne sert qu'à réveiller Neo : son contenu n'est pas lu. Le serveur doit être joignable par GitHub ou GitLab : voir [webhooks](../webhooks.md).

## L'environnement et ses secrets

**L'environnement** est gardé d'une session à l'autre : le réseau des commandes, les variables, un script de préparation (lancé dans chaque clone) et ce qui est installé (paquets, `~`).

![Code : un environnement, thème clair](../../assets/screenshots/web/code-environment-light.png)

**Variables et secrets.** *Ajouter une variable* ajoute une ligne nom / valeur ; coller un fichier `.env` dans le nom remplit plusieurs lignes. La case **Secret** range la valeur dans le coffre chiffré (il faut une clé : `NEO_VAULT_KEY`, par exemple le résultat de `openssl rand -base64 32`, dans l'environnement du service) :

- la valeur ne revient plus jamais à l'écran ; pour la changer, tapez-en une nouvelle ;
- les commandes la reçoivent comme une variable d'environnement ;
- elle est masquée (`[REDACTED]`) dans tout ce que l'agent lit, y compris en base64, en hexadécimal ou encodée pour une URL. L'agent connaît son nom, pas sa valeur ;
- un commit qui la contient n'est pas poussé ;
- si `security.redact_tool_output` est coupé, les commandes ne la reçoivent plus.

**La limite** : une commande qui reçoit un secret peut l'utiliser, donc aussi le transformer d'une façon que le masquage ne reconnaît pas (le découper, le chiffrer), ou l'envoyer à un hôte joignable. Donnez des clés de test ou à portée réduite, et limitez le réseau de l'environnement à une liste d'hôtes.

## L'accès

**L'accès** vient de la connexion de la personne, si l'application OAuth est réglée, sinon d'un secret partagé du serveur. Les deux forges peuvent servir en même temps : leurs dépôts sont dans la même liste. Marche à suivre : [config.md](../config/code.md).

| | Connexion de chacun | Secret partagé |
|---|---|---|
| **GitHub** | *Se connecter avec GitHub*, avec `code.client_id` | `GITHUB_TOKEN` ou `GH_TOKEN` |
| **GitLab** | *Se connecter avec GitLab*, avec `code.gitlab.client_id` | `GITLAB_TOKEN` |

**Et les projets ?** Un dépôt cloné dans un projet Neo fonctionne comme avant : le dossier est gardé, et l'agent passe par ses outils habituels.
