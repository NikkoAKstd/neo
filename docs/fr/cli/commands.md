# Sous-commandes

`neo <commande>` : tout ce qui n'est pas une conversation. [La CLI](../cli.md).

## Configurer

| Commande | Rôle |
|---|---|
| `neo setup` | configuration pas à pas, proposée au premier lancement dans un terminal |
| `neo config path` / `show` | chemin et contenu de `config.yaml` (les secrets vivent dans `.env`) |
| `neo config get <clé>` | valeur effective (défauts compris) d'un réglage (`tools.max_rounds`) ou de toute une section (`skills`) ; les secrets sont masqués |
| `neo config set <clé> <valeur>` / `unset <clé>` | change ou retire UN réglage ; une valeur invalide n'écrit rien |
| `neo config validate` | vérifie que `config.yaml` se charge comme au démarrage |

**`neo setup`** demande, dans cet ordre :

1. le fournisseur : OpenRouter, OpenAI, Groq, une passerelle LiteLLM ou Ollama à l'adresse de votre choix, ou un fournisseur personnalisé ;
2. la clé d'API : saisie masquée, Ctrl-C annule, écrite dans `.env` en 0600 ;
3. le modèle par défaut ;
4. les **options**, refusées par défaut : mode d'approbation, démon d'outils, environnements Python/Node, skills autonomes.

Un résumé suit, et rien n'est écrit avant votre confirmation. Sur un terminal, le menu se parcourt aux flèches (↑↓, chiffres, Entrée, Échap) ; ailleurs, avec des numéros. `NO_COLOR` désactive les couleurs, `NEO_ASCII=1` remplace les glyphes Unicode par de l'ASCII.

**`neo config set`** prend la notation pointée, pour les clés du schéma seulement ; la valeur est lue comme JSON/YAML, sinon comme du texte.

