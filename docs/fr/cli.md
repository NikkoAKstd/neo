# `neo` : la CLI

Chat en terminal sur le **même noyau** que le serveur, **sans serveur** : la CLI n'ouvre aucun port, n'authentifie personne (c'est votre processus, avec vos droits) et exécute les tours dans son propre processus.

Le binaire s'appelle **`neo`**, comme celui de hermes-agent, et reprend ses noms d'options, pour que les outils clients qui l'appellent (`neo chat -q "…"`, `neo --continue`, `neo sessions list`) fonctionnent tels quels.

```bash
cargo build --release -p neo-cli          # produit target/release/neo
neo                                       # REPL
neo -q "résume ce dépôt" -Q               # une question, la réponse seule sur stdout
echo "bonjour" | neo -q -                 # le message vient de stdin
```

![CLI : conversation dans le terminal](../assets/screenshots/cli/repl.png)

*Captures générées par [`scripts/screenshots`](../../scripts/screenshots/README.md) : le binaire `neo` tourne dans un vrai pseudo-terminal, sur un faux modèle local et des données fictives.*

## Les pages

<!-- Anciennes ancres : un lien vers une section déplacée arrive ici. -->
<a id="sous-commandes"></a><a id="essayer-ses-comptes--neo-doctor---live"></a><a id="complétion-du-shell--neo-completion"></a><a id="commandes-du-repl"></a><a id="fichiers-images-et-commandes-dans-un-message"></a><a id="effort-et-mode-matrix"></a><a id="commandes-personnalisées"></a><a id="agents-personnalisés"></a><a id="mode-code--code"></a><a id="message-de-commit--neo-commit"></a><a id="cas-de-test--neo-eval"></a><a id="comparer-des-modèles-sur-vos-cas"></a><a id="mesurer-un-changement----against"></a><a id="sortie-json-et-schéma"></a><a id="reprise-après-une-panne"></a><a id="plafonds-dun-tour"></a><a id="entrée-stream-json"></a><a id="éditeurs--neo-acp"></a><a id="serveur-distant--neo---server"></a>

| Page | Ce qu'on y trouve |
|---|---|
| [Sous-commandes](cli/commands.md) | `neo sessions`, `neo config`, `neo doctor`… : tout ce qui n'est pas une conversation |
| [Dans le REPL](cli/repl.md) | les commandes `/`, les fichiers et images dans un message, les touches, l'effort |
| [Vos commandes et vos agents](cli/customize.md) | une consigne répétée, un rôle spécialisé : un fichier Markdown chacun |
| [Travailler sur du code](cli/code.md) | `/code`, `neo commit` |
| [Cas de test](cli/eval.md) | `neo eval` : vérifier vos agents, comparer des modèles |
| [Dans les scripts et les éditeurs](cli/scripting.md) | sortie JSON, rejouer une panne, plafonds, `neo acp` |
| [Serveur distant](cli/remote.md) | piloter le neo de votre serveur depuis votre terminal |

Sur cette page : [ce qui est partagé avec le serveur](#ce-qui-est-partagé-avec-le-serveur), [options](#options-neo-et-neo-chat), [mode plan](#mode-plan), [approbations](#approbations-dans-le-terminal), [outils](#outils), [outils sur votre machine](#outils-sur-votre-machine---tools-local), [sur le VPS](#sur-le-vps-kit-de-déploiement), [écarts et limites](#écarts-et-limites).

## Ce qui est partagé avec le serveur

`neo` ouvre le même dossier de données que `neo-server` (`$NEO_HOME`, sinon `~/.neo`) : `config.yaml` (créé au premier lancement avec les valeurs par défaut), `.env` (clés), base `neo.db` (les sessions de la CLI apparaissent dans la WebUI, et inversement), skills, mémoire, profils, serveurs MCP. L'assemblage est celui du serveur (`AppState`) : outils du démon `neo-toolrunner` si `tools.enabled`, skills et mémoire, MCP si `mcp.enabled`, routage des modèles et secours, compression du contexte, politique d'approbation (`approvals.*`, plancher, liste « toujours »). Aucune logique d'agent n'est dupliquée.

Ce qui change : l'interface. Les cartes d'approbation et les questions de `clarify` s'affichent dans le terminal (`TerminalFront`, posé comme façade de `ServerInteraction`) ; la politique garde la main : le plancher refuse, yolo et la liste « toujours » dispensent de carte, la CLI ne demande que ce que la politique laisse à l'utilisateur.

## Options (`neo` et `neo chat`)

| Option | Effet |
|---|---|
| `-q, --query <MSG>` | un message puis sortie (`-` : lit stdin) ; code de sortie 0, 1 (échec du modèle), 3 (plafond atteint), 4 (panne passagère : réessayable, voir `--retry`), 130 (interrompu) |
| `--server <ADRESSE>` | parle à un neo qui tourne ailleurs : voir [Serveur distant](cli/remote.md) |
| `-m, --model <NOM>` | modèle de la nouvelle session : un nom déclaré dans `config.yaml` (sinon erreur ; respecte `models.allowed` du profil) |
| `-p, --profile <NOM>` | profil de la nouvelle session (persona, permissions) |
| `-r, --resume <ID>` | reprend une session (id exact ou début unique) |
| `-c, --continue` | reprend la session la plus récente (hors runs cron) |
| `--retry` | avec `--resume` ou `--continue`, sans message : rejoue le tour qui a échoué (voir [Reprise après une panne](cli/scripting.md#reprise-après-une-panne)) |
| `--yolo` | pas de carte pour les commandes (le plancher et `approvals.deny` s'appliquent toujours) |
| `--output-format text\|json\|stream-json` | avec `-q` : voir [Sortie JSON](cli/scripting.md#sortie-json-et-schéma) |
| `--json-schema <JSON\|@fichier>` | avec `-q` et `--output-format json` : la réponse doit être du JSON conforme à ce schéma |
| `--plan` | démarre en [mode plan](#mode-plan) |
| `--max-turns <N>`, `--max-tokens <N>`, `--max-budget-usd <USD>` | [plafonds](cli/scripting.md#plafonds-dun-tour) d'un tour |
| `-Q, --quiet` | uniquement la réponse sur stdout : ni bannière, ni lignes d'outils, ni notes |
| `--show-reasoning` | affiche le raisonnement quand le modèle le diffuse |
| `--tools auto\|local\|sandbox\|none` | où se lisent les fichiers et tournent les commandes ; `local` : le dossier courant, sur votre machine, [sans isolation](#outils-sur-votre-machine---tools-local) |
| `--cwd <DOSSIER>` | dossier de travail de la session (racine d'hôte déclarée, ou simple étiquette) ; avec `--tools local`, le dossier où travailler |

Sorties : la **réponse** va sur stdout (au fil de l'eau), tout le reste (outils, notes, erreurs, cartes) sur stderr ; `neo -q … | cmd` ne reçoit donc que la réponse. Couleurs seulement sur un terminal et sans `NO_COLOR`.

Dans un terminal en couleurs, le Markdown de la réponse est **mis en forme** au fil de l'eau : titres, gras, `code`, listes, citations, tableaux alignés (un tableau plus large que la fenêtre sort tel quel). Les blocs de code gardent leurs lignes telles quelles, donc copiables. Vers un pipe, un fichier ou avec `NO_COLOR`, le Markdown reste **brut**.

### Mode plan

`--plan` ou `/plan [on|off]` : la session ne peut que **lire** (`read_file`, `list_dir`, `search_files`, `web_*`, `session_search`, `skill_view`, `clarify`, `todo_list`). Tout le reste (`shell_exec`, écriture, `execute_code`, MCP, mémoire…) est refusé avec un message qui renvoie le modèle à l'exploration.

Quand il a fini, l'agent appelle `exit_plan_mode` avec son plan : une carte vous le montre, **`approve`** rend les outils et lance l'exécution, toute autre réponse est un commentaire (le plan est revu, le mode reste actif). Approuver un plan n'approuve aucune action : chaque commande à risque garde sa carte, et le plancher dur s'applique toujours.

Le mode ne survit pas à un redémarrage ; il passe avant `--yolo`. Côté serveur : `config.set plan_mode` (`on`/`off`, session vivante) ; l'`info` de la session porte `plan_mode: true`. Un outil `exit_plan_mode` n'existe que dans les sessions créées depuis cette version.

## Approbations dans le terminal

```
⚠  Approval needed: delete
   $ rm -rf build
   [o]nce / [s]ession / [a]lways / [d]eny (default) >
```

Seul ce qui est offert par la carte est accepté (`s`, `a` seulement si la politique les permet) ; toute autre réponse, la ligne vide, Ctrl-C et Ctrl-D **refusent**. Sans réponse au bout de `tools.approval_timeout_s`, refus ; une réponse tapée après coup ne vaut pas pour la question suivante. **Entrée non interactive** (stdin redirigé) : aucune question possible, donc refus, sauf `--yolo`. Les questions de `clarify` acceptent un numéro de choix ou un texte libre.

## Outils

Les outils (`shell_exec`, fichiers, web, `execute_code`) viennent du démon `neo-toolrunner` : `tools.enabled: true` et le démon joignable, comme pour le serveur ([isolation](administration/isolated-tools.md), [installation](installation/vps-linux.md)). Le démon sert le serveur et la CLI en même temps (quatre connexions au plus, quatre appels à la fois en tout) ; en quittant, la CLI n'arrête que les processus qu'elle a lancés. Sans démon, la CLI n'a ni fichiers ni commandes, sauf si vous demandez [ceux de votre machine](#outils-sur-votre-machine---tools-local) ; les skills, la mémoire, `web_search` (une fois un [fournisseur](config/web-and-screen.md#web--outils-web) réglé) et `web_fetch` (une carte par site) marchent quand même. Les outils sont figés à la création de la session.

`search_files` cherche aussi dans les PDF, documents Office et notes du dossier, et l'agent cite la page : [Interroger vos documents](documents.md).

### Outils sur votre machine (`--tools local`)

```bash
cd mon-projet
neo --tools local
```

L'agent lit, écrit et lance des commandes dans le dossier courant (ou celui donné par `--cwd`), sur un Mac comme sur Linux, sans démon. Il a les mêmes outils que [dans un éditeur](editors.md#où-lagent-travaille) : fichiers, `shell_exec`, `execute_code` si la machine a un `python3`, sous-agents et [mode Matrix](cli/repl.md#effort-et-mode-matrix).

![CLI : travailler dans un dossier de la machine, avec la carte d'un changement](../assets/screenshots/cli/local.png)

**Rien n'est isolé** : ce que vous approuvez tourne sous votre compte, avec vos fichiers et votre réseau. neo ne l'active donc jamais de lui-même, et le dit au début de la conversation. Ce qui vous protège est décrit pour l'éditeur et vaut ici aussi : [une carte pour chaque écriture, commande et script](editors.md#où-lagent-travaille), des outils de fichiers qui restent dans le dossier, et des commandes sans les clés de vos modèles.

- **La carte montre le changement** avant votre accord, sous forme de diff. `[v]iew all` affiche la fin d'un long diff.
- **Ce qu'il a lancé s'arrête avec lui.** `Ctrl-C` arrête la commande ou le script en cours et tout ce qu'il avait lancé, sous-agents compris ; fermer le terminal aussi, sauf avec `nohup`. Quand une commande se termine normalement, un programme qu'elle a volontairement laissé en arrière-plan continue.
- **Un script trop long est arrêté** au bout de 5 minutes de travail propre, avec ce qu'il a lancé. Le temps passé dans les outils qu'il appelle, ou à attendre votre réponse, ne compte pas, dans la limite d'une heure en tout.
- **Aucune copie de vos fichiers n'est gardée** : `/diff` et `/rollback` ne marchent pas ici. Gardez le projet sous Git.
- `--yolo` et `approvals.mode: off` suppriment les cartes ici aussi, sauf celle d'un script : l'agent change alors vos fichiers et lance des commandes sans demander.
- Refusé avec `--server` : un neo installé ailleurs n'atteint pas votre dossier. `/` est refusé aussi comme dossier.

Les autres valeurs : `auto` (par défaut) prend le démon d'outils si `tools.enabled` est actif, et rien sinon ; `sandbox` veut le démon, ou échoue ; `none` ne donne aucun outil.

## Sur le VPS (kit de déploiement)

`deploy/install.sh` installe `neo-cli` (binaire réel) et `neo` (enveloppeur, `deploy/neo-cli-wrapper.sh`). L'enveloppeur exécute la CLI **comme le service** : utilisateur `neo`, `NEO_HOME=/var/lib/neo`, donc mêmes sessions, mêmes `config.yaml` et `.env`, mêmes plugins que l'app ; `neo plugins install …` s'y exécute sous l'utilisateur du service (le code d'un plugin ne tourne que dans le démon d'outils isolé).

Depuis root : `runuser --pty` ; depuis un autre compte : `sudo -u neo` (le droit de sudo est requis). Terminal séparé (pty) contre l'injection de frappes ; environnement neutre (`env -i` : TERM, LANG et NO_COLOR seulement).

Un `Ctrl-C` interrompt un tour comme sur un poste de développement ; seul le tout dernier repli (ni `--pty` ni `sudo`, session sans terminal de contrôle) l'en empêche, et l'enveloppeur le dit.

Ne pas écrire dans une même session depuis la CLI et l'app en même temps. Les chemins relatifs d'un dossier illisible par `neo` se résolvent depuis `/`.

## Écarts et limites

- **Pas de planificateur** : la CLI ne lance ni cron, ni dispatcher Kanban, ni curateur de skills (seul `neo-server` les pilote). Les outils `cronjob_manage` et Kanban écrivent dans la base ; un serveur lancé ensuite les exécute.
- **Pas de plafond de tours** : la limite de tours simultanés (`tools.max_concurrent_turns`), la durée maximale d'un tour (30 minutes par défaut, `tools.max_turn_s`) et le watchdog mémoire du serveur ne s'appliquent pas (un seul tour à la fois, interruptible par Ctrl-C).
- **Une seule voix par session** : ne pas écrire dans une même session depuis la CLI et l'app en même temps ; il n'y a pas de verrou entre les deux processus. Avec `--server`, la question ne se pose pas : c'est le serveur qui tient la conversation.
- **Journal** : les lignes de journal du noyau (compression, secours de modèle, audit de `cli_run`) sortent sur stderr, comme le serveur.
- **Historique de saisie** : les 1000 dernières lignes tapées dans le REPL sont gardées dans `<dossier Neo>/cli_history` (lisible par vous seul, 0600) et reviennent avec la flèche haut à la session suivante. Une ligne qui commence par une espace n'y est pas écrite ; les réponses aux cartes et les secrets n'y vont jamais. Supprimez le fichier pour l'oublier.
- **Ce que les tests automatiques ne couvrent pas** : l'éditeur de ligne et Ctrl-C sur un vrai terminal. Liste de contrôle : [vérification de la CLI](contributing/cli-checks.md).
