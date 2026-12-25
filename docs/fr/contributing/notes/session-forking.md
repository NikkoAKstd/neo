# Bifurquer une conversation avec ses fichiers

Copier une conversation jusqu'à un message ne suffit pas : ses outils ont écrit des fichiers depuis. Le modèle croirait qu'un fichier n'existe pas encore, alors qu'il existe.

`session.branch {session_id, count?, name?, workspace: true}` donne à la copie **son propre espace, tel qu'il était au dernier message copié**. Sans `workspace`, la copie travaille dans l'espace d'origine.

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

`{"status": "not_forked", "reason": "…"}` : l'historique est copié quand même, et la copie garde l'espace d'origine.

## Comment

- L'espace de la copie est un [espace partagé](workspaces.md#espaces-partagés) `fork-<session>` du même profil : routage, quotas et suppression n'ont rien de nouveau.
- Le démon (`workspace_fork`, que ni le modèle ni un script ne peuvent appeler) copie les fichiers, puis remet chaque fichier écrit après le message dans l'état de son plus ancien instantané postérieur. Les instantanés sont ceux de `tools.checkpoints` : sans eux, tout changement est `uncertain`.
- La destination est toujours un espace partagé **vide** ; 20 000 fichiers et 8 niveaux au plus.

## Limites

- Précision à la **seconde** : une écriture dans la même seconde que le message est gardée.
- Les dossiers de l'hôte (`@nom/…`) ne sont pas copiés.
- L'espace d'un autre profil vit dans un autre démon : pas de copie.
- Chaque bifurcation compte parmi les 64 espaces partagés du profil.

Code : `crates/server/src/methods/fork.rs`, `crates/tools/src/daemon/checkpoint.rs`. Tests : `crates/tools/tests/workspace_fork.rs`, `crates/server/tests/session_fork.rs`.
