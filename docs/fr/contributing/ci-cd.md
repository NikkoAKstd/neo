# Vérifications et releases

Les mêmes vérifications tournent sur votre poste et sur GitHub.

| Quoi | Quand | Où |
|---|---|---|
| `scripts/ci-local.sh` | avant chaque pull request | votre poste |
| `ci.yml` | à chaque pull request et à chaque merge sur `develop` ou `main` | GitHub |
| `pull-request.yml` | à chaque pull request : vérifie son titre et la branche visée | GitHub |
| `release.yml` | version stable à chaque merge sur `main` ; préversion de `develop` à la demande | GitHub |
| `release-retry.yml` | toutes les heures et à la main : relance une publication quand GitHub n'avait pas de Mac pour elle | GitHub |
| `site.yml` | à chaque merge sur `main` qui touche la documentation : publie le site | GitHub |
| `security.yml` | chaque lundi et à la main : [tous les tests de sécurité](security-tests.md), à part ; `ci.yml` les lance avec les autres tests | GitHub |
| `attest-files.yml`, `attest-image.yml` | appelés par une release : [signent et vérifient](supply-chain.md) ce qu'elle publie | GitHub |
| `reproducibility.yml` | chaque mois et à la main : construit deux fois le même commit et compare | GitHub |
| `trials.yml` | après chaque version, appelé par `release.yml`, et à la main : [installe et utilise les fichiers publiés](real-conditions.md) | GitHub |
| `connectors.yml` | chaque mercredi et à la main : [neo avec les vrais Slack, Teams et un vrai modèle](connector-tests.md), si des comptes de test sont réglés | GitHub |
| `nightly.yml` | chaque nuit et à la main : endurance, mémoire et charge | GitHub |
| `docker.yml` | à la main (*Actions › Run workflow*) | GitHub |

## Vérifier en local

```bash
scripts/ci-local.sh                     # fmt, clippy, test, web, vscode, shell, supply
scripts/ci-local.sh --full              # ajoute deny, audit et le banc d'isolation Linux
scripts/ci-local.sh --only web          # une seule étape
scripts/ci-local.sh --keep-going        # va au bout et résume les échecs
```

| Étape | Ce qu'elle vérifie |
|---|---|
| `fmt`, `clippy` | style et avertissements Rust |
| `test` | tous les tests Rust, sur SQLite |
| `web` | types, tests et construction de l'interface ; cohérence des captures d'écran ; liens, traductions et vocabulaire de la documentation |
| `vscode` | l'extension VS Code |
| `shell` | les scripts d'installation, sans réseau ni root |
| `supply` | licences et failles connues des paquets npm, liste des composants des releases, matrice des tests de sécurité |
| `deny`, `audit` | licences et vulnérabilités (sautées si `cargo-deny` ou `cargo-audit` manque) |
| `privileged` | confinement du démon d'outils (Linux, cgroup v2), avec les tests qui demandent root |

Sur GitHub, `ci.yml` vérifie aussi le code propre à macOS, depuis Linux (tâche `macos`), et lance les tests de la base et du serveur sur PostgreSQL. Tous les tests Rust, et ceux sur PostgreSQL, sont chacun répartis entre deux machines (`scripts/test-shard.sh`) ; les contrôles `test` et `postgres` en font le bilan.

Un test à qui il manque quelque chose sur votre machine (un navigateur, `Xvfb` et `xterm`, `tesseract`, les espaces de noms) affiche `SKIP` et passe. La CI installe ce qu'il faut et les relance avec `scripts/test-shard.sh --equipped`, où un tel test échoue. Dans un nouveau test, utilisez `neo_testkit::skip` : son fichier est alors pris tout seul.

