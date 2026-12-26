# Bifurquer une conversation avec ses fichiers

Copier une conversation jusqu'à un message ne suffit pas : ses outils ont écrit des fichiers depuis. Le modèle croirait qu'un fichier n'existe pas encore, alors qu'il existe.

`session.branch {session_id, count?, name?, workspace: true}` donne à la copie **son propre espace, tel qu'il était au dernier message copié**. Sans `workspace`, la copie travaille dans l'espace d'origine. La WebUI et la CLI (`/fork`) le demandent toujours.

```json
{"status": "forked", "name": "fork-3f9a…", "copied": 41, "rewound": 3, "removed": 2,
 "uncertain": ["build.log"], "uncertain_total": 1, "skipped": [], "skipped_total": 0, "truncated": false}
```

| Champ | Sens |
|---|---|
| `copied` | fichiers copiés tels quels |
| `rewound` | fichiers remis dans leur état d'avant le message |
| `removed` | fichiers que les outils ont créés depuis, laissés de côté |
| `uncertain` | fichiers changés depuis par une **commande**, sans instantané : copiés tels quels, leur état d'alors est inconnu |
| `skipped` | trop gros (16 Mio), illisibles, ou refusés par le quota |
| `host_folder` | la conversation travaille dans un dossier de l'hôte, qui n'est pas copié |

`{"status": "not_forked", "reason": "…", "same_files": true}` : l'historique est copié quand même, et la copie garde l'espace d'origine, partagé ou non. `same_files` vaut `false` quand il n'y a rien à partager : outils éteints, ou session de code (sa copie repart de sa branche).

La copie appartient à la même personne que l'original : sans propriétaire, elle serait ouverte à tous en mode entreprise.

## Comment

- L'espace de la copie est un [espace partagé](workspaces.md#espaces-partagés) `fork-<session>` du même profil : routage, quotas et suppression n'ont rien de nouveau.
- Le démon (`workspace_fork`, que ni le modèle ni un script ne peuvent appeler) copie les fichiers, puis remet chaque fichier écrit après le message dans l'état de son plus ancien instantané postérieur. Les instantanés sont ceux de `tools.checkpoints` : sans eux, tout changement est `uncertain`.
- La destination est toujours un espace partagé **vide** ; 20 000 fichiers et 8 niveaux au plus.

## Limites

- Précision à la **seconde** : une écriture dans la même seconde que le message est gardée.
- Les dossiers de l'hôte (`@nom/…`) ne sont pas copiés.
- L'espace d'un autre profil vit dans un autre démon : pas de copie.
- Chaque bifurcation compte parmi les 64 espaces partagés du profil. Supprimer la conversation ne supprime pas son espace : on le fait depuis les espaces partagés.
- Une bifurcation d'un projet géré par neo travaille dans son propre espace : elle n'est plus rangée dans ce projet.

Code : `crates/server/src/methods/fork.rs`, `crates/tools/src/daemon/checkpoint.rs`. Tests : `crates/tools/tests/workspace_fork.rs`, `crates/server/tests/session_fork.rs`.
