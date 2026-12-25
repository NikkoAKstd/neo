# Ce que l'agent crée seul

## Skills

L'agent apprend de son travail : par défaut, il écrit ses skills sans demander.

| Clé de `skills` | Défaut | Effet |
|---|---|---|
| `agent_create` | `true` | l'outil `skill_create` existe |
| `agent_manage` | `true` | l'agent améliore ses propres skills (`skill_manage`) |
| `agent_create_approval` | `false` | `true` : une carte par skill |
| `agent_created_enabled` | `true` | un skill créé sert tout de suite |
| `creation_nudge_interval` | `10` | relecture de la conversation tous les 10 appels d'outils ; `0` : jamais |

Deux mécanismes l'y poussent : une consigne du prompt système (`AUTHORING_GUIDANCE`) et la **relecture** (`skill_review.rs`). Celle-ci est un appel séparé du modèle, après le tour, avec les seuls outils de skills. Elle ne touche ni à la conversation ni à son cache.

**Le risque** : un skill est lu par chaque session. Un texte hostile lu pendant une conversation pourrait en inspirer un, qui survivrait à cette conversation. Ce qui le limite :

- ses skills vont dans `skills/agent/`, 50 au plus, 6 Kio chacun ; aucun skill existant n'est remplacé ;
- un filtre refuse les motifs connus d'injection, les clés en clair, les caractères invisibles et les suites de 64 caractères alphanumériques ;
- un skill écrit par une personne demande toujours une carte : la relecture, qui ne peut pas en montrer, ne peut donc pas y toucher ;
- ni une tâche planifiée, ni un sous-agent, ni `execute_code` n'ont ces outils ;
- ces clés sont au plancher : l'agent ne peut pas les changer.

Le filtre est une liste de motifs : il n'arrête pas une paraphrase. Pour tout relire : `agent_create_approval: true`, `agent_created_enabled: false`, `creation_nudge_interval: 0`. La carte montre alors le contenu entier, chaque ligne préfixée par `│ ` pour qu'aucune ne puisse imiter la carte.

**Activation.** Le catalogue est commun, l'activation est par profil : la ligne du profil, sinon la ligne globale, sinon `skills.disabled`.

## Agents (profils)

Désactivé par défaut (`profiles.agent_create: true` pour l'ouvrir). Les outils sont alors `profile_create`, `profile_update` et `project_share`.

- Chaque appel montre une carte **complète** (persona entière, ancienne et nouvelle valeur), sans « pour la session » ni « toujours ».
- L'agent ne donne qu'un nom, un modèle **déjà déclaré**, une description et une persona : ni identifiants, ni droits.
- Il ne peut ni choisir le profil d'une session, ni modifier le profil `default`.
- `project_share` ne porte que sur les projets du profil de la session, et ne donne aucun accès aux fichiers.
- 32 profils au plus.

Tests : `crates/extensions/tests/skill_create.rs`, `crates/server/tests/agent_create.rs`, `crates/server/tests/project_share_tool.rs`.
