# Travailler sur du code

`/code` dans un dépôt, et les messages de commit. [La CLI](../cli.md).

## Mode Code : `/code`

`/code` ouvre une session sur un dépôt GitHub ou GitLab, en trois étapes : le **dépôt**, la **branche**, l'**environnement** (*New environment* en crée un sur place : réseau, variables, secrets, script de préparation). Taper filtre la liste ; un nom absent peut être cherché en ligne ; Échap revient à l'étape d'avant.

![CLI : /code, le choix du dépôt](../../assets/screenshots/cli/code.png)

`/code propriétaire/nom [branche] [environnement]` saute les étapes données ; un projet GitLab s'écrit `gitlab:groupe/nom`. Le clone est fait aussitôt, et l'invite rappelle où l'on est : `boutique neo/3f2a1c ❯`.

| Dans la session | Effet |
|---|---|
| `/code` | les changements, et ce qui n'est pas encore poussé |
| `/code diff [fichier]` | le diff depuis le début de la branche |
| `/code push [message]` | pousse ; le message sert à commiter ce qui ne l'est pas |
| `/code pr [--draft] [titre]` | pousse, puis ouvre la pull request (*merge request* sur GitLab) |
| `/code watch [auto\|off]` | suit la PR jusqu'à sa fusion : l'agent corrige les contrôles en échec et répond aux relectures. `auto` : sans demander avant de pousser ou de répondre |
| `/code comments [rm <n>]` | dans une relecture : le brouillon, ou en retirer un commentaire |
| `/code send` | dans une relecture : montre les commentaires, demande, puis les envoie |
| `/code fetch` | récupère ce que d'autres ont poussé |
| `/code end` | termine la session et détruit le dossier ; propose de pousser s'il reste du travail |

Partout : `/code new` (une autre session), `/code list` (passer à une autre), `/code env` et `/code env rm <nom>` (les environnements), `/code login [github\|gitlab]` et `/code logout [github\|gitlab]` (connexion).

![CLI : une session de code](../../assets/screenshots/cli/code-session.png)

`/code review <adresse>` relit la PR de quelqu'un d'autre (`propriétaire/nom#12` marche aussi ; `propriétaire/nom` liste les PR ouvertes) : l'agent prépare des commentaires ligne par ligne, et rien ne part avant `/code send`.

![CLI : la relecture d'une PR](../../assets/screenshots/cli/code-review.png)

Le suivi (`/code watch`) est fait par **neo-server** : il doit tourner sur le même dossier de données, et ses cartes d'accord s'ouvrent dans la WebUI. Ce qu'il fait et ses limites : [web.md](../web.md).

Le dossier est jetable, l'environnement reste ; les secrets suivent les mêmes règles que dans la WebUI (voir [web.md](../web.md)).

## Message de commit : `neo commit`

```bash
git add -p
neo commit                        # propose un message, puis : commiter, modifier, un autre, annuler
neo commit "ferme le ticket 42"   # ce que le diff ne dit pas (raison, ticket, langue)
neo commit -a -y                  # tous les fichiers suivis, sans question
neo commit --print                # le message seul, sur stdout ; rien n'est commité
```

Le modèle lit les changements indexés et les derniers titres du dépôt, pour en suivre le style. `git commit` est ensuite lancé tel quel, dans votre terminal : vos hooks, votre signature et votre éditeur (« modifier ») s'appliquent. Annuler rend le code 1 ; sinon c'est celui de Git.

**Ce qui part au modèle** : la liste des fichiers, le diff (environ 11 000 caractères, partagés entre les fichiers quand il est plus gros), les derniers titres et votre consigne. Le contenu des fichiers sensibles (`.env`, clés privées…) n'est pas envoyé, et les secrets reconnus ailleurs sont masqués. Avec `--server`, c'est le modèle de ce serveur qui écrit ; Git reste sur votre poste.
