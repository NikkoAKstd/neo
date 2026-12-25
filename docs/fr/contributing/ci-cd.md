# Vérifications et releases

Les mêmes vérifications tournent sur votre poste et sur GitHub.

| Quoi | Quand | Où |
|---|---|---|
| `scripts/ci-local.sh` | avant chaque pull request | votre poste |
| `ci.yml` | à chaque pull request et à chaque merge sur `main` | GitHub |
| `release.yml` | à chaque merge sur `main` : publie si la version est nouvelle | GitHub |
| `site.yml` | à chaque merge qui touche la documentation : publie le site | GitHub |
| `nightly.yml`, `docker.yml` | à la main (*Actions › Run workflow*) | GitHub |

## Vérifier en local

```bash
scripts/ci-local.sh                     # fmt, clippy, test, web, vscode, shell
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
| `deny`, `audit` | licences et vulnérabilités (sautées si `cargo-deny` ou `cargo-audit` manque) |
| `privileged` | confinement du démon d'outils (Linux, cgroup v2) |

Il faut la version de Rust de `rust-toolchain.toml` et Node 22. `target/` peut dépasser 50 Go : voir [`CLAUDE.md`](../../../CLAUDE.md).

Tests de la base sur PostgreSQL :

```bash
NEO_TEST_POSTGRES_URL='postgres://neo:neo@127.0.0.1:5432/neo?sslmode=disable' \
  cargo test -p neo-store -p neo-server
```

## Publier une release

1. Dans la pull request, changez la version :

   ```bash
   scripts/bump-version.sh patch        # ou minor, major, X.Y.Z
   scripts/ci-local.sh
   ```

   C'est aussi le moment de rafraîchir ce que Neo sait des modèles, avec `scripts/model-table/gen_efforts.py` (niveaux d’effort), `gen_vision.py` (modèles sans vision) et `gen_prices.py` (prix) : le serveur ne va jamais les chercher lui-même.

2. Fusionnez. `release.yml` lit la version de `Cargo.toml`. Si le tag `vX.Y.Z` n'existe pas, il construit et publie la release.

Une release contient l'archive Linux x86_64, les archives macOS (Apple Silicon et Intel), `get.sh` et les sommes de contrôle. Une pull request qui ne change pas la version ne publie rien.

À la main, depuis un poste : `scripts/release.sh vX.Y.Z` vérifie, crée le tag et le pousse ; le même workflow publie.

L'image Docker n'est **pas** construite par une release : lancez `docker.yml` à la main.

## Construire une archive soi-même

```bash
scripts/package-release.sh              # Linux x86_64
scripts/package-release-macos.sh        # macOS
```

Compiler directement sur le serveur : `deploy/build-on-vps.sh`, à lancer en root sur ce serveur. Le script documente ses options en tête de fichier ; l'essai à blanc est `--dry-run`. Mode d'emploi : [serveur Linux](../installation/vps-linux.md).

## Le site de la documentation

`site/` fait de `docs/` un site web, en anglais et en français. `site.yml` le construit et le publie sur GitHub Pages. L'essayer sur son poste : [`site/README.md`](../../../site/README.md).

## Fichiers utiles

| Fichier | Rôle |
|---|---|
| `scripts/ci-local.sh` | toutes les vérifications |
| `scripts/check-doc-links.mjs` | liens, ancres, traductions et vocabulaire de la documentation |
| `scripts/screenshots/capture.mjs --check` | cohérence des captures |
| `scripts/bump-version.sh`, `scripts/release.sh`, `scripts/release-plan.sh` | version et publication |
| `deploy/get.sh`, `deploy/install.sh` | installation et mise à jour |