- Le texte relu doit valider avec le chargeur du serveur, sinon rien n'est écrit. L'écriture est atomique, en 0600, et la version précédente reste dans `config.yaml.bak`.
- La commande dit si le changement est pris à chaud ou au redémarrage.
- Pas de plancher : la CLI est celle du propriétaire (le plancher ne protège que contre l'agent).

## Conversations

![CLI : neo sessions list](../../assets/screenshots/cli/sessions.png)

| Commande | Rôle |
|---|---|
| `neo sessions list [-n N] [--all]` | sessions récentes, à l'heure de la machine (runs cron et travaux du tableau exclus, comme dans la WebUI ; `--all` : archivées comprises) |
| `neo sessions show <ID> [-n N]` | derniers messages d'une session |
| `neo sessions trace <ID> [TRACE] [--otlp]` | les [traces](../tracing.md) d'une session, ou l'une d'elles en arbre |
| `neo sessions trace <ID> --timeline <TRAVAIL> [--otlp]` | tout ce qu'un run, un workflow, un run Matrix ou un sous-agent a traversé, [redémarrages compris](../tracing.md#un-travail-plus-long-que-sa-trace) |
| `neo sessions runs <ID>` | les derniers tours et leurs appels ; lequel a été [coupé](../runs.md) |
| `neo sessions reconcile <ID> <APPEL> --done` \| `--not-done` | dit si un appel au résultat inconnu a eu un effet |
| `neo sessions resume <ID>` \| `abandon <ID>` | reprend le tour coupé, ou l'abandonne |
| `neo sessions workflows <ID>` \| `resume <ID> --workflow <RUN>` | les [graphes de sous-agents](../workflows.md#reprise) de la conversation et leurs tâches, ou la reprise de l'un d'eux |
| `neo sessions rename <ID> <titre…>` | renomme |
| `neo sessions delete <ID> [-y]` | supprime (demande confirmation sans `-y`) ; supprime aussi l'espace de travail des outils, au mieux |

## Travailler avec l'agent

| Commande | Rôle |
|---|---|
| `neo commit [CONSIGNE] [-a] [-y] [--print] [-m MODÈLE] [-p PROFIL] [--server ADRESSE]` | écrit le [message du commit](code.md#message-de-commit--neo-commit) à partir des changements indexés, le montre, et ne commite qu'avec votre accord |
| `neo eval FICHIER.yaml [-m MODÈLES] [--json] [--yolo] [--keep] [--only TEXTE]` (bancs d'essai : `--repeat`, `--jobs`, `--allow-commands`, `--no-sandbox`, `--allow-external`, `--out`) | lance des [cas de test](eval.md#cas-de-test--neo-eval) : un message par cas, dans une session neuve, puis des vérifications sur la réponse et les outils appelés ; code 0 si tout passe, 1 sinon |
| `neo retention [--json]` | ce que ce serveur conserve et combien de temps, et qui est sous séquestre ([conservation](../enterprise.md)) ; ne change rien |
| `neo export-agent <nom> [--output FICHIER]` | écrit un agent dans `<nom>.neo-agent.tar`, comme [Exporter](../web/agent-editor.md) de l'éditeur ; n'écrase jamais |
| `neo preview-agent <fichier> [--json] [--diff]` | ce qu'un tel fichier contient et changerait ici, et les modèles, dossiers et serveurs MCP qui manquent ; n'écrit rien, code 2 quand il manque quelque chose ; `--diff` montre aussi les lignes qui changent |
| `neo import-agent <fichier> [--update] [--model ancien=nouveau]` | crée un NOUVEL agent depuis un tel fichier : personnalité, description, cas de test et sous-agents ; ses droits, compétences et fichiers joints sont laissés de côté, et c'est dit. `--update` écrit ces fichiers par-dessus ceux de l'agent de ce nom ; les fichiers remplacés par un texte différent sont nommés et gardés dans son dossier `before-import`. `--model ancien=nouveau` (répétable) écrit un modèle de ce serveur là où le fichier en nomme un qui lui manque |
| `neo agents new <nom>` | crée `<dossier de données>/agents/<nom>.md` à partir d'un modèle commenté (jamais d'écrasement) |
| `neo agents` | liste les [agents personnalisés](customize.md#agents-personnalisés) de `<dossier de données>/agents/*.md` et les fichiers qu'elle n'a pas pu lire (code 1 s'il y en a) |
| `neo skills list` \| `show` \| `accept` \| `deprecate` \| `revoke` \| `rollback` \| `evaluate` | les [skills écrits par l'agent](../skills.md#la-vie-dun-skill-de-lagent) : état, constats, historique et décisions |
| `neo oracle [status\|say\|brief\|night\|new\|work\|show\|close\|notes\|on\|off\|set]` | [Oracle](../oracle.md#dans-le-terminal--neo-oracle), l'assistant unique : lui parler (`say` attend les rapports du travail délégué), suivre et clore son travail, ses notes, ses réglages |
| `neo feed post TITRE [--status S] [--link URL]` | ajoute une ligne libre au Journal du « Dashboard » (script, déploiement, alerte maison) ; lien http(s) seulement |

## Modèles et comptes

![CLI : neo doctor](../../assets/screenshots/cli/doctor.png)

| Commande | Rôle |
|---|---|
| `neo models` | les modèles déclarés : fournisseur, contexte, prix, niveaux d'effort |
| `neo models update` | télécharge les fiches des modèles ([models.dev](https://models.dev)) : efforts, images, prix, contexte. `--file` lit un fichier déjà téléchargé, `--reset` revient aux tables intégrées |
| `neo doctor` | contrôles en lecture seule : dossier, `config.yaml`, base et index plein texte, clé du modèle par défaut ; code 1 s'il y a un échec |
| `neo doctor --models` | en plus, demande à chaque fournisseur s'il propose encore les modèles déclarés, et nomme le plus proche de ceux qui ont disparu |
| `neo doctor --network` | [vérifie le réseau](../network.md) : chaque hôte dont cette configuration a besoin (nom, connexion, certificat) ; `--export` les liste seulement |
| `neo doctor --live` | en plus, [se sert de vos comptes pour de vrai](#essayer-ses-comptes--neo-doctor---live) : modèles, GitHub, GitLab, agendas, boîte mail, voix ; dit ce qui marche et ce que l'essai a coûté |
| `neo logout <ADRESSE>` | oublie la connexion gardée pour un [serveur distant](remote.md) derrière un SSO |

## Sauvegarde et données

| Commande | Rôle |
|---|---|
| `neo backup [-o FICHIER] [--with-secrets]` | archive `.tar.gz` du dossier de données ; la base est copiée à chaud (`VACUUM INTO`), `.env`, `vault.enc` et `mcp-tokens/` n'y sont qu'avec `--with-secrets`, jamais d'écrasement ; relue avant d'être annoncée |
| `neo restore ARCHIVE [--force]` | restaure dans le dossier de données (vide, ou mis de côté sous `<dossier>.avant-restauration-<date>` avec `--force`) ; chaque entrée est jugée (pas de `..`, de lien ni de fichier spécial) et comparée au manifeste de l'archive ; un échec ne change rien |
| `neo restore ARCHIVE --check` | dit si l'archive peut être restaurée : essayée dans un dossier temporaire, le dossier de données n'est pas touché ([Reprise après incident](../recovery.md)) |
| `neo db copy-to-postgres` | copie la base SQLite du dossier de données dans la base PostgreSQL vide de `database.url_env` (serveur arrêté ; voir [`high-availability.md`](../high-availability.md)) |
| `neo db use-this-folder` | lie la base PostgreSQL à ce dossier de données, après une restauration ou un déplacement (serveurs arrêtés ; voir [`high-availability.md`](../high-availability.md#le-dossier-et-la-base-vont-ensemble)) |
| `neo import-home CHEMIN [--dry-run] [--sessions] [-p PROFIL]` | reprend d'un `~/.hermes` d'hermes-agent les skills (scannés, sans écraser) et la mémoire (si elle est vide ici) ; `--sessions` : aussi les conversations, rangées dans le profil de `-p` ; ni cron, ni secrets |

## Plugins et Studio

| Commande | Rôle |
|---|---|
| `neo plugins` | sélecteur texte (hors terminal : message) |
| `neo plugins list` (`ls`) `[--enabled] [--user\|--no-bundled] [--plain] [--json]` | plugins et état (`enabled`, `disabled`, `not enabled`) |
| `neo plugins show <nom>` (`info`) | détails d'un plugin installé |
| `neo plugins capabilities [nom]` | capacités déclarées contre accordées |
| `neo plugins validate <dossier> [--json]` | contrôles d'admission statiques (code 1 en cas d'échec) |
| `neo plugins doctor [cible] [--ci]` | contrôles statiques d'un plugin (chemin ou identifiant) |
| `neo plugins install <identifiant> [--force] [--ref <sha40>] [--enable\|--no-enable] [--allow-removed] [--no-deps\|--yes-deps]` | installe depuis Git (`owner/repo[/dossier]`, URL Git) ; n'active jamais sans `--enable` |
| `neo plugins remove <nom>` (`rm`, `uninstall`) | retire l'arbre, son enregistrement d'installation et toute trace dans `config.yaml` |
| `neo plugins enable <nom>` / `disable <nom>` | écrit `plugins.enabled` / `plugins.disabled` (clé canonique) |
| `neo studio status [--json]` | ce qui est installé du Studio (draw.io, Mermaid, Excalidraw) |
| `neo studio install drawio\|mermaid\|excalidraw\|ffmpeg\|drawio-mcp [--from <fichier ou dossier>]` | télécharge et vérifie un éditeur du [Studio](../web/studio.md), ou le serveur MCP de draw.io |

**`neo studio install`** prend la release officielle de draw.io, ou les paquets npm officiels, vérifie ses empreintes épinglées (SHA-256 / SHA-512), puis met l'éditeur en service sous `<dossier de données>/studio/<éditeur>/`. `--from` lit un `draw.war` local, ou un dossier contenant les `.tgz` npm.

`drawio-mcp` installe le **serveur MCP** de draw.io (`@drawio/mcp`, npm, Node ≥ 18.14 requis) sous `<dossier de données>/studio/drawio-mcp/`, puis déclare `mcp_servers.drawio` s'il n'existe pas (`--from` : un cache npm local, `--offline`).

`neo plugins` : lecture, activation, installation depuis Git et retrait (`update`, `search`, `browse`, `check-updates` et `pack` n'existent pas). Aucun code de plugin n'est exécuté.

## Autres programmes

| Commande | Rôle |
|---|---|
| `neo acp` | serveur [Agent Client Protocol](scripting.md#éditeurs--neo-acp) sur stdin/stdout, pour Zed et JetBrains |
| `neo mcp serve [--only GROUPES] [--write] [-p PROFIL] [--server ADRESSE]` | laisse un [autre agent](../mcp-serve.md) (Claude Code, Cursor, Codex…) lire vos conversations, votre mémoire, vos documents et vos tâches ; avec `--write`, y ajouter une tâche ou un souvenir, avec votre accord à chaque fois |
| `neo computer share --server ADRESSE [--only PROGRAMMES] [--name NOM]` | [prête l'écran](../computer-use.md#votre-propre-ordinateur) de cette machine à vos conversations, jusqu'à Ctrl-C |
| `neo computer check [--only PROGRAMMES]` | dit si l'écran peut être vu, et quels programmes ouverts seraient prêtés |

## Le programme

| Commande | Rôle |
|---|---|
| `neo update [--check] [--tag vX.Y.Z] [--force] [--download-only] [-- args d'install.sh]` | cherche, télécharge, vérifie et installe la dernière release |
| `neo completion bash\|zsh\|fish` | écrit le script de [complétion du shell](#complétion-du-shell--neo-completion) |
| `neo version` | version |

**`neo update`** vérifie `.sha256`, puis `SHA256SUMS`, avec `deploy/get.sh`, embarqué dans le binaire.

- **Linux** : il lance `sudo ./install.sh update`, donc depuis un compte avec sudo (l'enveloppeur l'exécute sous VOTRE compte, pas sous `neo`).
- **macOS** : il remplace `neo` et `neo-server` dans `~/.local`.
- **Dépôt privé** : `GH_TOKEN` ou `gh auth login`.

Non repris de hermes-agent : `gateway`, `auth`, `model`, `kanban`, `profiles`, `worktree`, `web`. Un outil qui n'appelle que `chat`, `sessions` et les [options](../cli.md#options-neo-et-neo-chat) est compatible ; pour le reste, utiliser l'app ou éditer `config.yaml`.

## Essayer ses comptes : `neo doctor --live`

`neo doctor` lit la configuration ; `--live` se sert des accès. À lancer après l'installation, un changement de clé, ou quand quelque chose ne répond plus.

![CLI : neo doctor --live](../../assets/screenshots/cli/doctor-live.png)

| Essayé | Ce qui est fait |
|---|---|
| Chaque modèle déclaré | une question d'une ligne, avec un outil à appeler ; `warn` s'il répond sans appeler l'outil |
| GitHub, GitLab | le nom du compte et le nombre de dépôts |
| Agendas, boîte mail | les rendez-vous des 7 jours, le nombre de messages non lus |
| Voix | une phrase dite puis réécoutée ; une seconde de silence s'il n'y a que la transcription |

Rien n'est écrit chez personne, et rien ne part sans cette commande. Les questions aux modèles sont payantes (moins d'un centime chacune, le plus souvent) et comptent dans vos dépenses. Ne sont pas essayés : la génération d'images et de vidéos, qui coûterait plus, les harnais externes et les serveurs MCP. Code 1 si un essai échoue. Le même essai est dans l'interface : Réglages › Système › Docteur.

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
