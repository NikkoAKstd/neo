# Intelligence de code

L'outil `code_intel` répond à cinq questions sur le code d'un dossier, à côté des outils de recherche et de fichiers :

| `action` | réponse |
|---|---|
| `definition` | où `symbol` est défini, avec sa signature et le type ou le module qui le contient |
| `references` | toutes les mentions de `symbol`, avec la fonction où elles sont et si c'est un appel ; commentaires et chaînes exclus |
| `callers` | les appels de la fonction `symbol`, chacun avec la fonction qui le fait |
| `callees` | ce que la fonction `symbol` appelle et que le dossier définit |
| `diagnostics` | où les fichiers sous `path` ne s'analysent pas |

`path` restreint chacune à un dossier ou à un fichier. L'outil ne fait que lire : il ne demande jamais d'approbation et
fonctionne en mode plan et dans les sous-agents en lecture seule. Il est **désactivé par défaut** :

```yaml
tools:
  code_intel:
    enabled: true
    language_server: false   # éditeur seulement, voir plus bas
    language_server_unsandboxed: false
```

L'agent ne peut pas l'activer lui-même : tout ce qui est sous `tools.` est protégé de son outil `config`.

## Deux moteurs derrière une seule interface

| | index syntaxique | serveur de langage |
|---|---|---|
| où | partout : interface web, messageries, CLI, éditeur | là où les outils tournent sur votre machine seulement (`neo acp`, `neo --tools local`) |
| langages | Rust, Python, JavaScript, TypeScript, Go, Java, C, C++, C#, Ruby, PHP | Rust (rust-analyzer) |
| compare | des noms | ce que les noms désignent |
| diagnostics | erreurs de syntaxe | ce que rust-analyzer trouve sans compiler, un fichier à la fois |
| exécute du code du dépôt | jamais | il le peut |
| demande | rien | rust-analyzer et un `Cargo.toml` |

Avec `language_server: true`, le serveur est interrogé d'abord. L'index répond à sa place, et la réponse dit pourquoi,
quand le serveur manque, échoue, met plus de 60 secondes, ne trouve rien, ou n'a pu lire qu'une partie du projet
(interrogé sur les références, il en oublierait alors sans le dire).

## L'index syntaxique