`cargo test --workspace` lance tous les tests. Si [cargo-nextest](https://nexte.st) est installé, `scripts/ci-local.sh` s'en sert, comme la CI : les fichiers passent ensemble au lieu de l'un après l'autre, environ deux fois plus vite. Un test en échec n'est jamais relancé tout seul.

**Le même contenu n'est pas testé deux fois.** Quand une CI a déjà réussi sur exactement les mêmes fichiers, le plus souvent celle de la pull request qui vient d'être fusionnée, son résultat est réutilisé : le *Summary* de l'exécution nomme la précédente, et les contrôles apparaissent comme sautés. Les failles connues et les licences (`deny`, `audit`, `supply-chain`) sont toujours revérifiées, car elles changent sans que le code change. Un résultat sert pendant 7 jours. Au moindre doute, tout tourne. Pour tout relancer quand même : *Actions › CI › Run workflow*.

Sur GitHub, le contrôle `security` ne compile rien : il lit dans les comptes rendus des tests ce que chaque [test de sécurité](security-tests.md) est devenu. Un test absent ou qui s'est sauté lui-même compte comme un échec.

Il faut la version de Rust de `rust-toolchain.toml` et Node 22. `target/` peut dépasser 50 Go : voir [`CLAUDE.md`](../../../CLAUDE.md).

Tests de la base sur PostgreSQL :

```bash
NEO_TEST_POSTGRES_URL='postgres://neo:neo@127.0.0.1:5432/neo?sslmode=disable' \
  cargo test -p neo-store -p neo-server
```

## Branches et versions

```
feat/…, fix/…  ──squash──▶  develop  ──commit de merge──▶  main
                            v1.14.0-rc.1, rc.2…            v1.14.0
```

- **`develop`** reçoit toutes les pull requests. Un merge ne publie rien. Une **préversion** (*release candidate*) se publie à la demande, à la clôture de chaque phase du plan : *Actions › Release › Run workflow*, sur `develop`, case `prerelease` cochée (rien ne sort si seuls la documentation, les tests ou les contrôles ont changé depuis la précédente).
- **`main`** est ce que les gens installent. Y fusionner `develop` publie la **version stable**.

Personne n'écrit de numéro de version. `scripts/next-version.sh` le calcule d'après les titres des commits depuis la dernière version stable ; le plus fort l'emporte :

| Titre | Version |
|---|---|
| `feat!: …`, ou `BREAKING CHANGE: …` dans le message | majeure : 2.0.0 |
| `feat: …` | mineure : 1.14.0 |
| `fix`, `perf`, `refactor`, `security`, `revert`, `build` | correctif : 1.13.1 |
| `docs`, `test`, `ci`, `chore`, `style` | rien n'est publié |

Le nombre après `-rc.` augmente tout seul, et repart à 1 quand la version préparée change. `neo update` ne propose jamais une préversion. Pour en essayer une :

```bash
neo update --tag v1.14.0-rc.1
```

La version stable suivante est ensuite proposée comme d'habitude.

Le numéro est écrit dans un commit que seul le tag porte : sur les branches, `Cargo.toml` en garde un plus ancien. Ce commit y met aussi `release = true`, et les programmes n'affichent le numéro tel quel que dans ce cas.

Compilés depuis une branche, ils affichent `1.18.0-dev+4c56139` : la dernière version stable que contient le code, puis le commit (`scripts/build-version.sh`). `neo update` ne leur propose alors qu'une version stable plus récente. Sans git ni tags, par exemple depuis une archive des sources, il ne reste que le numéro de `Cargo.toml` : `1.13.0-dev`. `NEO_BUILD_VERSION` en impose un autre.

## Publier une version stable

Avant : regardez comment la dernière préversion s'est comportée [en conditions réelles](real-conditions.md), à la fin de ses notes, et faites les vérifications à la main qui y sont listées.

1. Ouvrez une pull request de `develop` vers `main`, intitulée `Release X.Y.Z`.
2. Fusionnez avec un **commit de merge**, pas un squash : la version se calcule sur les titres des commits.

`release.yml` publie les archives Linux (x86_64 et arm64), les archives macOS (Apple Silicon et Intel), l'extension VS Code, `get.sh` et les sommes de contrôle. Chaque fichier et chaque image part avec la liste de ses composants et une signature, que l'exécution vérifie : voir [Vérifier une version](supply-chain.md). Les notes sont les titres des commits, rangés par type.

Rien n'est publié avant que la CI du même commit soit verte (`scripts/release-wait-ci.sh`), ce qui prend une minute ou deux quand la pull request a déjà testé le même contenu ; les archives se compilent pendant ce temps. Si la CI échoue, rien ne sort : une fois relancée avec succès, utilisez *Re-run failed jobs* sur l'exécution de Release.

C'est aussi le moment de rafraîchir ce que Neo sait des modèles, avec `scripts/model-table/gen_efforts.py` (niveaux d’effort), `gen_vision.py` (modèles sans vision) et `gen_prices.py` (prix) : le serveur ne va jamais les chercher lui-même.

L'extension est aussi publiée sur le Visual Studio Marketplace (éditeur `nikkoakstd`), pour les versions stables seulement. Aucun jeton n'est enregistré : le Marketplace fait confiance à ce dépôt et au fichier `release.yml` (« Trusted Publishing »), donc renommer ce fichier arrête la publication.

En cas d'échec, relancez le job `marketplace` seul. L'extension s'y appelle « Neo Agent » : le Marketplace refuse un nom affiché déjà utilisé, et « Neo » l'est.

Elle est publiée de la même façon sur [Open VSX](https://open-vsx.org/extension/nikkoakstd/neo-vscode) : le job `openvsx` n'enregistre aucun jeton, Open VSX fait confiance à ce dépôt et à `release.yml`. En cas d'échec, relancez ce job seul.

Les versions stables publient aussi :

- la **formule Homebrew** (`scripts/homebrew-formula.sh`) dans `<propriétaire>/homebrew-tap`, quand le secret `HOMEBREW_TAP_TOKEN` existe. Avec une installation Homebrew, `neo update` et l'interface web renvoient à `brew upgrade neo`.
- le **kit Docker Sandboxes** sur `ghcr.io/<propriétaire>/neo-sandbox` (`scripts/docker-sandbox-publish.sh`, fait des deux archives Linux), à rendre public une fois lui aussi.
- le **chart Helm** sur `oci://ghcr.io/<propriétaire>/charts/neo` (un second paquet à rendre public une fois).

Le workflow appelle aussi `docker.yml`, qui pousse l'image Docker sur `ghcr.io/<propriétaire>/neo` pour amd64 et arm64 ; `latest` ne suit que les versions stables. Le propriétaire doit rendre le paquet public une fois, dans ses réglages GitHub. `docker.yml` se lance toujours à la main.

### Un correctif urgent

1. Partez de `main` avec une branche `hotfix/…` et ouvrez la pull request vers `main`, avec un titre `fix: …`.
2. Fusionnez : la version corrective est publiée.
3. Ouvrez une pull request de `main` vers `develop`, pour ne pas perdre le correctif.

### Si une publication échoue

Relancez la tâche en échec (*Actions › Release › Re-run failed jobs*). Les autres archives, l'image Docker et l'extension VS Code s'ajoutent à une version déjà publiée : leur échec ne bloque pas Linux x86_64. Les jobs de signature (`attest-*`) se relancent de même.

Tout se compile en même temps, sur une machine par système et par architecture. macOS attend souvent une machine : GitHub abandonne au bout d'une quinzaine de minutes. `release-retry.yml` relance alors la tâche toutes les heures, pendant 24 heures. Il ne le fait que si rien d'autre n'a échoué, si aucune autre publication de la même branche ne tourne ou n'attend, et tant qu'aucune version suivante n'a ses archives macOS. Pour voir ce qu'il ferait : *Actions › Release retry › Run workflow*, case cochée.

Pour essayer toute la construction sans rien publier : *Actions › Release › Run workflow*. Les archives restent dans les artefacts de l'exécution, et l'image Docker en est faite puis démarrée.

## Dépendances

Dependabot ouvre ses pull requests sur `develop` le lundi : une par écosystème pour les mises à jour mineures et correctives, une pour chaque mise à jour majeure. Les correctifs de sécurité arrivent sans attendre. La version de Rust se change à la main, partout à la fois : `rust-toolchain.toml`, les workflows et le `Dockerfile`.

## Construire une archive soi-même

```bash
scripts/package-release.sh              # Linux x86_64 (--target aarch64-unknown-linux-gnu : arm64)
scripts/package-release-macos.sh        # macOS
```

Compiler directement sur le serveur : `deploy/build-on-vps.sh`, à lancer en root sur ce serveur. Le script documente ses options en tête de fichier ; l'essai à blanc est `--dry-run`. Mode d'emploi : [serveur Linux](../installation/vps-linux.md).

## Le site de la documentation

`site/` fait de `docs/` un site web, en anglais et en français. `site.yml` le construit et le publie sur GitHub Pages. L'essayer sur son poste : [`site/README.md`](../../../site/README.md).

## Fichiers utiles

| Fichier | Rôle |
|---|---|
| `scripts/ci-local.sh` | toutes les vérifications |
| `scripts/test-shard.sh`, `.config/nextest.toml` | les tests Rust, en entier ou répartis entre plusieurs machines |
| `scripts/ci-green.sh` | dit si ce contenu exact a déjà passé la CI |
| `scripts/check-doc-links.mjs` | liens, ancres, traductions et vocabulaire de la documentation |
| `scripts/screenshots/capture.mjs --check` | cohérence des captures |
| `scripts/next-version.sh` | calcule la prochaine version d'après les titres des commits |
| `scripts/release-notes.sh`, `scripts/bump-version.sh` | notes de version ; écrit la version dans les fichiers |
| `scripts/release-wait-ci.sh` | attend la CI du commit avant de publier |
| `scripts/sbom.mjs`, `scripts/check-npm.mjs` | liste des composants d'une archive ; licences et failles connues des paquets npm |
| `scripts/security-tests.mjs` | matrice des tests de sécurité : les lancer, ou lire leurs résultats |
| `scripts/connectors.mjs` | [tests avec Slack, Teams et les programmes de l'API](connector-tests.md), avec un tableau par fournisseur |
| `scripts/trials/` | [essais en conditions réelles](real-conditions.md) |
| `scripts/check-pr.sh` | titre et branche visée d'une pull request |
| `.github/dependabot.yml` | mises à jour des dépendances |
| `deploy/get.sh`, `deploy/install.sh` | installation et mise à jour |
