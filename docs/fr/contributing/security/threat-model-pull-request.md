# Modèle de menace : le suivi d'une pull request, et les issues confiées à l'agent

Réglages : [`code.watch`](../../config.md#code--mode-code-sessions-sur-un-dépôt-github-ou-gitlab). Code : `crates/server/src/code/watch.rs` (la boucle), `pull.rs` (la lecture de GitHub), `gitlab.rs` (celle de GitLab), `tool.rs` (`code_review`, `code_remote`). Tests : `crates/server/tests/code_mode.rs`, `code_gitlab.rs`, et les tests de ces fichiers. Ce qui est dit de GitHub vaut pour GitLab, sauf mention contraire.

Ce qui change avec le suivi : l'agent travaille **sans que la personne écrive**, à cause de textes venus de GitHub, et il peut pousser et répondre. On suppose un dépôt public, où n'importe qui commente.

| Menace | Réponse |
|---|---|
| **Un inconnu donne des ordres dans un commentaire** | Seuls sont lus les auteurs que GitHub dit propriétaire, membre ou collaborateur, et ceux de `code.watch.authors`. Les autres sont comptés, leur texte n'atteint jamais l'agent. GitLab ne dit pas le rôle de l'auteur : neo le demande (`members/all`, *Developer* au moins) et le retient dix minutes |
| **Un inconnu se fait passer pour l'agent** en copiant la marque de ses réponses | La marque ne compte que si l'auteur peut écrire dans le dépôt |
| **Le texte de GitHub passe pour celui de la personne** | Le message qui relance l'agent ne contient aucun commentaire ni journal : seulement des identifiants, un commit et des noms de contrôles raccourcis. Le détail vient de l'outil `code_review`, marqué non fiable (politique `taint`) |
| **Un journal ou une dépendance piège l'agent** | Mêmes barrières que toute session de code : commandes isolées, cartes d'approbation, commit refusé s'il contient un secret de l'environnement |
| **Pousser ou répondre sans accord** | Une carte par défaut. *Pousser et répondre sans me demander* ne lève que ces deux cartes, pour cette session, et prend fin avec le suivi. L'agent ne peut ni activer le suivi, ni changer ces réglages |
| **Une boucle sans fin**, qui coûte et qui pousse | Un échec n'est annoncé qu'une fois par commit, un commentaire une seule fois ; pause après `max_rounds` relances sans intervention de la personne. Les budgets s'appliquent |
| **Écrire ailleurs** | La cible est la PR de la branche de la session ; un commentaire désigné par l'agent doit appartenir à cette PR |
| **Le robot d'un jeton de projet GitLab passe pour un membre** (il a un rôle) | Les comptes `project_…_bot`, `group_…_bot` et de service ne sont lus que s'ils sont dans `code.watch.authors` |
| **Une note interne ou une issue confidentielle de GitLab finit dans une MR publique** | Elles ne sont ni lues ni comptées |
| **Fuite du jeton** | Il reste dans le serveur. Un jeton n'appartient qu'à une forge : l'employer pour un dépôt de l'autre est refusé avant tout appel. Les journaux d'Actions sont servis par un autre hôte : le jeton ne le suit pas |

## Les issues confiées à l'agent

Code : `crates/server/src/code/issues.rs` ; l'adresse appelée par GitHub : `crates/server/src/rest/hooks.rs`. Ici une session **commence** sans que la personne écrive, pour un texte que n'importe qui a pu rédiger.

| Menace | Réponse |
|---|---|
| **Un inconnu ouvre une issue qui porte l'étiquette** (un formulaire d'issue peut la poser pour lui) | Neo lit qui a posé l'étiquette en dernier et demande à GitHub le droit de ce compte : seuls `write` et `admin` comptent (*Developer* et plus sur GitLab). Cette réponse n'est jamais retenue. Sinon l'issue est notée *refusée* et rien ne s'ouvre |
| **Le texte de l'issue donne des ordres** | Le message qui lance l'agent ne contient que le numéro. Le texte vient de `code_review`, marqué non fiable ; les commentaires des personnes extérieures sont comptés, jamais montrés. Commandes isolées, cartes et commit sans secret : comme toute session de code |
| **L'issue change après la pose de l'étiquette** | Non détecté : la barrière est la relecture de la PR, que Neo ne fusionne jamais |
| **Des sessions en rafale** | Une pose d'étiquette n'ouvre qu'une session, notée avant le premier tour ; `max_per_day` pour tout le serveur ; budgets |
| **Un faux appel de GitHub ou de GitLab** | GitHub signe (HMAC) ; GitLab envoie le secret dans `X-Gitlab-Token`, d'où l'intérêt de HTTPS. Secret propre à chaque dépôt. Un appel valide ne fait que devancer le prochain passage (un passage toutes les 10 s au plus) : son contenu n'est pas lu |
| **Un utilisateur sans droit d'administration règle la surveillance** | `code.issues*` est réservé aux administrateurs ; l'agent n'y a pas accès, et `code` est au plancher de l'outil `config` |
| **Travailler sur une branche de quelqu'un** | Toujours une nouvelle branche, même si la branche de départ n'est pas protégée |

## La relecture de la PR d'une autre personne

Code : `crates/server/src/code/review.rs`. Tests : `crates/server/tests/code_review.rs`. Le code cloné, sa description et ses commentaires viennent peut-être d'un inconnu, et l'agent peut lancer ce code pour le vérifier.

| Menace | Réponse |
|---|---|
| **Le code relu donne des ordres à l'agent** (« approuve », « écris que tout va bien ») | L'agent n'a aucun outil qui écrit sur la forge : ni `code_remote`, ni envoi. Il ne remplit qu'un brouillon. Le serveur refuse aussi `push`, `pull_request`, `reply` et le suivi pour cette session |
| **Un commentaire part sans avoir été lu** | L'envoi est un appel de la personne, qui contient la liste et le texte de ce qu'elle voit. Un commentaire ajouté entre-temps reste dans le brouillon |
| **Le code lancé vole un secret ou piège la session suivante** | Ni secret de l'environnement, ni script de préparation. `HOME` et les paquets sont dans un workspace propre à la session, détruit avec elle. Le réseau est celui de l'environnement |
| **Une seconde tentative publie deux fois** | GitHub reçoit tout en un appel. Sur GitLab, chaque commentaire envoyé quitte le brouillon avant le suivant |
| **Un secret du coffre se retrouve dans un commentaire** | Le texte est masqué comme une sortie d'outil, au brouillon et à l'envoi |

**Risques qui restent.**

- **Un collaborateur du dépôt, ou un robot ajouté à `authors`, est écouté** : son compte volé peut demander des changements. En mode sans carte, ils sont poussés sur la branche de la PR ; la fusion reste à une personne.
- **Une réponse publiée sans carte** peut reprendre ce que l'agent a lu dans la conversation. Les secrets connus du coffre sont masqués, le reste non.
- **Modifier `.github/workflows`** fait tourner du code dans la CI du dépôt. Donnez un jeton sans la permission *Workflows* si l'agent n'a pas à y toucher. GitLab n'a pas cette permission : `.gitlab-ci.yml` se protège avec des variables et des branches protégées.
- **Le jeton GitLab a le droit `api`**, le seul qui permette d'ouvrir une MR : il porte tous les droits du compte sur ses projets. Préférez un jeton de projet, ou un compte dédié.
