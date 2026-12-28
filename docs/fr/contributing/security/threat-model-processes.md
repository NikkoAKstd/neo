# Modèle de menace : processus d'arrière-plan, terminal, garde-fous de fichiers

Complète `threat-model-tools.md` (démon, cgroups), `threat-model-approvals.md`
(approbations, plancher), `threat-model-host-folders.md` (racines) et `threat-model-network-packages.md` (réseau, paquets).
Aucun de ces réglages n'est actif par défaut : sans réglage, les appels envoyés au démon sont
exactement ceux d'avant (pas de clé `fp`, pas de clé `proc`). Tout ce qui s'active passe par `config.yaml`, clé `tools`, qui est AU
PLANCHER de l'outil `config` : l'agent ne peut ni activer ses processus d'arrière-plan, ni retirer
un garde-fou d'écriture, ni élargir une limite (test : `crates/store/tests/config_processes.rs`).

## 1. Ce qui est nouveau

| Nouveauté | Où | Réglage (défaut) |
|---|---|---|
| `shell_exec` avec `background: true`, `pty: true`, `watch_patterns`, `notify_on_complete` | `daemon/process.rs` | `tools.process.enabled` (`false`), `tools.process.pty` (`false`) |
| outil `process` (list, poll, log, wait, write, submit, close_stdin, resize, kill, forget) | idem, `proxy.rs` | idem |
| garde de lecture avant écriture, refus du binaire, patch flou, contrôle json | `daemon/files.rs`, `daemon/edit.rs` | `tools.files.*` (voir config) |
| patch multi-fichiers atomique (format V4A) | idem | `tools.files.multi_patch` (`false`) |
| instantanés avant écriture et outil `checkpoint` | `daemon/checkpoint.rs` | `tools.checkpoints.enabled` (`false`) |

## 2. Surface et mitigations

### 2.1 Processus longs

Menace : un processus qui survit à l'appel échappe au délai de `shell_exec` (60 à 300 s) et au
cgroup d'APPEL qui le tuait en fin d'appel ; il peut s'accumuler, consommer, ou continuer après la
fin de la session.

Mitigations :
- **même confinement que `shell_exec`** : un cgroup v2 par processus (sans swap ; mémoire, tâches et CPU de
  `tools.limits`, sinon la moitié de ce que le démon a, 256 Mio, 64 tâches et un CPU au moins), nouvelle session, `RLIMIT_NOFILE`/`CORE`, environnement
  `PATH`/`HOME`/`LANG` (+ `TERM` en PTY), répertoire de départ résolu par `cwd_dir` (racines de l'hôte,
  liens refusés), réseau selon la politique réseau (`net`, plus strict de la demande du serveur et du
  plafond du démon : espace de noms réseau vide ou proxy filtrant). Sans cgroup délégué : refus,
  jamais de processus non confiné (`NO_CGROUP`).
- **politique imposée par le serveur** : la clé `proc` (activé, limites, `pty`) est ajoutée par le
  serveur à chaque appel et la valeur du modèle est retirée (`prepare_args`). Sans elle, le démon
  refuse `background`, `pty` et l'outil `process`. L'outil n'est pas offert au modèle tant que
  `tools.process.enabled` est faux.
- **bornes** : au plus `max_per_session` (4, plafond du démon 16) et `max_total` (16, plafond 64)
  processus vivants ; durée de vie `max_lifetime_s` (3600, plafond 86 400) puis tué ; sortie en
  anneau de 256 Kio par processus (aucune croissance mémoire), `poll`/`log` bornés à 32 Kio ;
  écritures sur l'entrée bornées à 4 Kio avec un délai de 2 s ; processus finis gardés au plus 8 par
  session, 64 en tout, 1 h ; notifications en attente 32 par session, 2000 caractères ; motifs : 8 au
  plus, 128 octets, une notification au plus par 15 s, trois fenêtres fautives de suite ou huit
  notifications désactivent la veille.
- **pas d'orphelin** : fin du processus principal : tout le cgroup est tué (`cgroup.kill`, descendants
  partis en `setsid` compris), puis supprimé ; `kill` : SIGTERM au groupe puis tout le cgroup après
  2 s (un processus qui ignore SIGTERM est tué) ; suppression de la session (`drop_workspace`) :
  ses processus sont tués avant l'effacement de l'espace ; **fin de la connexion du serveur** : tous
  les processus sont tués (`connection_closed`) ; arrêt du démon : `Drop` du registre annule les
  superviseurs (`kill_on_drop`) et le démarrage suivant détruit les cgroups restants (`reap_stale`) ;
  systemd (`KillMode=control-group`) tue le reste.
