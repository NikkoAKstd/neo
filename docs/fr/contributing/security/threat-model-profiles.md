# Modèle de menace : droits par profil

Date : 2026-11-19. Complète `threat-model-approvals.md` (approbations), `threat-model-host-folders.md` (racines) et `threat-model-network-packages.md` (réseau, paquets). Comportement aligné sur les profils d'upstream (un profil = un « bot » avec ses propres droits), défaut prudent.

## Règle (révisée le 2026-11-22) : superposition, dans les deux sens
**Remplace** la règle d'origine « plus strict seulement ». Même fonctionnement qu'upstream, un profil = un « bot » avec sa propre configuration, sauf le `.env` qui reste partagé.

Le `config.yaml` racine reste la politique GLOBALE. Une clé **présente** de `profiles/<id>/config.yaml` **remplace** celle du global, plus permissive ou plus stricte ; une clé **absente** reprend le global. Une valeur invalide est **refusée** (jamais ignorée, jamais appliquée) : à l'écriture (`profiles.configure`, message `permissions_error`) comme à la lecture (fichier modifié à la main : la session n'est pas créée, message clair, aucun chemin dans le message).

| Dimension | Ce que le profil peut dire | Reste borné par |
|---|---|---|
| `approvals.mode` | `manual`, `smart` ou `off`, quel que soit le global | plancher dur |
| `approvals.deny` / `allow` | sa propre liste, qui REMPLACE celle du global (`[]` la vide) | plancher dur (hardline, fichiers sensibles, SSRF) ; motifs validés |
| `approvals.cron_mode` | `deny`, `card` ou `approve` | plancher dur |
| `tools.network` | `deny`, `allowlist` ou `open` | **plafond du démon** (`tools-network`), toujours appliqué à ce que le serveur lui envoie |
| `tools.packages` | `deny` ou `approve` (`approve` exige un registre joignable par le réseau du profil) | plafond réseau du démon |
| `tools.credentials` | ses propres commandes `cli_run` (remplacent celles du global) | validation identique au global ; `.env` partagé |
| `mcp_servers` | ses propres serveurs (remplacent ceux du global) | validation identique au global ; test obligatoire |
| `tools.roots` | un sous-ensemble des racines du global : nom du global, chemin identique, mode `ro` par défaut, jamais plus ouvert que le global ; `[]` = aucune | **décision d'administrateur** : les dossiers de l'hôte sont déclarés dans la config globale ET dans la liste du démon ; un profil choisit parmi eux |
| `models.allowed` | alias de modèles DÉCLARÉS ; absent = tous ; vide refusée | restriction par nature |
| `hooks` | restrictions seulement (jamais un hook de plus) | exécuter des commandes de plus est une décision d'administrateur ; le réseau d'un hook reste le plus strict du global et du profil |

Le **plancher dur** (hardline, fichiers sensibles, SSRF) n'est pas un réglage : il n'existe dans aucune configuration de profil et s'applique à tous les profils, y compris `mode: off` sans `deny` (test `the_hard_floor_still_applies_to_a_profile_that_is_looser_than_the_global_policy`). Une valeur inconnue, une casse différente (`OFF`, `Rw`), une clé inconnue (`yolo`, `tools.socket`), une chaîne qui contient du JSON ou un type inattendu sont des erreurs, pas des valeurs devinées.

### Ce que cette révision change pour la menace
- **Avant** : un profil mal configuré ou compromis ne pouvait pas obtenir plus que le global.
- **Après** : il peut. La barrière devient (1) **seule une personne écrit la configuration d'un profil** (à la main, ou `profiles.configure` par l'app authentifiée) ; ni l'outil `config` de l'agent, ni `profile_create`/`profile_update` n'y accèdent ; (2) le plancher dur et les plafonds du démon restent ; (3) chaque section est validée.
- **Risque nouveau** : toute personne qui peut écrire `profiles/<id>/config.yaml` ou appeler `profiles.configure` peut désormais ouvrir un profil jusqu'au plafond du démon (par exemple `mode: off` avec un réseau ouvert). C'est le même niveau de confiance qu'éditer le `config.yaml` racine.
- **Un `clone_from` ou un import d'archive** copie la configuration du profil source (identifiants et MCP compris) : seules les clés connues et validées sont lues, le reste est ignoré avec un avertissement.