Construit avec [tree-sitter](https://tree-sitter.github.io/) au premier appel sur un dossier, gardé en mémoire, et mis à
jour à chaque appel : seuls les fichiers dont la date ou la taille a changé sont réanalysés.

Il connaît des noms, pas des types : deux méthodes appelées `new` sont pour lui un seul nom. Vérifiez la ligne avant de
vous y fier. `diagnostics` ne vérifie ni les types, ni les imports, ni l'emprunt : lancez le compilateur et les tests
pour cela. `callers` et `callees` forment un graphe d'appels de cette sorte, un cran à la fois : un appel fait à travers
une valeur, un trait ou dans le corps d'une macro peut manquer. Le serveur de langage les résout (sa hiérarchie
d'appels).

Il regarde les mêmes endroits que les outils de fichiers, et pas plus loin :

- seulement dans le dossier ; les liens symboliques ne sont pas suivis ; un dossier de l'hôte garde ses refus ;
- `.gitignore` et `.ignore` sont respectés ; `.git`, `node_modules` et les dossiers cible de cargo sont sautés ;
- les fichiers d'identifiants ne sont pas lus ;
- au plus 20 000 fichiers et 96 Mo de code, des fichiers de 1 Mo au plus ; une réponse dit quand elle a été coupée.

Rien ne sort de la machine.

## Le serveur de langage

N'activez `language_server` **que pour des dépôts de confiance** : rust-analyzer lance cargo et la toolchain que le
dossier désigne, et un dépôt peut leur faire exécuter ses propres programmes. Il est donc **isolé** (Linux) : il lit
le dossier, le système et les toolchains, n'écrit que dans un dossier temporaire à lui et n'a pas de réseau.

Là où
c'est impossible, il n'est pas lancé et l'index répond ; `language_server_unsandboxed: true` le lance sous votre
compte. Ubuntu 23.10 et suivants brident par défaut les espaces de noms utilisateur : il n'y est donc pas lancé, sauf si
un administrateur les autorise (`kernel.apparmor_restrict_unprivileged_userns=0`).

neo réduit aussi ce qu'il exécute :

- scripts de build, macros procédurales, `cargo check` et préchauffage du cache sont coupés ;
- cargo est hors ligne (`CARGO_NET_OFFLINE`) : lancez `cargo fetch` une fois pour avoir les références entre crates ;
- le serveur ne reçoit pas votre environnement (clés d'API), seulement `PATH`, `HOME`, la langue et les dossiers Rust ;
- il n'est cherché que dans les dossiers absolus de `PATH` ;
- les endroits hors du dossier (bibliothèque standard, dépendances) sont comptés, pas montrés.

Installez-le avec `rustup component add rust-analyzer`. Il sert là où les outils tournent sur votre machine et non dans
le démon d'outils : `neo acp` dans un éditeur (`--tools editor`, ou quand `tools.enabled` est coupé), et
`neo --tools local` dans le terminal. Le démon, qui sert l'interface web, les messageries et la CLI, n'a que l'index syntaxique.

Scripts de build et macros coupés, une partie du code généré lui est inconnue, et il peut lister moins d'usages qu'il
n'y en a : quand cela compte, recoupez `references` avec l'index ou une recherche.

## Mesures face à la recherche

Sur le dépôt de neo (environ 400 fichiers source), binaire optimisé, 2026-12 :

| question | `code_intel` (index) | `search_files` |
|---|---|---|
| premier appel sur le dossier | 4 s (construit l'index) | – |
| vérification suivante des changements | 11 à 19 ms | – |
| où est-ce défini | 12 à 13 ms | 86 à 90 ms, avec un motif par sorte d'élément |
| où est-ce utilisé, nom rare | 25 à 42 ms ; 7 et 4 lieux | 81 à 84 ms ; 11 et 7 lignes, commentaires et chaînes compris |
| où est-ce utilisé, nom courant (`lock`, `ToolCtx`) | 92 à 160 ms ; s'arrête à 100 lieux | 82 à 84 ms ; jusqu'à 200 lignes |

rust-analyzer sur le même dépôt : 5 à 15 s pour la première réponse, puis environ 15 ms pour une définition et 3 s pour
les références ; il a listé 4 des 7 mentions trouvées par l'index (les trois autres étaient dans des assertions de
tests).

Ce sont les temps d'une machine. Mesurez les vôtres :

```bash
cargo test --release -p neo-tools --test intel -- --ignored --nocapture
```

Ce qu'un modèle y gagne dépend du modèle et de la tâche : comparez avec et sans au moyen d'un
[banc d'essai](benchmarks.md) (`tools.code_intel.enabled` est gardé dans ses essais isolés, et une configuration peut
retirer l'outil avec `without_tools: [code_intel]`). L'outil activé dans votre configuration, passez vos propres cas
deux fois, avec le même modèle :

```yaml
configs:
  - name: baseline          # sans l'outil : ce à quoi les autres sont comparés
    model: fast
    without_tools: [code_intel]
  - name: code-intel
    model: fast
```

Le rapport donne alors, pour chacune, les cas réussis, les appels d'outils, les tokens et la durée.

## Options examinées

| option | licence | retenue | pourquoi |
|---|---|---|---|
| tree-sitter et ses grammaires | MIT | oui | déjà dans neo (plan de `read_file`), beaucoup de langages, tolère les fichiers cassés, rien à compiler |
| `ignore` | Unlicense ou MIT | oui | déjà utilisé par la recherche de la CLI |
| rust-analyzer comme programme, par LSP | MIT ou Apache-2.0 | oui, sur réglage | vraie résolution des noms ; installé par la personne, pas livré ; le petit client est dans neo |
| `ra_ap_*` (rust-analyzer en bibliothèque) | MIT ou Apache-2.0 | non | API instable publiée chaque semaine, compilations longues, même besoin de lire la toolchain |
| `lsp-types`, `async-lsp` | MIT ; MIT ou Apache-2.0 | non | quelques requêtes ne les justifient pas |
| `syn` | MIT ou Apache-2.0 | non | Rust seulement, refuse les fichiers qui ne s'analysent pas |
| stack-graphs | MIT ou Apache-2.0 | non | peu de langages, des règles à maintenir par langage |

Plateformes : le démon d'outils est sous Linux ; les outils de l'éditeur sont offerts sous Linux et macOS.
L'index se compile avec un compilateur C (les grammaires) ; le serveur de langage est celui de la machine.

Un autre serveur de langage se branche derrière la même interface (`Backend` dans `crates/tools/src/intel/`) : un
programme, ses réglages et les dossiers auxquels il s'applique.
