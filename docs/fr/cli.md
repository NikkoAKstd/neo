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

## Ce qui est partagé avec le serveur

`neo` ouvre le même dossier de données que `neo-server` (`$NEO_HOME`, sinon `~/.neo`) : `config.yaml` (créé au premier lancement avec les valeurs par défaut), `.env` (clés), base `neo.db` (les sessions de la CLI apparaissent dans la WebUI, et inversement), skills, mémoire, profils, serveurs MCP. L'assemblage est celui du serveur (`AppState`) : outils du démon `neo-toolrunner` si `tools.enabled`, skills et mémoire, MCP si `mcp.enabled`, routage des modèles et secours, compression du contexte, politique d'approbation (`approvals.*`, plancher, liste « toujours »). Aucune logique d'agent n'est dupliquée.

Ce qui change : l'interface. Les cartes d'approbation et les questions de `clarify` s'affichent dans le terminal (`TerminalFront`, posé comme façade de `ServerInteraction`) ; la politique garde la main : le plancher refuse, yolo et la liste « toujours » dispensent de carte, la CLI ne demande que ce que la politique laisse à l'utilisateur.

## Options (`neo` et `neo chat`)

| Option | Effet |
|---|---|
| `-q, --query <MSG>` | un message puis sortie (`-` : lit stdin) ; code de sortie 0, 1 (échec du modèle), 3 (plafond atteint), 4 (panne passagère : réessayable, voir `--retry`), 130 (interrompu) |
| `--server <ADRESSE>` | parle à un neo qui tourne ailleurs : voir [Serveur distant](#serveur-distant--neo---server) |
| `-m, --model <NOM>` | modèle de la nouvelle session : un nom déclaré dans `config.yaml` (sinon erreur ; respecte `models.allowed` du profil) |
| `-p, --profile <NOM>` | profil de la nouvelle session (persona, permissions) |
| `-r, --resume <ID>` | reprend une session (id exact ou début unique) |
| `-c, --continue` | reprend la session la plus récente (hors runs cron) |
| `--retry` | avec `--resume` ou `--continue`, sans message : rejoue le tour qui a échoué (voir [Reprise après une panne](#reprise-après-une-panne)) |
| `--yolo` | pas de carte pour les commandes (le plancher et `approvals.deny` s'appliquent toujours) |
| `--output-format text\|json\|stream-json` | avec `-q` : voir [Sortie JSON](#sortie-json-et-schéma) |
| `--json-schema <JSON\|@fichier>` | avec `-q` et `--output-format json` : la réponse doit être du JSON conforme à ce schéma |
| `--plan` | démarre en [mode plan](#mode-plan) |
| `--max-turns <N>`, `--max-tokens <N>`, `--max-budget-usd <USD>` | [plafonds](#plafonds-dun-tour) d'un tour |
| `-Q, --quiet` | uniquement la réponse sur stdout : ni bannière, ni lignes d'outils, ni notes |
| `--show-reasoning` | affiche le raisonnement quand le modèle le diffuse |
| `--cwd <DOSSIER>` | dossier de travail de la session (racine d'hôte déclarée, ou simple étiquette) |

Sorties : la **réponse** va sur stdout (au fil de l'eau), tout le reste (outils, notes, erreurs, cartes) sur stderr ; `neo -q … | cmd` ne reçoit donc que la réponse. Couleurs seulement sur un terminal et sans `NO_COLOR`.

Dans un terminal en couleurs, le Markdown de la réponse est **mis en forme** au fil de l'eau : titres, gras, `code`, listes, citations, tableaux alignés (un tableau plus large que la fenêtre sort tel quel). Les blocs de code gardent leurs lignes telles quelles, donc copiables. Vers un pipe, un fichier ou avec `NO_COLOR`, le Markdown reste **brut**.

### Sortie JSON et schéma

Avec `-q`, `--output-format json` écrit sur stdout **un seul objet** à la fin du tour (les notes restent sur stderr) ; `stream-json` écrit d'abord une ligne `{"type":"init","session_id":…}`, puis **une ligne par événement** (`message_delta`, `tool_start`, `tool_complete`, `message_complete`, `compacted`, `error`…), puis le même objet final :

```json
{"type":"result","subtype":"success","is_error":false,"session_id":"…","result":"…",
 "usage":{"prompt_tokens":812,"completion_tokens":96,"cached_tokens":640},"tool_calls":2,"tool_errors":0,"duration_ms":4180}
```

`subtype` : `success`, `error`, `interrupted`, `schema_mismatch`, `budget_exceeded` (avec `limit` : `rounds`, `tokens` ou `cost`). `cost_usd` s'ajoute quand le modèle déclare `price_input` et `price_output`. `finish_reason: "length"` s'ajoute quand la réponse est incomplète : le modèle a atteint sa [limite de sortie](config.md#modelsaliasmax_output_tokens--la-plus-longue-réponse).

`--json-schema` (JSON en ligne, ou `@schema.json`) ajoute la consigne au message, puis extrait la réponse, la **valide** et la rend dans `structured_output`. Même sous-ensemble de JSON Schema que `delegate_task` (`type`, `properties`, `required`, `items`, `enum`, bornes ; pas de `$ref` ni de motifs). Une réponse non conforme donne `subtype: "schema_mismatch"` et le code de sortie 1.

### Mode plan

`--plan` ou `/plan [on|off]` : la session ne peut que **lire** (`read_file`, `list_dir`, `search_files`, `web_*`, `session_search`, `skill_view`, `clarify`, `todo_list`). Tout le reste (`shell_exec`, écriture, `execute_code`, MCP, mémoire…) est refusé avec un message qui renvoie le modèle à l'exploration. Quand il a fini, l'agent appelle `exit_plan_mode` avec son plan : une carte vous le montre, **`approve`** rend les outils et lance l'exécution, toute autre réponse est un commentaire (le plan est revu, le mode reste actif). Approuver un plan n'approuve aucune action : chaque commande à risque garde sa carte, et le plancher dur s'applique toujours. Le mode ne survit pas à un redémarrage ; il passe avant `--yolo`. Côté serveur : `config.set plan_mode` (`on`/`off`, session vivante) ; l'`info` de la session porte `plan_mode: true`. Un outil `exit_plan_mode` n'existe que dans les sessions créées depuis cette version.

### Reprise après une panne

Quand un tour échoue sur une panne **passagère** (réseau coupé, délai dépassé, limite de débit, erreur 5xx du fournisseur), `neo -q` sort avec le code **4** (la sortie JSON porte `"retryable": true`) au lieu de 1, et affiche la commande à rejouer : `neo --resume <session> --retry`. Une clé refusée, un contexte trop grand ou un modèle interdit restent en code 1 : les rejouer ne servirait à rien.

`--retry` ne prend pas de message : il relit la fin de la session. Si le tour a échoué avant tout outil, le message de la personne est rejoué tel quel (la réponse partielle est retirée, rien n'est envoyé deux fois). Si des outils ont déjà agi, l'historique est gardé et le modèle reçoit « Continue where you stopped. » (les outils ne sont pas rejoués). Si le dernier tour s'est terminé, il n'y a rien à rejouer (erreur).

### Plafonds d'un tour

`--max-turns N` (au plus `tools.max_rounds`), `--max-tokens N` (invite + réponse, tous les appels du tour) et `--max-budget-usd X` (d'après `price_input` / `price_output` du modèle, en dollars par million de tokens ; refusé sans prix) arrêtent les **outils** d'un tour qui a trop dépensé : l'appel en cours est refusé, le modèle répond en clair avec ce qui est fait, et la requête sort avec le code **3**. Le plafond se vérifie à la fin de chaque appel au modèle : le dernier peut le dépasser. Les tokens des sous-agents ne comptent pas dans ces plafonds par tour (ils comptent dans le budget du jour). Des plafonds permanents (par tour, par jour, par profil) se posent dans la section `budget:` de `config.yaml` : voir [config.md](config.md#budget--plafonds-de-consommation).

## Sous-commandes

![CLI : neo sessions list](../assets/screenshots/cli/sessions.png)

![CLI : neo doctor](../assets/screenshots/cli/doctor.png)

| Commande | Rôle |
|---|---|
| `neo update [--check] [--tag vX.Y.Z] [--force] [--download-only] [-- args d'install.sh]` | cherche, télécharge, vérifie (`.sha256`, puis `SHA256SUMS`) et installe la dernière release GitHub (`deploy/get.sh`, embarqué dans le binaire). Linux : `sudo ./install.sh update`, donc depuis un compte avec sudo (l'enveloppeur l'exécute sous VOTRE compte, pas sous `neo`) ; macOS : remplace `neo` et `neo-server` dans `~/.local`. Dépôt privé : `GH_TOKEN` ou `gh auth login` |
| `neo sessions list [-n N] [--all]` | sessions récentes, à l'heure de la machine (runs cron et travaux du tableau exclus, comme dans la WebUI ; `--all` : archivées comprises) |
| `neo sessions show <ID> [-n N]` | derniers messages d'une session |
| `neo sessions trace <ID> [TRACE] [--otlp]` | les [traces](tracing.md) d'une session, ou l'une d'elles en arbre |
| `neo sessions runs <ID>` | les derniers tours et leurs appels ; lequel a été [coupé](runs.md) |
| `neo sessions reconcile <ID> <APPEL> --done` \| `--not-done` | dit si un appel au résultat inconnu a eu un effet |
| `neo sessions resume <ID>` \| `abandon <ID>` | reprend le tour coupé, ou l'abandonne |
| `neo sessions workflows <ID>` \| `resume <ID> --workflow <RUN>` | les [graphes de sous-agents](workflows.md#reprise) de la conversation et leurs tâches, ou la reprise de l'un d'eux |
| `neo sessions rename <ID> <titre…>` | renomme |
| `neo sessions delete <ID> [-y]` | supprime (demande confirmation sans `-y`) ; supprime aussi l'espace de travail des outils, au mieux |
| `neo config path` / `show` | chemin et contenu de `config.yaml` (les secrets vivent dans `.env`) |
| `neo config get <clé>` | valeur effective (défauts compris) d'un réglage (`tools.max_rounds`) ou de toute une section (`skills`) ; les secrets sont masqués |
| `neo config set <clé> <valeur>` / `unset <clé>` | change ou retire UN réglage (notation pointée, clé du schéma seulement ; valeur lue comme JSON/YAML, sinon texte). Le texte relu doit valider avec le chargeur du serveur, sinon rien n'est écrit ; écriture atomique 0600, version précédente dans `config.yaml.bak` ; dit si le changement est pris à chaud ou au redémarrage. Pas de plancher : la CLI est celle du propriétaire (le plancher ne protège que contre l'agent) |
| `neo config validate` | vérifie que `config.yaml` se charge comme au démarrage |
| `neo setup` | configuration pas à pas : fournisseur (OpenRouter, OpenAI, Groq, passerelle LiteLLM ou Ollama à l'adresse de votre choix, personnalisé), clé d'API (saisie masquée, Ctrl-C annule, écrite dans `.env` en 0600), modèle par défaut, **options** (refusées par défaut : mode d'approbation, démon d'outils, environnements Python/Node, skills autonomes), résumé ; rien n'est écrit avant la confirmation. Proposée automatiquement au premier lancement en terminal ; `NO_COLOR` désactive les couleurs, `NEO_ASCII=1` remplace les glyphes Unicode par de l'ASCII ; menu à flèches (↑↓, chiffres, Entrée, Échap) sur un terminal, numéros sinon |
| `neo studio status [--json]` | ce qui est installé du Studio (draw.io, Mermaid, Excalidraw) |
| `neo studio install drawio\|mermaid\|excalidraw\|ffmpeg\|drawio-mcp [--from <fichier ou dossier>]` | télécharge l'éditeur (release officielle de draw.io, ou paquets npm officiels), vérifie ses empreintes épinglées (SHA-256 / SHA-512) puis le met en service sous `<dossier de données>/studio/<éditeur>/` ; `--from` : un `draw.war` local, ou un dossier contenant les `.tgz` npm. `drawio-mcp` installe le **serveur MCP** de draw.io (`@drawio/mcp`, npm, Node ≥ 18.14 requis) sous `<dossier de données>/studio/drawio-mcp/` puis déclare `mcp_servers.drawio` s'il n'existe pas (`--from` : un cache npm local, `--offline`) |
| `neo skills list` \| `show` \| `accept` \| `deprecate` \| `revoke` \| `rollback` \| `evaluate` | les [skills écrits par l'agent](skills.md#la-vie-dun-skill-de-lagent) : état, constats, historique et décisions |
| `neo plugins` | sélecteur texte (hors terminal : message) |
| `neo plugins list` (`ls`) `[--enabled] [--user\|--no-bundled] [--plain] [--json]` | plugins et état (`enabled`, `disabled`, `not enabled`) |
| `neo plugins show <nom>` (`info`) | détails d'un plugin installé |
| `neo plugins capabilities [nom]` | capacités déclarées contre accordées |
| `neo plugins validate <dossier> [--json]` | contrôles d'admission statiques (code 1 en cas d'échec) |
| `neo plugins doctor [cible] [--ci]` | contrôles statiques d'un plugin (chemin ou identifiant) |
| `neo plugins install <identifiant> [--force] [--ref <sha40>] [--enable\|--no-enable] [--allow-removed] [--no-deps\|--yes-deps]` | installe depuis Git (`owner/repo[/dossier]`, URL Git) ; n'active jamais sans `--enable` |
| `neo plugins remove <nom>` (`rm`, `uninstall`) | retire l'arbre, son enregistrement d'installation et toute trace dans `config.yaml` |
| `neo plugins enable <nom>` / `disable <nom>` | écrit `plugins.enabled` / `plugins.disabled` (clé canonique) |
| `neo oracle [status\|say\|brief\|night\|new\|work\|show\|close\|notes\|on\|off\|set]` | [Oracle](oracle.md#dans-le-terminal--neo-oracle), l'assistant unique : lui parler (`say` attend les rapports du travail délégué), suivre et clore son travail, ses notes, ses réglages |
| `neo feed post TITRE [--status S] [--link URL]` | ajoute une ligne libre au Journal du « Dashboard » (script, déploiement, alerte maison) ; lien http(s) seulement |
| `neo backup [-o FICHIER] [--with-secrets]` | archive `.tar.gz` du dossier de données ; la base est copiée à chaud (`VACUUM INTO`), `.env`, `vault.enc` et `mcp-tokens/` n'y sont qu'avec `--with-secrets`, jamais d'écrasement ; relue avant d'être annoncée |
| `neo restore ARCHIVE [--force]` | restaure dans le dossier de données (vide, ou mis de côté sous `<dossier>.avant-restauration-<date>` avec `--force`) ; chaque entrée est jugée (pas de `..`, de lien ni de fichier spécial) et comparée au manifeste de l'archive ; un échec ne change rien |
| `neo restore ARCHIVE --check` | dit si l'archive peut être restaurée : essayée dans un dossier temporaire, le dossier de données n'est pas touché ([Reprise après incident](recovery.md)) |
| `neo commit [CONSIGNE] [-a] [-y] [--print] [-m MODÈLE] [-p PROFIL] [--server ADRESSE]` | écrit le [message du commit](#message-de-commit--neo-commit) à partir des changements indexés, le montre, et ne commite qu'avec votre accord |
| `neo logout <ADRESSE>` | oublie la connexion gardée pour un [serveur distant](#serveur-distant--neo---server) derrière un SSO |
| `neo completion bash\|zsh\|fish` | écrit le script de [complétion du shell](#complétion-du-shell--neo-completion) |
| `neo eval FICHIER.yaml [-m MODÈLES] [--json] [--yolo] [--keep] [--only TEXTE]` (bancs d'essai : `--repeat`, `--jobs`, `--allow-commands`, `--no-sandbox`, `--allow-external`, `--out`) | lance des [cas de test](#cas-de-test--neo-eval) : un message par cas, dans une session neuve, puis des vérifications sur la réponse et les outils appelés ; code 0 si tout passe, 1 sinon |
| `neo agents new <nom>` | crée `<dossier de données>/agents/<nom>.md` à partir d'un modèle commenté (jamais d'écrasement) |
| `neo acp` | serveur [Agent Client Protocol](#éditeurs--neo-acp) sur stdin/stdout, pour Zed et JetBrains |
| `neo mcp serve [--only GROUPES] [--write] [-p PROFIL] [--server ADRESSE]` | laisse un [autre agent](mcp-serve.md) (Claude Code, Cursor, Codex…) lire vos conversations, votre mémoire, vos documents et vos tâches ; avec `--write`, y ajouter une tâche ou un souvenir, avec votre accord à chaque fois |
| `neo computer share --server ADRESSE [--only PROGRAMMES] [--name NOM]` | [prête l'écran](computer-use.md#votre-propre-ordinateur) de cette machine à vos conversations, jusqu'à Ctrl-C |
| `neo computer check [--only PROGRAMMES]` | dit si l'écran peut être vu, et quels programmes ouverts seraient prêtés |
| `neo agents` | liste les [agents personnalisés](#agents-personnalisés) de `<dossier de données>/agents/*.md` et les fichiers qu'elle n'a pas pu lire (code 1 s'il y en a) |
| `neo doctor` | contrôles en lecture seule : dossier, `config.yaml`, base et index plein texte, clé du modèle par défaut ; code 1 s'il y a un échec |
| `neo doctor --models` | en plus, demande à chaque fournisseur s'il propose encore les modèles déclarés, et nomme le plus proche de ceux qui ont disparu |
| `neo doctor --live` | en plus, [se sert de vos comptes pour de vrai](#essayer-ses-comptes--neo-doctor---live) : modèles, GitHub, GitLab, agendas, boîte mail, voix ; dit ce qui marche et ce que l'essai a coûté |
| `neo models` | les modèles déclarés : fournisseur, contexte, prix, niveaux d'effort |
| `neo models update` | télécharge les fiches des modèles ([models.dev](https://models.dev)) : efforts, images, prix, contexte. `--file` lit un fichier déjà téléchargé, `--reset` revient aux tables intégrées |
| `neo db copy-to-postgres` | copie la base SQLite du dossier de données dans la base PostgreSQL vide de `database.url_env` (serveur arrêté ; voir [`high-availability.md`](high-availability.md)) |
| `neo import-home CHEMIN [--dry-run] [--sessions] [-p PROFIL]` | reprend d'un `~/.hermes` d'hermes-agent les skills (scannés, sans écraser) et la mémoire (si elle est vide ici) ; `--sessions` : aussi les conversations, rangées dans le profil de `-p` ; ni cron, ni secrets |
| `neo version` | version |

Non repris de hermes-agent : `gateway`, `auth`, `model`, `kanban`, `profiles`, `worktree`, `web`. Un outil qui n'appelle que `chat`, `sessions` et les options ci-dessus est compatible ; pour le reste, utiliser l'app ou éditer `config.yaml`.

`neo plugins` : lecture, activation, installation depuis Git et retrait (`update`, `search`, `browse`, `check-updates` et `pack` n'existent pas). Aucun code de plugin n'est exécuté.

## Commandes du REPL

![CLI : /help](../assets/screenshots/cli/help.png)

| Conversation | |
|---|---|
| `/new [agent]` | nouvelle conversation, avec un autre agent si on le nomme |
| `/sessions [n]`, `/resume [id]` | conversations récentes ; `/resume` seul ouvre une liste à filtrer |
| `/fork [titre]` | continue dans une copie, l'original ne bouge pas ; les fichiers de la session sont copiés quand c'est possible (sinon la CLI dit pourquoi, et la copie partage ceux de l'original) |
| `/title [texte]`, `/history [n]` | titre ; derniers messages |
| `/btw <question>` | une question à part : la réponse vient de la conversation, sans outil, et n'y est pas ajoutée |
| `/undo` | retire le dernier message et sa réponse ; les fichiers restent tels quels |
| `/retry` | relance un tour échoué ou interrompu |
| `/copy [n]` | copie la dernière réponse (ou la n-ième en partant de la fin) dans le presse-papiers, par la séquence OSC 52 : le terminal doit l'accepter (tmux : `set -g set-clipboard on`) ; 56 Kio au plus |
| `/export [fichier]` | écrit la conversation en Markdown (`neo-<session>.md` par défaut), lisible par le seul compte qui lance `neo` (sur un VPS, celui du service : donner un dossier où il peut écrire) ; n'écrase jamais un fichier |
| `/clear`, `/quit` | efface l'écran (la conversation continue) ; quitte (aussi Ctrl-D) |

| Travail | |
|---|---|
| `/code` | [mode Code](#mode-code--code), ci-dessous |
| `/plan [on\|off\|demande]` | [mode plan](#mode-plan) ; `/plan <demande>` l'active et envoie la demande |
| `/matrix [on\|off]` | mode Matrix, ci-dessous |
| `/diff [fichier]` | ce que l'agent a changé, depuis sa première écriture de chaque fichier (dans une session de code : depuis le début de la branche) |
| `/rollback [id]` | montre ce qui serait défait, demande, puis remet un fichier dans l'état d'avant une écriture ; l'état quitté est gardé aussi |
| `/review [quoi]` | demande une relecture des changements, sans rien modifier ; `/review sécurité` précise ce qui compte |
| `/init` | demande un `AGENTS.md` pour le dossier (améliore celui qui existe) |
| `/yolo`, `/permissions` | bascule les approbations ; règles de la session : approbations, dossiers, réseau |

| Modèle et contexte | |
|---|---|
| `/model [nom]` | choisit le modèle ; seul, un menu |
| `/effort [niveau\|auto]` | durée de réflexion, ci-dessous |
| `/fast [on\|off]` | palier prioritaire du fournisseur, si le modèle déclare un `fast_tier` |
| `/context` | ce qui remplit la fenêtre de contexte |
| `/compact [sujet]` | résume l'ancien pour faire de la place ; les messages résumés sont remplacés |
| `/usage` | jetons et coût de la conversation, et la part relue du cache du fournisseur |

| neo | |
|---|---|
| `/status` | session, modèle, modes, contexte, dossier |
| `/agents`, `/skills`, `/mcp`, `/memory` | agents et sous-agents ; commandes personnalisées et des skills ; serveurs MCP et leur état ; ce que neo retient |
| `/learn` | relit la conversation et garde l'utile (mémoire, skill) |
| `/doctor`, `/help` | contrôles de l'installation ; la liste |

`/diff` (hors session de code) et `/rollback` lisent les copies faites avant chaque écriture : il faut `tools.checkpoints.enabled: true` (voir [config.md](config.md)). Ce qu'une commande shell a changé n'y est pas.

Les noms d'autres agents marchent aussi : `/branch`, `/rename`, `/side`, `/rewind`, `/continue`, `/reset`, `/compress`, `/reasoning`, `/cost`, `/stats`, `/checkpoint`, `/restore`, `/allowed-tools`, `/checkup`, `/exit`, `/q`. Une commande personnalisée ou un skill nommé `review` ou `init` passe avant la commande du même nom ; pour les autres, la commande l'emporte.

![CLI : /status et /context](../assets/screenshots/cli/status.png)

### Fichiers, images et commandes dans un message

![CLI : @fichier et !commande](../assets/screenshots/cli/input.png)

| À taper | Effet |
|---|---|
| `@chemin` | joint le fichier au message ; **Tab** le cherche dans le dossier (`@greet` trouve `src/greet.rs`), sans les fichiers ignorés par Git ; `@src/a.rs:10-20` ne prend que ces lignes, `@src/` joint la liste d'un dossier |
| `@image.png` | joint une image (PNG, JPEG, GIF, WebP) ; glisser le fichier sur le terminal marche aussi. Il faut un modèle qui voit (`routing.vision`) |
| `!commande` | la lance ici, vous-même, sans carte ; sa sortie part avec votre message suivant |

Chaque fichier joint est nommé sous le message, avec sa taille ; celui qui ne l'est pas aussi, avec la raison. Les fichiers qui portent des secrets (`.env`, clés, identifiants) sont **refusés**. Limites : 100 000 caractères par fichier, 300 000 par message, 8 images ; la sortie d'une commande est coupée à 30 000 caractères. Un `@nom` qui n'est pas un fichier reste du texte.

`!commande` tourne dans le dossier où `neo` a été lancé, avec vos droits et hors de tout isolement ; Ctrl-C l'arrête. Les clés des fournisseurs sont retirées de son environnement, pour qu'un `!env` ne les envoie pas au modèle. Chaque commande a son shell : `!cd` ne change rien à la suivante.

`-q` n'interprète ni `@` ni `!` : le message part tel quel.

### Commandes personnalisées

Une consigne que vous répétez devient une commande : un fichier Markdown par commande, dont le nom est celui du fichier.

```markdown
---
description: Rédiger les notes d'une version
argument-hint: <version>
---
Rédige les notes de la version $1 à partir des commits depuis la version précédente.
```

Enregistré dans `commands/notes-version.md`, il s'appelle par `/notes-version 1.3.0` : dans la CLI (REPL et `neo -p`), le chat web, l'app et les éditeurs. L'en-tête est facultatif.

- **Où** : `~/.neo/commands/` (`$NEO_HOME/commands/`) pour toutes vos conversations ; `.neo/commands/` à la racine d'un dépôt pour ce projet seulement, dans la CLI et les éditeurs (à partager dans Git avec l'équipe). Celle du projet l'emporte, puis la vôtre, puis le skill du même nom.
- **Arguments** : `$ARGUMENTS` reçoit tout ce qui suit le nom, `$1` à `$9` ses mots (des guillemets en groupent plusieurs). Sans emplacement dans le texte, les arguments sont ajoutés à la fin.
- **Nom** : 1 à 40 lettres minuscules, chiffres et tirets, en commençant par une lettre ; pas celui d'une commande de neo (`help`, `new`, `model`…).
- Le fichier est relu à chaque appel, 64 Kio au plus, liens symboliques ignorés. C'est du texte pour le modèle : rien n'y est exécuté, et l'agent garde ses droits et ses demandes d'accord habituels. Lisez les commandes d'un dépôt que vous ne connaissez pas avant de les appeler.
- Sur le web : Réglages → Skills → Commandes personnalisées (écriture réservée aux administrateurs). La sauvegarde Git les inclut.

Une commande `/nom-de-skill [instruction]` d'un skill activé envoie le contenu du skill au modèle, comme dans l'app. Ctrl-C interrompt le tour en cours (la réponse partielle est enregistrée comme interrompue) ; un second Ctrl-C quitte aussitôt (code 130) ; à l'invite, Ctrl-C efface la ligne. **Tab** complète les commandes, les modèles déclarés, les skills et les `@fichiers` ; une commande mal tapée propose la plus proche. Pendant qu'un modèle ou un outil travaille, une ligne `thinking… 3s` (ou `running shell_exec… 12s`) le dit sur stderr ; elle n'apparaît que sur un terminal en couleurs, jamais avec `-Q`. En quittant, la CLI affiche la commande qui reprend la conversation.

Les options du chat valent avant ou après `chat` (`neo -p work chat -q "…"`) ; devant une autre commande, elles sont refusées. Un message sans `-q` (`neo "bonjour"`) n'est pas envoyé : la CLI indique la bonne écriture.

### Effort et mode Matrix

![CLI : le sélecteur d'effort](../assets/screenshots/cli/effort.png)

`/effort` seul ouvre un sélecteur : un panneau de LED allumé jusqu'au niveau choisi, d'autant plus vif que l'effort est élevé. ←/→ (ou un chiffre) changent de niveau, `a` revient à *auto* (le niveau médian du modèle), `m` bascule le mode Matrix, Entrée valide, Échap annule. Seuls les niveaux du modèle sont proposés. `/effort high` règle sans ouvrir le sélecteur ; hors terminal, `/effort` affiche le niveau et la liste. L'animation suit le terminal : demi-blocs en 24 bits ou 256 couleurs, blocs tramés en 16 couleurs, jauge fixe `[####----]` avec `NO_COLOR`, `TERM=dumb` ou `NEO_ASCII=1` ; elle s'arrête d'elle-même après 45 s sans touche.

`/matrix` active le **mode Matrix** pour la session (l'invite le rappelle : `matrix ❯`) : l'agent peut décomposer un travail entre plusieurs sous-agents et n'en rapporter que la synthèse (voir [web.md](web.md) et [config.md](config.md)). « mode Matrix » écrit dans un message, `-q` compris, vaut pour ce message.

![CLI : une dispersion en cours](../assets/screenshots/cli/matrix.png)

L'invite revient quand le rapport est lu. Pendant ce temps, une ligne par phase montre un signe par agent ; Ctrl-C arrête les agents et garde dans la conversation ce qui est déjà fait. Une dispersion lancée depuis le terminal s'arrête avec lui ; lancée sur le serveur, elle survit à un redémarrage. Une délégation (`delegate_task`) encore au travail à la fin du tour est attendue de la même façon.

### Mode Code : `/code`

`/code` ouvre une session sur un dépôt GitHub ou GitLab, en trois étapes : le **dépôt**, la **branche**, l'**environnement** (*New environment* en crée un sur place : réseau, variables, secrets, script de préparation). Taper filtre la liste ; un nom absent peut être cherché en ligne ; Échap revient à l'étape d'avant.

![CLI : /code, le choix du dépôt](../assets/screenshots/cli/code.png)

`/code propriétaire/nom [branche] [environnement]` saute les étapes données ; un projet GitLab s'écrit `gitlab:groupe/nom`. Le clone est fait aussitôt, et l'invite rappelle où l'on est : `boutique neo/3f2a1c ❯`.

| Dans la session | Effet |
|---|---|
| `/code` | les changements, et ce qui n'est pas encore poussé |
| `/code diff [fichier]` | le diff depuis le début de la branche |
| `/code push [message]` | pousse ; le message sert à commiter ce qui ne l'est pas |
| `/code pr [--draft] [titre]` | pousse, puis ouvre la pull request (*merge request* sur GitLab) |
| `/code watch [auto\|off]` | suit la PR jusqu'à sa fusion : l'agent corrige les contrôles en échec et répond aux relectures. `auto` : sans demander avant de pousser ou de répondre |
| `/code comments [rm <n>]` | dans une relecture : le brouillon, ou en retirer un commentaire |
| `/code send` | dans une relecture : montre les commentaires, demande, puis les envoie |
| `/code fetch` | récupère ce que d'autres ont poussé |
| `/code end` | termine la session et détruit le dossier ; propose de pousser s'il reste du travail |

Partout : `/code new` (une autre session), `/code list` (passer à une autre), `/code env` et `/code env rm <nom>` (les environnements), `/code login [github\|gitlab]` et `/code logout [github\|gitlab]` (connexion).

![CLI : une session de code](../assets/screenshots/cli/code-session.png)

`/code review <adresse>` relit la PR de quelqu'un d'autre (`propriétaire/nom#12` marche aussi ; `propriétaire/nom` liste les PR ouvertes) : l'agent prépare des commentaires ligne par ligne, et rien ne part avant `/code send`.

![CLI : la relecture d'une PR](../assets/screenshots/cli/code-review.png)

Le suivi (`/code watch`) est fait par **neo-server** : il doit tourner sur le même dossier de données, et ses cartes d'accord s'ouvrent dans la WebUI. Ce qu'il fait et ses limites : [web.md](web.md).

Le dossier est jetable, l'environnement reste ; les secrets suivent les mêmes règles que dans la WebUI (voir [web.md](web.md)).

## Agents personnalisés

Un fichier `<dossier de données>/agents/<nom>.md` définit un **sous-agent préréglé** que `delegate_task` peut nommer (`{"tasks":[{"goal":"…","agent":"reviewer"}]}`) ; le serveur et la CLI les lisent à chaque délégation (pas de redémarrage) et le modèle voit leur liste dans la description de l'outil.

```markdown
---
description: Relit un diff sans rien modifier
tools: [file, web]        # read (fichiers, sans écriture), file, terminal, web, search ; défaut : tous
max_rounds: 12            # tours d'outils au plus (1 à tools.max_rounds) ; défaut : le réglage global
model: rapide             # un modèle déclaré dans config.yaml (ou `auto` : routage par difficulté, voir config.md) ; défaut : celui des sous-agents
---
Tu es un relecteur exigeant. Cherche les bogues, pas le style. …
```

Le corps est le rôle, ajouté au prompt du sous-agent. Un agent ne peut que **retirer** des outils (jamais en ajouter ; les `toolsets` de la tâche réduisent encore) ; approbations, plancher dur et politique du profil s'appliquent comme à tout sous-agent. Le nom (`[a-z0-9_-]`, 40 caractères au plus) est celui du fichier sauf clé `name`. Limites : 32 agents, 16 Ko par fichier. `neo agents` liste ce qui est lu et pourquoi un fichier est ignoré ; `neo agents new <nom>` écrit un modèle à compléter. Un agent peut aussi être **propre à un profil** : `<dossier de données>/profiles/<profil>/agents/<nom>.md` remplace l'agent global du même nom pour ce profil. Le modèle les découvre avec `delegate_task {"action":"agents"}`.

Le nom `explore` est celui de l'agent intégré qui [répond aux questions sur les fichiers](config.md#delegation--sous-agents) (outils `read`, 25 tours) : un fichier `explore.md` le remplace, par exemple pour lui donner un `model:` moins cher.

## Message de commit : `neo commit`

```bash
git add -p
neo commit                        # propose un message, puis : commiter, modifier, un autre, annuler
neo commit "ferme le ticket 42"   # ce que le diff ne dit pas (raison, ticket, langue)
neo commit -a -y                  # tous les fichiers suivis, sans question
neo commit --print                # le message seul, sur stdout ; rien n'est commité
```

Le modèle lit les changements indexés et les derniers titres du dépôt, pour en suivre le style. `git commit` est ensuite lancé tel quel, dans votre terminal : vos hooks, votre signature et votre éditeur (« modifier ») s'appliquent. Annuler rend le code 1 ; sinon c'est celui de Git.

**Ce qui part au modèle** : la liste des fichiers, le diff (environ 11 000 caractères, partagés entre les fichiers quand il est plus gros), les derniers titres et votre consigne. Le contenu des fichiers sensibles (`.env`, clés privées…) n'est pas envoyé, et les secrets reconnus ailleurs sont masqués. Avec `--server`, c'est le modèle de ce serveur qui écrit ; Git reste sur votre poste.

## Complétion du shell : `neo completion`

Tab complète les commandes et leurs options :

```bash
# bash : dans ~/.bashrc
source <(neo completion bash)
# zsh : dans ~/.zshrc, après compinit
source <(neo completion zsh)
# fish
neo completion fish > ~/.config/fish/completions/neo.fish
```

Refaites le fichier de fish après une mise à jour ; bash et zsh relisent le script à chaque ouverture.

## Cas de test : `neo eval`

Pour valider un prompt, un skill ou un agent personnalisé avant de l'activer, sur un modèle bon marché :

```yaml
model: rapide                 # facultatif (sinon le modèle du profil) ; `profile:` aussi
cases:
  - name: capitale
    message: "Quelle est la capitale de la France ?"   # `/nom-de-skill …` teste un skill
    then: ["En un mot ?"]     # facultatif : la suite de la conversation ; `expect` porte sur la dernière réponse
    expect:
      contains: [Paris]       # chacun doit apparaître dans la réponse
      not_contains: [Lyon]
      matches: "(?i)^paris"   # une expression régulière
      ignore_case: true       # pour contains / not_contains
      tools_called: [read_file]
      tools_not_called: [terminal]
      max_tool_calls: 5
      no_tool_errors: true
```

Chaque cas tourne dans une session neuve, supprimée ensuite (`--keep` la garde ; `model:` peut aussi se poser par cas). Sans `--yolo`, une action qui demande une approbation est refusée : rien n'est modifié sans l'avoir voulu. Le rapport est une ligne `PASS`/`FAIL` par cas (avec les attentes non tenues), puis un total : tokens, part relue du cache, coût ; `--json` écrit un seul objet `{type:"eval", passed, failed, cases:[…]}`. Au plus 200 cas, 512 Ko.

### Comparer des modèles sur vos cas

Pour choisir un modèle, donnez-en plusieurs : `neo eval cas.yaml -m rapide,approfondi,local`, ou `models: [rapide, approfondi, local]` dans le fichier. Chaque cas est joué sur chacun (huit modèles au plus).

![CLI : neo eval sur trois modèles](../assets/screenshots/cli/eval.png)

Le premier tableau donne le résultat et la durée de chaque cas, le second le total de chaque modèle : cas réussis, durée moyenne, tokens, part relue du cache, coût. La dernière ligne nomme le moins cher de ceux qui réussissent tout ; si un prix manque, le plus rapide.

- `-m` remplace tous les modèles du fichier, y compris le `model:` d'un cas. Un nom inconnu est refusé avant le premier appel.
- Une réponse donnée par un modèle de secours compte comme un échec : elle ne dit rien du modèle essayé.
- Le coût vient du montant facturé quand le fournisseur le rapporte, sinon des prix de `config.yaml`. Un cas joué une fois ne prouve pas tout : relancez avant de décider.
- Code de sortie 0 dès qu'un modèle réussit tous les cas. Avec `--json` : `{type:"eval", models:[…], cases:[…]}`.

### Mesurer un changement : `--against`

Un réglage, un modèle ou une nouvelle version de neo dépense-t-il moins, avec d'aussi bonnes réponses ? Gardez un essai, changez une chose, comparez :

```bash
neo eval cas.yaml --yolo --json > avant.json
neo config set tools.shell.compact_output false
neo eval cas.yaml --yolo --against avant.json
```

Le tableau donne, pour les cas joués les deux fois : cas réussis, tokens, part relue du cache, coût, durée, et l'écart de chacun. Un cas qui ne réussit plus est nommé.

[`eval-tokens.yaml`](../examples/eval-tokens.yaml) est un jeu tout prêt : un long fichier de code, une longue sortie de commande, une conversation, un outil cherché à la demande, une question répartie sur beaucoup de fichiers. Il n'écrit que dans le dossier `token-check` de l'espace de travail, d'où `--yolo`. Les modèles sont vraiment appelés, et facturés. Les réponses varient d'un essai à l'autre : un écart de quelques pour cent ne veut rien dire.

Pour comparer des configurations sur des tâches avec des fichiers, dans des dossiers isolés, avec des validateurs et une référence, écrivez un [banc d'essai](benchmarks.md) (`format: 2`).

## Essayer ses comptes : `neo doctor --live`

`neo doctor` lit la configuration ; `--live` se sert des accès. À lancer après l'installation, un changement de clé, ou quand quelque chose ne répond plus.

![CLI : neo doctor --live](../assets/screenshots/cli/doctor-live.png)

| Essayé | Ce qui est fait |
|---|---|
| Chaque modèle déclaré | une question d'une ligne, avec un outil à appeler ; `warn` s'il répond sans appeler l'outil |
| GitHub, GitLab | le nom du compte et le nombre de dépôts |
| Agendas, boîte mail | les rendez-vous des 7 jours, le nombre de messages non lus |
| Voix | une phrase dite puis réécoutée ; une seconde de silence s'il n'y a que la transcription |

Rien n'est écrit chez personne, et rien ne part sans cette commande. Les questions aux modèles sont payantes (moins d'un centime chacune, le plus souvent) et comptent dans vos dépenses. Ne sont pas essayés : la génération d'images et de vidéos, qui coûterait plus, les harnais externes et les serveurs MCP. Code 1 si un essai échoue. Le même essai est dans l'interface : Réglages › Système › Docteur.

## Entrée `stream-json`

`--input-format stream-json` (avec `-q`) lit **une ligne JSON par message** sur stdin et exécute un tour par message `user`, dans la même session : un script pilote ainsi une longue session sans relancer `neo`. Les sorties suivent `--output-format` (un objet résultat par tour).

```json
{"type":"user","text":"Lis README.md et résume-le"}
{"type":"interrupt"}
{"type":"approval_response","id":"…","decision":"once"}
{"type":"clarify_response","id":"…","answers":["blue"]}
```

Quand le tour a besoin d'un accord ou d'une réponse, la CLI écrit sur stdout une ligne `approval_request` / `clarify_request` portant un `id` ; répondez avec le message correspondant (sans réponse, la demande reste en attente ; au plus 64 demandes ouvertes). La fin de stdin termine la session.

## Éditeurs : `neo acp`

`neo acp` fait de neo l'agent d'un éditeur (Zed, JetBrains, Neovim…) par l'Agent Client Protocol ; `neo acp install zed` ou `neo acp install jetbrains` écrit le réglage de l'éditeur. Diffs, terminal, reprise des conversations, modes, et ce que ce mode n'isole pas : [`docs/fr/editors.md`](editors.md).

## Serveur distant : `neo --server`

![CLI : neo --server](../assets/screenshots/cli/remote.png)

```bash
neo --server https://neo.<tailnet>.ts.net          # converser
neo --server neo.<tailnet>.ts.net -c               # reprendre la dernière conversation, commencée au téléphone ou sur le web
git diff | neo --server neo.<tailnet>.ts.net -q -  # une question, une réponse
```

La conversation, le modèle, les outils et la mémoire restent **sur le serveur** ; ici, on ne fait que taper et lire. Ni configuration, ni clé, ni base sur cette machine. L'invite porte le nom du serveur, pour ne pas se tromper d'endroit : c'est là que l'agent agit.

- **Connexion par Tailscale** : rien à faire, comme pour l'app et le web ; votre compte doit être dans `auth.allowed_logins`. Aucun mot de passe, et rien n'est gardé sur le disque. `https` obligatoire (`http` seulement vers cette machine).
- **Connexion par le SSO de l'entreprise** (Okta, Entra ID, Keycloak…) : la première commande ouvre votre navigateur sur la page de connexion, puis continue dans le terminal. Les suivantes ne demandent rien pendant 12 heures, même dans un script : un jeton d'accès, sans moyen de le renouveler, est gardé dans `sign-ins/` du dossier de données, lisible par vous seul. `neo logout <adresse>` l'efface. L'administrateur doit avoir [ouvert le terminal](installation/kubernetes-sso.md#ouvrir-le-terminal--neo---server) ; sinon la CLI le dit.
- **SSO sans navigateur ici** (machine jointe en SSH) : la CLI affiche l'adresse à ouvrir ailleurs. La page finale ne se charge pas, c'est normal : copiez son adresse dans le terminal.
- **Depuis ici** : `@fichier`, les images et `!commande` lisent **cette** machine et envoient le résultat au serveur. C'est la façon de lui montrer un fichier local.
- **Approbations, questions, plans** : posés dans ce terminal ; si vous répondez d'abord sur le téléphone, la carte se retire. Sans terminal (`-q` dans un script), un autre écran connecté peut répondre ; sinon l'appel est refusé.
- **Coupure** : un tour continue sans vous. La CLI se reconnecte (deux minutes d'essais environ) et affiche ce qui manque ; sinon elle donne la commande de reprise.
- **Options** : `-q`, `-m`, `-p`, `-r`, `-c`, `--cwd`, `--plan`, `--yolo`, `-Q`, `--show-reasoning`, `--output-format`. Refusées : `--max-*`, `--json-schema`, `--input-format`, `--retry`.
- **Commandes** : `/new`, `/sessions`, `/resume`, `/fork`, `/title`, `/history`, `/undo`, `/plan`, `/yolo`, `/model`, `/effort <niveau|auto>`, `/compact`, `/usage`, `/status`, `/skills`, vos commandes personnalisées du serveur et celles des skills. Les autres (`/diff`, `/code`, `/doctor`…) sont sur la page web du serveur ou dans la CLI de la machine qui l'héberge.

## Approbations dans le terminal

```
⚠  Approval needed: delete
   $ rm -rf build
   [o]nce / [s]ession / [a]lways / [d]eny (default) >
```

Seul ce qui est offert par la carte est accepté (`s`, `a` seulement si la politique les permet) ; toute autre réponse, la ligne vide, Ctrl-C et Ctrl-D **refusent**. Sans réponse au bout de `tools.approval_timeout_s`, refus ; une réponse tapée après coup ne vaut pas pour la question suivante. **Entrée non interactive** (stdin redirigé) : aucune question possible, donc refus, sauf `--yolo`. Les questions de `clarify` acceptent un numéro de choix ou un texte libre.

## Outils

Les outils (`shell_exec`, fichiers, web, `execute_code`) viennent du démon `neo-toolrunner` : `tools.enabled: true` et le démon joignable, comme pour le serveur ([isolation](administration/isolated-tools.md), [installation](installation/vps-linux.md)). Le démon sert le serveur et la CLI en même temps (quatre connexions au plus, quatre appels à la fois en tout) ; en quittant, la CLI n'arrête que les processus qu'elle a lancés. Sans démon, la CLI discute sans outils (skills et mémoire marchent quand même). Les outils sont figés à la création de la session.

`search_files` cherche aussi dans les PDF, documents Office et notes du dossier, et l'agent cite la page : [Interroger vos documents](documents.md).

## Sur le VPS (kit de déploiement)

`deploy/install.sh` installe `neo-cli` (binaire réel) et `neo` (enveloppeur, `deploy/neo-cli-wrapper.sh`). L'enveloppeur exécute la CLI **comme le service** : utilisateur `neo`, `NEO_HOME=/var/lib/neo`, donc mêmes sessions, mêmes `config.yaml` et `.env`, mêmes plugins que l'app ; `neo plugins install …` s'y exécute sous l'utilisateur du service (le code d'un plugin ne tourne que dans le démon d'outils isolé). Depuis root : `runuser --pty` ; depuis un autre compte : `sudo -u neo` (le droit de sudo est requis). Terminal séparé (pty) contre l'injection de frappes ; environnement neutre (`env -i` : TERM, LANG et NO_COLOR seulement). Un `Ctrl-C` interrompt un tour comme sur un poste de développement ; seul le tout dernier repli (ni `--pty` ni `sudo`, session sans terminal de contrôle) l'en empêche, et l'enveloppeur le dit. Ne pas écrire dans une même session depuis la CLI et l'app en même temps. Les chemins relatifs d'un dossier illisible par `neo` se résolvent depuis `/`.

## Écarts et limites

- **Pas de planificateur** : la CLI ne lance ni cron, ni dispatcher Kanban, ni curateur de skills (seul `neo-server` les pilote). Les outils `cronjob_manage` et Kanban écrivent dans la base ; un serveur lancé ensuite les exécute.
- **Pas de plafond de tours** : la limite de tours simultanés (`tools.max_concurrent_turns`), la durée maximale d'un tour (30 minutes par défaut, `tools.max_turn_s`) et le watchdog mémoire du serveur ne s'appliquent pas (un seul tour à la fois, interruptible par Ctrl-C).
- **Une seule voix par session** : ne pas écrire dans une même session depuis la CLI et l'app en même temps ; il n'y a pas de verrou entre les deux processus. Avec `--server`, la question ne se pose pas : c'est le serveur qui tient la conversation.
- **Journal** : les lignes de journal du noyau (compression, secours de modèle, audit de `cli_run`) sortent sur stderr, comme le serveur.
- **Historique de saisie** : les 1000 dernières lignes tapées dans le REPL sont gardées dans `<dossier Neo>/cli_history` (lisible par vous seul, 0600) et reviennent avec la flèche haut à la session suivante. Une ligne qui commence par une espace n'y est pas écrite ; les réponses aux cartes et les secrets n'y vont jamais. Supprimez le fichier pour l'oublier.
- **Ce que les tests automatiques ne couvrent pas** : l'éditeur de ligne et Ctrl-C sur un vrai terminal. Liste de contrôle : [vérification de la CLI](contributing/cli-checks.md).