## Application
- La politique effective (global ∧ surcharge) est résolue à `session.create` (et à l'ouverture d'une session de worker Kanban), **gelée dans la base avec la session** (`sessions.policy_json`) et installée avant tout tour, toute reprise et tout `session.info`. Elle est installée **telle que le profil la donne** (plus de recoupement avec le global) : un changement du global après la création d'une session gelée ne l'atteint plus, seul un changement de la configuration du profil s'applique aux NOUVELLES sessions.
- Un profil sans surcharge ne gèle rien : sa session a le global, octet pour octet comme avant (test de non-régression).
- Workers Kanban : politique de LEUR profil. Sous-agents : ils agissent sous l'id stocké de la session parente et trouvent sa politique. Branche d'une session : la politique gelée est copiée. Les jobs cron ont un profil (`cron_jobs.profile`) : leur run s'ouvre dans ce profil, avec sa politique gelée ; un profil disparu ou refusé laisse un run ignoré.
- Cartes : refus du plancher et des `deny`, liste blanche, `smart`, `cron_mode`, paquets suivent la politique de la session. Une approbation « toujours » donnée ailleurs ne dispense pas les cartes d'une session dont le profil a une politique propre.
- Démon : le serveur envoie, à chaque appel d'outil, `net` (celui de la session, qui remplace celui de l'outil) et, pour une surcharge de racines, `hroots` (noms et modes accordés). Le démon garde le **plus strict** de sa liste (`--roots-file`) et de `hroots` : jamais une racine qu'il ne sert pas, jamais un mode plus ouvert que le sien ; un `hroots` mal formé refuse l'appel. Le modèle ne peut pas fixer `net` ni `hroots` (retirés puis posés par le serveur ; testé pour les cinq outils fichiers, `shell_exec`, `execute_code`). Le contrat de confiance du démon ne change pas.
- Prompt système et `session.info` : `approval_mode` est le mode effectif ; seul un profil à surcharge ajoute `permissions` (modes, noms de racines, mode réseau et nombre d'hôtes, jamais un chemin ni le texte d'une règle). Le prompt ne cite que les racines du profil.

## Surface d'écriture
| Canal | Qui | Garde |
|---|---|---|
| édition à la main de `profiles/<id>/config.yaml` | l'administrateur | validé à chaque résolution |
| `profiles.configure` `{permissions}` (`null` efface), `profiles.create` `clone_from` (copie) | l'app authentifiée (humain) | validé AVANT l'écriture, fichier atomique 0600, autres clés conservées |
| outil `config` de l'agent | agent | n'écrit que le `config.yaml` racine ; `profiles.*`, `approvals`, `tools` au plancher (test `the_config_tool_cannot_reach_a_profile_policy`) |
| `profile_create` (agent, carte) | agent | crée un profil SANS surcharge (donc le global) |
| espace de travail du démon | agent | ne contient pas `profiles/` |

## Résiduel accepté
1. **Racines et `shell_exec`** : la restriction de racines d'un profil porte sur les outils fichiers et sur le `cwd` des commandes. Une commande qui vise un chemin absolu voit ce que l'unité du démon expose (résiduel 2 des [dossiers de l'hôte](threat-model-host-folders.md)) ; les cartes, le plancher et la détection d'exfiltration restent la parade.
2. Le pré-contrôle serveur « écriture dans une racine `ro` » ne connaît pas la session : une écriture refusée par le profil seul (racine `rw` du global, `ro` pour le profil) montre une carte, puis le démon refuse.
3. Le yolo par session (réglage humain de `config.set`) saute les cartes sous tout mode, comme sous le global ; il n'a aucun effet sur les runs sans humain.
4. Gel : modifier un profil (resserrer comme ouvrir) ne change pas ses sessions déjà ouvertes (gelées) ; seules les nouvelles sessions prennent la nouvelle configuration. Une session créée avant cette politique, sans politique gelée, est résolue depuis son profil au prochain tour (donc le plus récent, toujours borné par le global).
5. Les politiques en mémoire sont bornées (16 384 sessions) : une session éjectée est réinstallée au tour suivant avant de s'exécuter.
6. `/api/fs/*` (explorateur de fichiers de l'app, humain) n'est pas restreint par profil. `session.info.profile_name` reste `default` (comportement existant).
7. Un profil supprimé puis recréé sous le même nom n'hérite de rien ; ses anciennes sessions gardent leur politique gelée.
8. **Réseau de `cli_run`** : hors `tools.network` (voir `threat-model-cli-run.md`) ; un profil qui déclare ses commandes `gh`/`git` accède à Internet comme le global.
9. **Garde-fous de l'agent inchangés** : `profile_update` ne touche ni aux droits, ni aux identifiants, ni aux MCP, ni aux skills ; les droits resserrés proposés par l'agent restent à faire.