- **`cli_run` refusé tant qu'un processus d'arrière-plan tourne** : un processus du même uid pourrait
  lire `/proc/<pid>/environ` du programme qui porte un secret (la barrière `Gate` n'attend que les
  APPELS).

### 2.2 Fuites entre sessions

- Un processus appartient à une session ; toute action d'une autre session lit `no such process`,
  le MÊME texte qu'un identifiant inexistant (pas d'oracle d'existence) ; les préfixes d'identifiant
  ne se résolvent que parmi les processus de la session de l'appelant ; l'identifiant est aléatoire
  (32 bits) mais n'est pas un secret : la frontière est la session.
- Les notifications sont par session et ne sont livrées que dans le résultat d'un appel de CETTE
  session.
- Aucun contenu de sortie, de commande ou d'entrée n'est écrit dans les journaux du démon (les
  messages d'erreur ne citent que des codes d'erreur ou des noms de limites).

### 2.3 Approbations : écrire sur l'entrée d'un processus

Menace : lancer `sh` (ou un REPL, `python`) sous une carte, puis lui envoyer des commandes par
`process write` contournerait la carte, le plancher et les règles de refus.

Mitigation : `process write` et `process submit` portent une carte dont la clé est
`shell_exec:<texte envoyé>` : le texte est jugé EXACTEMENT comme une commande (plancher, règles
`deny`, liste blanche, yolo, mode `off`, refus en run sans humain). Un envoi à un processus qui ne lit
pas de commandes demande donc une carte aussi : c'est le prix de la règle sûre. `kill`, `poll`, `log`,
`wait`, `list`, `resize`, `close_stdin`, `forget` n'en demandent pas (un processus de sa propre
session). Le LANCEMENT demande la même carte que `shell_exec` (même clé, même plancher, même
détection d'installation de paquets).

### 2.4 PTY

Menace : un terminal de contrôle donne une entrée interactive (sudo, ssh, mots de passe) et sort des
séquences d'échappement.

Mitigations : désactivé par défaut (`tools.process.pty`) ; pas de `sudo`/askpass (aucune variable
`SUDO_ASKPASS`, l'uid du démon n'a pas de privilège, `ssh` sort par le réseau soumis à cette politique) ; même
cgroup, mêmes limites, même sortie bornée ; fenêtre 24x80, `resize` borné à 1..500 ; le terminal
d'un processus est son terminal de contrôle (TIOCSCTTY dans l'enfant, après `setsid`), pas celui du
démon. Résiduel : la sortie brute contient des séquences ANSI (pas de nettoyage) ; pas de répondeur
aux requêtes de terminal (écart documenté).

### 2.5 Évasion de cgroup

Le processus est lancé après avoir rejoint son cgroup (écriture de `0` dans `cgroup.procs` entre
`fork` et `exec`, avant la moindre instruction du programme) : aucun enfant n'existe hors du
cgroup. Un `setsid` ne quitte pas le cgroup (test `#[ignore]` privilégié : tué avec le cgroup). La
suppression du cgroup attend que ses processus aient disparu ; un cgroup qui ne se vide pas est
signalé (`could not be stopped`) et le processus est marqué `failed`.

### 2.6 Garde-fous de fichiers

- **Lecture avant écriture** : l'état d'un fichier (taille, mtime en ns, inode) est retenu par
  session à la lecture et après chaque écriture de l'outil ; écraser ou patcher un fichier existant
  dont l'état a changé, ou jamais lu, est refusé avec un message qui dit quoi faire. Ce n'est pas une
  frontière de sécurité contre un adversaire (un `shell_exec` peut tout écrire) mais une protection
  contre les écrasements par erreur, désactivée par défaut. Fenêtre de course : la vérification et
  l'écriture sont sérialisées par session mais pas contre un autre processus (l'état peut changer
  entre les deux) ; l'écriture reste atomique (renommage).
