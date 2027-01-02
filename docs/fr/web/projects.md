# Projets, salons et tâches

Regrouper des conversations, faire travailler des agents ensemble, et planifier. [Toutes les pages sur l'interface](../web.md).

## Projets, espaces partagés et salons

![Projets : dossiers de l'hôte et leurs conversations](../../assets/screenshots/web/projects.png)

Un projet regroupe des conversations autour d'un dossier de travail. À la création, choisissez :

- **un dossier de l'hôte**, déclaré dans `tools.roots` ([donner un dossier](../administration/host-folders.md)) ;
- **un dossier géré par neo** : un espace partagé, où travaillent ses conversations. Supprimer l'espace supprime le projet.

![Nouveau projet : dossier de l'hôte ou dossier géré par Neo](../../assets/screenshots/web/project-new.png)

**Partager.** Partager un projet ne fait que le **montrer**. Le droit sur les fichiers d'un espace est une invitation, donnée agent par agent dans « Partager » : aucun accès, lecture seule, ou lecture et écriture (qui veut aussi dire « peut lancer des commandes »). La fiche du projet montre qui a accès, ses salons, et permet de supprimer l'espace.

![Projet relié à un espace partagé : qui a accès, et salons](../../assets/screenshots/web/workspaces.png)

Un espace sans projet est listé sous « Espaces partagés sans projet » ; « Nouvel espace partagé » en crée un.

**Documents.** Glissez des PDF ou des notes sur la page du projet : ses conversations y cherchent la réponse et citent la page. Voir [Interroger vos documents](../documents.md).

![Projet : les documents déposés](../../assets/screenshots/web/project-documents.png)

Chaque conversation d'un projet (y compris « Sans projet ») a un menu « … » : *Déplacer vers…* et *Supprimer* (avec confirmation) ; le widget « Reprendre » du Dashboard a le même *Supprimer*. La barre latérale du chat garde les autres actions : épingler, renommer, exporter, archiver.

![Projets : menu d'une conversation](../../assets/screenshots/web/projects-delete-menu.png)

**Salons.** Plusieurs agents se répondent par `@handle`. Un salon créé depuis un espace **en suit les membres** : un agent invité y entre, un agent exclu (ou qui quitte l'espace) en sort, avec son historique intact. Un salon aux membres choisis à la main ne suit pas : un bandeau signale l'agent qui a rejoint l'espace et propose un nouveau salon avec les membres actuels.

![Salons : plusieurs agents qui se répondent par @handle](../../assets/screenshots/web/rooms.png)

## Tâches

![Tâches : tableau Kanban](../../assets/screenshots/web/kanban.png)

- **Quatre vues** (le navigateur se souvient du choix) : *Colonnes*, *Liste* (triée par priorité ; cochez des lignes pour changer leur statut ou les assigner d'un coup), *Semaine* et *Calendrier* (glissez une tâche sur un autre jour pour changer son échéance). Une tâche sans échéance reste dans la Liste ; une échéance en retard est signalée en orange.
- **Saisie rapide** : `Titre !! @agent #étiquette ^vendredi`. `!` à `!!!` donne la priorité, `@nom` l'agent s'il existe, `#mot` une étiquette (dix au plus, en minuscules), `^jour` l'échéance (`aujourd'hui`, `demain`, un jour de la semaine, `2026-12-20` ou `20/12`). Un mot non reconnu reste dans le titre.
- **Enchaînement** : la fiche d'une tâche liste ce qu'elle attend (« ne plus attendre » retire le lien) et ce qui suit. *Ajouter une suite* crée une tâche qui attend la première. *Découper* prend une sous-tâche par ligne (vingt au plus, puces et numéros ignorés), les crée avec le même agent et fait attendre la tâche jusqu'à ce qu'elles soient finies.
- **Outils du tableau** : l'état (compteurs, diagnostics, workers actifs avec arrêt), l'orchestration (orchestrateur, agent par défaut, découpage automatique, promotion des sous-tâches), les descriptions d'agents (« Rédiger avec l'IA »), l'export, l'import, le renommage et l'archivage.
- **Outils d'une tâche** : *Rédiger le cahier des charges* et *Découper avec l'IA* (tâches à trier), *Estimer*, le journal de travail, la réaffectation, l'inspection ou l'arrêt d'un run en cours, les pièces jointes.

API : `due` (secondes Unix ou `null`) et `labels` s'écrivent par `POST`/`PATCH /api/plugins/kanban/tasks` ; les enchaînements par `POST` et `DELETE /api/plugins/kanban/links` (le lien refuse les cycles).

![Tâches : enchaînement et découpage](../../assets/screenshots/web/kanban-task-chain.png)

![Tâches : vue Liste](../../assets/screenshots/web/kanban-list.png)

![Tâches : vue Semaine](../../assets/screenshots/web/kanban-week.png)

![Tâches : outils du tableau](../../assets/screenshots/web/kanban-tools.png)

![Tâches sur téléphone : outils du tableau](../../assets/screenshots/web/kanban-tools-mobile.png)

![Tâches : outils d'une tâche](../../assets/screenshots/web/kanban-task-tools.png)

![Tâches sur téléphone : outils d'une tâche](../../assets/screenshots/web/kanban-task-tools-mobile.png)

## Tâches récurrentes

En [mode entreprise](../enterprise.md#les-tâches--au-nom-de-qui-elles-travaillent), chaque tâche planifiée ou du tableau montre au nom de qui elle travaille ; on y choisit qui lit ses résultats, on la confie ou on accepte celle qui est proposée.

![Récurrentes : tâches planifiées](../../assets/screenshots/web/cron.png)

La planification se choisit (chaque jour, certains jours, chaque mois, toutes les N heures, une seule fois…) et se relit en clair avant d'enregistrer ; **Avancé** garde le cron à cinq champs. Une tâche créée ici suit **le fuseau de votre navigateur** ; une tâche créée ailleurs garde le sien, affiché quand il diffère (« heure de UTC »), et l'éditeur propose de la passer dans le vôtre.

- Une tâche peut travailler dans un **espace partagé** (champ « Espace de travail »), sans rien déclarer dans `tools.roots`. Son agent doit en être owner ou membre, sinon l'exécution échoue avec un message clair : elle n'écrit jamais ailleurs. Sans choix : l'espace privé de l'agent.
- Elle peut livrer son résultat dans un salon.
- Elle peut aussi partir à l'appel d'une adresse (GitHub, une alerte, un formulaire) : [webhooks entrants](../webhooks.md).

### Vérifier avec un script, sans modèle

Une tâche peut lancer un script avant d'appeler un modèle, ou à sa place. Déposez le fichier dans `<données>/cron-scripts/` (un nom finissant par `.sh` ou `.py`, 16 Kio au plus, appartenant à l'utilisateur du serveur ou à root, modifiable par personne d'autre), puis demandez à un agent de l'utiliser dans une tâche planifiée, par son nom :

| Option | Effet |
|---|---|
| `monitor` | le script passe d'abord ; si sa sortie n'a pas changé depuis la dernière fois, l'exécution est sautée et aucun modèle n'est appelé |
| `script` | sa sortie est ajoutée à la consigne de la tâche |
| `script` avec `no_agent` | le script seul : sa sortie est le résultat, et une sortie vide n'envoie rien |

La carte d'approbation montre le début du script et l'empreinte du fichier : un fichier modifié depuis n'est pas lancé, et l'exécution le dit. Les scripts s'exécutent isolés, sous les règles réseau des outils. `cron.agent.scripts` les désactive. L'écran des récurrentes ne permet pas encore de les choisir.

L'onglet **Résultats** est la boîte de réception des exécutions terminées : les non lues sont comptées sur le menu, « Répondre » reprend la conversation de l'exécution, « Tout marquer comme lu » vide le compteur (commun à tous les utilisateurs du serveur).

![Récurrentes : résultats des exécutions](../../assets/screenshots/web/cron-inbox.png)
