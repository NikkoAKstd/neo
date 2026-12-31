# Espaces de travail

Où l'agent écrit, et qui peut le lire. Dans l'interface, un profil s'appelle un **agent**.

## Trois sortes d'espaces

| Espace | Clé | Accès |
|---|---|---|
| Espace d'un profil | `p_<profil>` | le profil seul |
| Espace partagé | `s_<nom>` | un propriétaire, et des membres `ro` ou `rw` |
| Session de code | `c_…` | la session, le temps qu'elle dure ([architecture](../architecture.md#8-mode-code-cratesserversrccode)) |

Une session n'a pas de dossier à elle : elle travaille dans l'espace de son profil, ou dans l'espace partagé qu'elle a choisi. Le serveur remplace l'identifiant de session par cette clé avant de parler au démon (`ToolClient::set_workspace_resolver`, `ProfileWorkspaces`). Au démarrage, le démon supprime les dossiers dont la clé n'a pas une forme connue.

Le `HOME` des outils est l'espace du profil : il est stable d'une conversation à l'autre.

## Un démon par profil

Sur un serveur Linux, c'est le réglage d'office (`install.sh`) : avec `tools.profile_socket: /run/neo-tools/{profile}.sock`, chaque profil a son démon, son utilisateur Linux et sa socket, et le noyau fait la séparation. Sans ce réglage (`--single-tools-daemon`, développement, Docker), un seul démon sert tous les profils et seule la vérification des chemins les sépare.

La reprise d'une installation à démon unique est faite par `deploy/neo-agent-accounts.sh` : `neo db agent-folders` dit quels dossiers appartiennent à quel agent.

Pourquoi un démon par profil, et pas un démon unique qui changerait d'utilisateur : il lui faudrait `CAP_SETUID`, donc une faille du démon donnerait le droit d'usurper n'importe quel profil. Ici, aucun service n'a de capacité.

- `neo-tools.service` sert le profil `default` ; `neo-tools@<profil>` les autres (utilisateur `neo-p-<profil>`).
- Un démon lancé avec `--profile NOM` n'accepte que `p_NOM` et les espaces partagés `s_*`.
- Un profil sans démon est **refusé** avec la commande à lancer : pas de repli silencieux sur une isolation plus faible.
- Le nom d'un profil qui a son démon est limité à 20 caractères (un nom d'utilisateur Linux en a 32 au plus).
- Chaque démon actif a ses propres plafonds (400 Mo) et ne s'arrête pas quand il est inactif.

Créer un utilisateur Linux demande root. Deux façons (`install.sh` active la seconde) :

- `sudo neo-provision-profile <nom>`, à la main ;
- `neo-provisioner`, lancé par systemd **une fois par connexion**, n'exécute qu'un script fixe avec un nom validé. Voir son [modèle de menace](../security/threat-model-provisioner.md).

## Espaces partagés

L'espace vit dans le démon de son **propriétaire**. Le serveur y route les appels des membres et applique leur rôle. Il n'y a donc aucun droit Linux à changer à chaque invitation.

- `ro` : lire (`READONLY_TOOLS`) ; tout le reste est refusé.
- `rw` : écrire **et lancer des commandes sous l'utilisateur du propriétaire**. Ces commandes voient aussi son espace privé : inviter en `rw`, c'est faire confiance à ce niveau.
- Exclure un membre ou supprimer l'espace prend effet au prochain appel d'outil : la session retourne à l'espace de son profil.
- 64 membres par espace, 64 espaces par propriétaire.

RPC : `workspaces.shared.list|create|invite|kick|leave|delete`, `session.workspace.use {session_id, name}`. Code : `crates/store/src/shared_workspaces.rs`.

**Projets.** Relier un projet à un espace partagé, puis partager le projet, ne fait que le **montrer**. Le droit aux fichiers est toujours une invitation explicite.

**Tâches planifiées.** Une tâche peut travailler dans un espace partagé (`workspace`). L'appartenance est revérifiée à chaque exécution : si le profil a quitté l'espace, l'exécution échoue au lieu d'écrire dans l'espace privé.

## Salons

Un salon créé depuis un espace partagé a pour membres son propriétaire et ses membres. À chaque tour, la session cachée d'un agent est placée dans cet espace, avec son rôle.

- **Réglages** (`groups.settings`) : effort, vitesse et mode d'approbation valent pour tous les membres. Il n'y a pas de choix du modèle : chaque profil garde le sien.
- **Longueur** : `rounds` et `member_messages`, sinon `rooms.max_rounds` et `rooms.max_member_messages`. Un salon **ouvert** n'a pas ces plafonds ; il peut avoir une durée. Dans tous les cas, `rooms.max_turns_per_day` borne le coût.
- **Déclencheurs** : une tâche planifiée (`deliver: room:<id>`) ou un tableau Kanban (`kanban_board`) peut poster un message automatique, qui lance une discussion. `rooms.max_trigger_posts_per_hour` les limite. L'agent ne peut pas choisir un salon comme destination : une personne le fait.

## Plugins

Le code d'un plugin n'est jamais installé depuis le bac à sable : `neo plugins install` y est refusé. L'installation est faite par le serveur, dans `<données>/plugins`, à la demande d'une personne, ou de l'agent par l'outil `plugin_install`.

- Cet outil n'existe que si `plugins.install.enabled` vaut `true`. Chaque installation demande une carte, sans « toujours ».
- Il n'**active** jamais un plugin : une personne le fait.
- `profiles` limite les profils qui voient ses skills (`plugins/scopes.json`). Un plugin qui apporte des serveurs MCP est global : une portée restreinte est refusée.

**Texte d'amorce.** Un plugin actif peut déclarer `bootstrap: FICHIER.md` (8 Kio au plus). Son texte est ajouté au message système à chaque tour, entre des délimiteurs : il survit donc à la compression du contexte. Un texte trop gros est refusé, jamais coupé. Le hook `post_compact`, lui, est informatif et ne peut rien injecter.