- **Correspondance floue** : strictement bornée (lignes à l'identique après suppression de
  l'indentation, puis des espaces internes) ; PLUSIEURS endroits possibles = refus avec les numéros
  de ligne, jamais le premier ; le texte de remplacement est ré-indenté, jamais deviné. Les
  stratégies larges d'upstream (similarité, ancres de bloc) ne sont pas portées : voir les écarts.
- **Patch multi-fichiers** : chaque chemin est confiné par `target_in` (racines de l'hôte, jamais `..`, jamais
  absolu, jamais de lien), le dossier réservé aux instantanés est refusé, une racine en lecture seule
  est refusée AVANT toute écriture ; validation de tout le patch sur des copies (aucun fichier touché
  si une erreur) puis écriture avec retour arrière complet si l'une échoue ; le plancher des chemins
  d'écriture (`.ssh`, clés, `/etc`...) s'applique à CHAQUE chemin côté serveur avant la carte ; une
  seule carte liste tous les chemins, sa clé (`patch_files:`) ne couvre jamais un patch d'un seul
  fichier et inversement, pas d'approbation permanente.
- **Binaire** (`tools.files.refuse_binary`, recommandé) : un octet NUL dans le contenu écrit ou dans
  un fichier à patcher est refusé.
- **Contrôle de syntaxe** : json seulement, non bloquant, le message ne cite jamais le contenu.

### 2.7 Instantanés

- Copie de l'ancienne version dans `.neo-checkpoints/` de l'espace de la session ; les outils de
  fichiers refusent ce dossier (lecture, écriture, liste, recherche, patch, y compris avec le
  comportement sans ce réglage). Un `shell_exec` le voit (même espace, même confiance que les
  fichiers qu'il modifie) et peut l'altérer : `restore` ne fait confiance à RIEN dans l'index : id
  validé (`c<N>`, chiffres), chemin relu de l'index puis confiné comme tout chemin d'outil, et le
  chemin donné par le modèle (celui de la carte) doit être égal à celui de l'instantané ; un index
  illisible, trop gros ou trafiqué donne un magasin vide ou des entrées écartées.
- Bornes : `max_per_session` (20, 1..=100) et `max_bytes` (16 Mio) par session, plus anciens
  supprimés ; un fichier de plus de 4 Mio n'est pas sauvegardé (l'écriture a lieu, le résultat le dit).
- `restore` est jugé comme `write_file` de ce chemin (clé `write_file:<chemin>` : plancher, deny,
  yolo) ; il est annulable (l'état courant est sauvegardé d'abord) ; il respecte la garde de lecture
  avant écriture ; `diff` vaut lecture.

### 2.8 Sous-agents

Un enfant (`delegate_task`) n'a pas l'outil `process` ni `checkpoint` (liste blanche `SUBAGENT_TOOLS`)
mais son `shell_exec` est celui du parent : il peut lancer un processus d'arrière-plan dans la session
du parent (mêmes cartes, mêmes limites) que seul le parent peut ensuite piloter ; ce processus meurt
avec la session. Les worktrees git de sous-agents ne sont pas implémentés.

## 3. Journaux

Le démon n'écrit que des messages d'état fixes (`cgroup.kill failed`, `cannot remove a call
cgroup`...). Aucune commande, sortie, entrée, motif de veille ni contenu de fichier n'y figure. Les
notifications ne passent que dans le résultat d'outil de la session propriétaire.

## 4. Résiduel (acceptés et documentés)

- Un processus d'arrière-plan peut consommer son budget (`tools.limits`, dans la limite du démon) pendant sa
  durée de vie, par session et au total bornés : deux sessions peuvent en faire tourner 16.
- La notification n'est pas un réveil : elle est livrée au PROCHAIN appel `shell_exec` ou `process` de
  la session.
- Fin de connexion = tous les processus tués : un redémarrage du serveur interrompt les travaux
  d'arrière-plan (choix prudent : sans propriétaire connu, rien ne reste).
- Un enfant de sous-agent peut démarrer des processus dans la session du parent.
- La garde de lecture avant écriture, les instantanés et le contrôle json sont des garde-fous de
  confort, pas une barrière contre un `shell_exec` approuvé.
- Le contenu d'un instantané est celui d'un fichier de l'espace de la session, avec les mêmes droits
  que l'espace (0600, uid du démon).

## 5. Vérification

`scripts/verify-isolation.sh` critères 31 à 33 (sur le VPS, cgroup v2 délégué) : 31 processus listé
par sa session seule, illisible et intuable d'une autre ; 32 fin de session = processus et
descendants tués (setsid compris) ; 33 fin de connexion = aucun orphelin. La logique est couverte
sans cgroup par `crates/tools/tests/process_tool.rs` (banc d'essai : groupe de processus tué au lieu
du cgroup) ; les tests de confinement réel sont `#[ignore]` (cgroup v2 délégué, conteneur privilégié).
