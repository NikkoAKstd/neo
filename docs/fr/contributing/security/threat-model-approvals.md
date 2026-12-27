# Modèle de menace : modes d'approbation, yolo, plancher

Date : 2026-11-19. Complète `threat-model-tools.md` (T5 « une commande dangereuse s'exécute sans accord ») et son complément sur l'outil `config`. Comportement aligné sur hermes-agent (`tools/approval*.py`).

## 1. Ce qui change

Au départ, chaque `shell_exec`, `write_file` et `patch_file` ouvrait une carte. Les modes d'approbation ajoutent des façons de SAUTER la carte (donc des façons de faire exécuter une commande hostile sans accord humain). Chacune est bornée par un plancher que rien ne contourne.

| Réglage | Effet | Qui le change |
|---|---|---|
| `approvals.mode: manual` (défaut) | une carte par action à risque (comportement historique) | fichier |
| `approvals.mode: smart` | accepté sans carte si aucun motif dangereux ; carte pour le reste | fichier |
| `approvals.mode: off` | aucune carte pour les sessions surveillées | fichier |
| yolo de session (`config.set yolo`) | comme `off`, pour UNE session, en mémoire seulement | l'utilisateur, par l'app |
| `approvals.allow` | commandes simples approuvées pour de bon (texte exact ou glob) | fichier |
| `approvals.deny` | globs refusés sans carte, quoi qu'il arrive | fichier |
| `approvals.cron_mode` | runs sans humain : `card` (défaut), `smart`, `deny`, `approve` | fichier |

## 2. Ordre de décision (une seule fonction, `ApprovalPolicy::evaluate`)

1. **Plancher** (refus sans carte) : *hardline* d'abord, puis `approvals.deny`.
2. Yolo de la session ou mode `off` (sessions surveillées seulement) : accepté.
3. Liste blanche `approvals.allow` : accepté si la commande est simple.
4. Mode `smart` : accepté sans motif dangereux.
5. Run sans humain : `approvals.cron_mode` (`deny` : refus ; `approve` : accepté ; `card` : carte puis expiration).
6. Sinon : carte.

La décision est prise dans `ServerInteraction` (`gate`), point par lequel passent les tours interactifs, les appels imbriqués d'`execute_code`, les cartes des sous-agents (sur la session du parent) et les runs cron/Kanban (`ParkingInteraction`). Elle précède la liste « pour de bon » (`tools.allow.always`) et la mémoire de session de l'agent : une approbation mémorisée ne passe jamais avant le plancher.

## 3. Menaces et réponses

### Menace 1 : Contourner le plancher par obfuscation
- **Chemin** : `r\m -rf /`, `"rm" -rf /`, `$'\x72\x6d' -rf /`, `rm${IFS}-rf${IFS}/`, `{rm,-rf,/}`, caractères pleine chasse, séquences ANSI ou NUL dans la commande, `nice -n 5 reboot`, `sudo`/`env -S`/`timeout`/`xargs`/`su -c`/`sh -c`/`eval` en enveloppe, `$(...)` ou accents graves, sous-shell, document ici lu par un shell, continuations de ligne.
- **Réponse** : le plancher ne lit pas la chaîne brute, il LIT LA COMMANDE comme `/bin/sh` en découpe les mots (`crates/core/src/approval/shell.rs`) : guillemets, antislash, `$'..'`, `$IFS`, accolades en position de commande, substitutions, enveloppes pelées, charges utiles réinterprétées relues (bornées : 8 niveaux). Le texte cité reste une donnée (`git commit -m "rm -rf /"` n'est pas bloqué). `approvals.deny` s'applique au texte brut, à sa forme normalisée (ANSI, NUL, caractères invisibles retirés, pleine chasse repliée) et à chaque commande lue. Corpus : plus de 1 200 cas repris des tests upstream (hardline, deny, ANSI-C, enveloppes, fetch-exec, pipes).
- **Résiduel** : une construction que le lecteur ne sait pas évaluer statiquement (substitution `$(printf rm)` ou variable en nom de commande, `eval "$x"`) n'est pas devinée. Quand ce nom dynamique vise littéralement la racine, un répertoire système ou le dossier personnel (`$CMD -rf /`, `$(printf rm) -rf ~`), le plancher refuse (« command name built by an expansion... »). Sinon (`$X -rf "$TARGET"`, `$X build`) : en mode `smart` une carte est posée (« nom de commande construit dynamiquement »), mais **sous yolo ou `off` la commande passe**, puisque le plancher ne peut pas la lire. C'est la limite d'un plancher statique (test P `dynamic_command_names_are_a_documented_limit_of_the_floor`) ; le démon n'a de toute façon pas d'accès à l'hôte.

### Menace 2 : Faire exécuter plus que ce que la liste blanche couvre
- **Chemin** : `cargo build && rm -rf ~`, `git -c alias.x='!...' x`, `test -v 'a[$(id)]'` (sous-expansion de l'opérande).
- **Réponse** : une entrée de `approvals.allow` ne couvre qu'UNE commande simple : ni enchaînement, ni redirection, ni substitution/expansion, ni `eval`/shell/interpréteur/`env`/`xargs`/`ssh`, ni `git -c`, ni builtin qui réévalue ses opérandes. Appliquée APRÈS le plancher. Plus stricte qu'upstream (tout `$` ou `[` refuse).

### Menace 3 : L'agent assouplit ses propres règles
- **Chemin** : l'outil `config` (`approvals.mode off`), un fichier écrit, une commande qui réécrit `config.yaml`.
- **Réponse** : la section `approvals` est au plancher de l'outil `config` (refus même approuvé, sur le chemin et sur la différence de config, quelle que soit la casse ou la forme de la valeur) ; le démon ne voit pas le dossier d'état (T2) ; `config.set` n'accepte ni `approvals.*` ni `yolo` avec `scope: global`. Les règles ne se changent qu'à la main, au redémarrage. Équivalent upstream : `tools/approval_config_set.py` (là : une commande à approuver ; ici : refusée même approuvée).

### Menace 4 : Yolo qui dépasse son périmètre
- **Réponse** : état par session dans le registre (id stocké), jamais écrit en base ni sur disque, effacé à la suppression de la session et à l'arrêt du processus (l'app le ré-affirme). Valeur inconnue refusée (pas d'activation par faute de frappe). Borné à 1024 sessions. Sans effet sur : les runs cron et les workers Kanban, `execute_code` (script que le plancher ne lit pas), `config`, la mémoire, les skills, les profils, MCP, `cli_run`. Les sous-agents héritent du yolo de leur parent mais pas de l'immunité au plancher.
- **Choix prudent** : `off` et yolo ne sautent QUE `shell_exec`, `write_file`, `patch_file`.

### Menace 5 : Runs sans humain
- **Réponse** : `approvals.mode: off` et le yolo ne s'y appliquent pas. Défaut `approvals.cron_mode: card` = comportement existant (carte, mise en pause du run, expiration). `smart` accepte sans carte ce qu'aucun motif dangereux ne signale (carte pour le reste) ; `deny` refuse sans carte ; `approve` accepte après le plancher. `execute_code` suit aussi `cron_mode` dans un run sans humain (`approve` l'accepte, `deny` le refuse, `card` et `smart` posent la carte) ; jamais yolo ni `off`, jamais dans une session surveillée. Un sous-agent d'un run cron suit la politique de son parent. Le plancher ne se contourne jamais.
- **Écart avec upstream** : le défaut upstream est `deny`. Gardé à `card` pour ne pas changer le comportement existant ; `deny` est le réglage le plus prudent pour une installation sans personne derrière l'écran.

### Menace 6 : Déni de service par la lecture
- **Réponse** : lecteur sans retour arrière ni récursion non bornée : 64 Kio de texte, 1024 commandes, 32 niveaux d'imbrication, 8 niveaux de charges utiles, budget de pas proportionnel à la longueur. Dépassement : refus au plancher (« command parser limit exceeded »). Les motifs textuels passent par le moteur `regex` (temps linéaire) ; le glob `fnmatch` est itératif (O(texte x motif)). Tests : entrées hostiles d'upstream (chaînes `sudo -E env A=1 nice`, 4000 `curl |`, imbrications, guillemets non fermés).

## 4. Hors périmètre / écarts assumés

Pas de règles Windows/PowerShell/macOS (le démon est Linux), pas de « garde LLM » en `smart` (détection déterministe, aucun appel modèle), `approvals.allow` figée au démarrage (pas de rechargement ni de réécriture par un « toujours »), pas de yolo persisté, pas de yolo global.

## 5. Décisions prises par prudence (à confirmer)

- Défauts : `mode: manual`, `cron_mode: card`.
- Le hardline s'applique à tout (le démon n'a pas d'accès hôte, mais un `rm -rf /` ne doit jamais partir).
- `execute_code` reste soumis à sa carte sous yolo/`off`.
- `config.set yolo` avec une valeur inconnue : erreur 4002 (upstream : bascule).
- Chemins d'écriture : plancher dur pour `/etc`, `/proc`, `/sys`, `/dev`, `/boot`, `/bin`, `/sbin`, `/usr`, `/lib`, `/root`, `.ssh`, clés et identifiants ; carte en `smart` pour tout chemin absolu ou sortant de l'espace de travail, fichiers de démarrage du shell, `.env*`, hooks Git, workflows CI.
- `sudo -S` est au plancher dur (comme upstream), `sudo -s`/`-A` en carte `smart` seulement.

## Qui répond à une carte (mode entreprise)

Une carte n'existe que pour qui peut ouvrir sa conversation : pour un autre login, y répondre se comporte comme si elle n'existait pas. Un compte désactivé ne laisse rien derrière lui : ses tours s'arrêtent et ses cartes sont retirées. Règle et inventaire : [isolation entre comptes](../tenant-isolation.md) ; tests : [accords et droits](../security-tests.md).
