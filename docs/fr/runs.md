# Tours interrompus, et comment les reprendre

Un long tour peut être coupé par un redémarrage, une mise à jour ou une panne. neo note chaque tour au fur et à mesure : vous voyez ce qui s'est passé et vous reprenez, **sans qu'une commande soit relancée dans votre dos**.

## Ce qui est enregistré

Pour chaque tour d'un agent, sur le serveur ou mené par `neo` dans le terminal ou dans un éditeur :

- son état : `running`, `completed`, `failed`, `cancelled` (vous l'avez arrêté), `interrupted` (le serveur l'a arrêté), `needs_reconciliation`, `resumed`, `abandoned` ou `superseded` (la conversation a continué sans lui) ;
- pour chaque appel d'outil : l'outil, son état et une empreinte SHA-256 de ses arguments. Les arguments et les résultats restent dans la conversation, comme avant ; **aucun secret ni aucune donnée n'est copié dans le journal d'exécution**.

Un appel est marqué comme lancé, sur disque, **avant** que son outil soit invoqué. Si cela ne peut pas être écrit, l'appel n'a pas lieu.

| État d'un appel | Signification |
|---|---|
| `succeeded`, `failed` | il est terminé, son résultat est dans la conversation |
| `not_run` | il n'a jamais commencé |
| `interrupted` | il a été coupé, mais il ne fait que lire (fichiers, recherche, web) : le refaire ne change rien |
| `unknown_outcome` | il avait commencé et rien ne dit s'il a eu un effet |
| `reconciled_done`, `reconciled_not_done` | vous avez vérifié |

Les commandes, les écritures de fichiers, les outils MCP, la délégation et tout ce qui n'est pas dans la liste de lecture seule sont traités comme ayant un effet, quoi qu'ils déclarent d'eux-mêmes.

## Après un redémarrage

Avant que quoi que ce soit ne démarre, le serveur examine les tours encore en cours. Il écrit dans la conversation les résultats manquants (« issue inconnue », « non lancé »), pour que le modèle ne prenne jamais un appel inconnu pour un appel qui n'a pas eu lieu. **Il ne reprend rien de lui-même.**

## Reprendre

Dans l'interface web, une conversation dont le dernier tour a été coupé montre une carte avec ses appels : dites ce qu'il en est des appels inconnus, puis **Reprendre** ou **Abandonner**.

![Un tour coupé par un redémarrage : ce qu'on sait de ses appels, et ce qu'on peut en faire](../assets/screenshots/web/chat-interrupted.png)

Dans un terminal (`neo --resume` et `neo --continue` signalent qu'un tour attend) :

| Commande | Effet |
|---|---|
| `neo sessions runs <ID>` | les derniers tours de la conversation et leurs appels |
| `neo sessions reconcile <ID> <APPEL> --done` ou `--not-done` (`--note` facultative) | vous dites si un appel inconnu a eu un effet |
| `neo sessions resume <ID>` | l'agent reprend, dans ce terminal |
| `neo sessions abandon <ID>` | rien ne sera repris |

La même chose, en méthodes JSON-RPC de l'API WebSocket. `session.resume` renvoie un objet `interrupted_run` quand un tour vous attend.

| Méthode | Paramètres | Effet |
|---|---|---|
| `run.list` | `session_id` | les derniers runs de la conversation et leurs appels |
| `run.reconcile` | `session_id`, `run_id`, `step`, `happened` (true ou false), `note` (facultative) | vous dites si un appel inconnu a eu un effet |
| `run.resume` | `session_id`, `run_id` | l'agent reprend dans la même conversation |
| `run.abandon` | `session_id`, `run_id` | rien ne sera repris |

Un run avec un appel inconnu ne peut pas être repris tant que vous ne l'avez pas réconcilié. Il n'y a pas de réponse par défaut.

La reprise est un tour ordinaire de la même conversation :

- mêmes outils et permissions, figés avec la conversation ; mêmes cartes d'approbation. Les approbations données « pour cette session » ne sont gardées qu'en mémoire : **on vous les redemande après un redémarrage** ;
- le mode plan, s'il était actif, l'est de nouveau ;
- un appel que vous avez déclaré fait est refusé si l'agent le redemande avec les mêmes arguments ; un appel qui avait réussi avant la coupure est refusé la première fois, avec une explication ;
- elle est refusée si la conversation a changé depuis l'arrêt du run.

## Le terminal et l'éditeur

Un tour mené par `neo` lui-même est écrit comme un tour du serveur. Tant que son processus vit, personne ne le reprend à sa place : il tient un verrou dans `run-owners/` du dossier de données. Une fois le processus disparu (terminal fermé, plantage, `kill`), la commande `neo` suivante, ou le serveur, ferme le run comme interrompu. Avec une base partagée par plusieurs machines, un tour n'est fermé que par la machine qui le menait.

Les tours planifiés et Kanban sont enregistrés aussi, mais ne se reprennent pas à la main : leur propre planificateur décide de les relancer.

## Garanties et limites

- neo **n'offre pas l'exécution « exactement une fois »**. Une commande a pu s'exécuter au moment où le serveur s'est arrêté ; seule la vérification de l'état réel le dit. C'est ce que signifie `unknown_outcome`.
- Le démon des outils est un processus séparé : une commande peut encore y tourner après la disparition du serveur.
- Le refus des appels répétés compare l'outil et les arguments. Le même effet obtenu autrement (autre commande, autre écriture d'un chemin) n'est pas détecté.
- Un outil qui répond « erreur » a pu agir en partie ; il est noté `failed`, comme le modèle l'a vu.
- Non enregistrés : les modèles servis par un harnais externe (`engine-*`), qui mènent leur propre boucle d'outils.
- Les sous-agents sont couverts par l'appel de leur parent (`delegate_task`, `fan_out`) ; ils gardent [leurs propres traces](cli/commands.md#conversations).
- Les 50 derniers runs de chaque conversation sont conservés, et supprimés avec elle.

## Stockage

Deux tables, `agent_runs` et `agent_run_steps` (migration 101, SQLite et PostgreSQL), appliquées au démarrage. Un neo plus ancien refuse une base migrée par un plus récent : faites une [sauvegarde](migration.md) avant de revenir en arrière. Les tours antérieurs à la mise à jour n'ont pas de trace.
