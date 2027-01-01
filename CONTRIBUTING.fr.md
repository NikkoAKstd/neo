# Contribuer à neo

[English](CONTRIBUTING.md) · Français

Merci de votre intérêt ! Ce guide couvre le workflow de contribution pour le code, la documentation et la configuration.

---

## Rapide : signaler un bug ou proposer une amélioration

- **Bug** : ouvrez une *issue* avec la version (`neo version`), les journaux utiles et les étapes pour le reproduire
- **Amélioration** : ouvrez une *issue* avec le cas d'usage et les alternatives envisagées
- **Vulnérabilité** : n'ouvrez pas d'*issue*, suivez [`SECURITY.fr.md`](SECURITY.fr.md)

---

## Environnement de développement

### Prérequis
- **Rust** : version dans `rust-toolchain.toml` (installé via `rustup`)
- **Node.js 20+** (22 en CI) + `npm` (pour `web/`)
- **Tailscale** (pour tests d'intégration réels)
- **Outils optionnels** : `zig` + `cargo-zigbuild` (archive Linux depuis un autre système), `cargo-deny`, `cargo-audit`

### Clone & build
```bash
git clone https://github.com/<votre-fork>/neo.git
cd neo
cargo build --workspace           # debug
cargo test --workspace            # tests unitaires + intégration
```

### Interface web (dev)
```bash
cd web
npm ci
npm run dev                       # http://localhost:3000 (hot reload)
# Contre un vrai serveur : voir docs/fr/web/extending.md, « Développement de l'interface »
```

---

## Workflow de contribution

### 1. Fork & branche
```bash
git checkout -b feat/ma-fonctionnalite origin/develop
# ou fix/mon-correctif, docs/ma-page, chore/...
```

### 2. Commits atomiques & signés
- Un commit = un changement logique
- Message conventionnel : `type(scope): description`
  - Types : `feat`, `fix`, `docs`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `style`, `revert`, `security`
  - Exemple : `feat(server): add timeout config for tool approvals`
- **Signer** : `git commit -s` (DCO — Developer Certificate of Origin)

### 3. Tests locaux obligatoires
```bash
scripts/ci-local.sh                    # tout ce que vérifie la CI
scripts/ci-local.sh --only fmt         # une seule étape
```

### 4. Push & Pull Request
```bash
git push origin feat/ma-fonctionnalite
```
Ouvrez la PR vers **`develop`** et remplissez le modèle.

**Le titre compte** : `type(scope): description`. Il devient le commit, la note de version et le prochain numéro (`feat` → mineure, `fix` → correctif, `!` → rupture). La CI le vérifie. [Tous les types](docs/fr/contributing/ci-cd.md#branches-et-versions).

---

## Règles de code

### Rust
- **Edition 2021**, `rust-toolchain.toml` fait foi
- `cargo fmt` (style par défaut) — pas de `rustfmt.toml` custom
- `cargo clippy` — `-D warnings` en CI
- **Pas de `unwrap()`/`expect()` en production** — gérer les `Result`/`Option`
- **Doc comments** (`///`) sur tout `pub` — `cargo doc --no-deps` doit passer
- **Tests** : unitaires à côté du code (`#[cfg(test)]`), d'intégration dans `tests/` ou `crates/*/tests/`
- Les commentaires du code sont surtout en français, la langue des débuts du projet. Les nouveaux peuvent être en anglais ou en français

### Sécurité (critique)
- **Aucun secret** en dur (clés API, tokens, mots de passe) — variables d'env seulement
- **Pas de `unsafe`** sans justification documentée + revue dédiée
- **Isolation** : tout code exécutant des outils utilisateur passe par `neo-toolrunner` (démon isolé)
- **Validation d'entrée** : toute donnée externe (config, API, tools) validée au plus tôt

### Configuration (`config.yaml`)
- Schéma validé au démarrage (`crates/store/src/config.rs`)
- Nouvelles clés : ajouter dans le schéma + la page de leur section dans `docs/config/` et `docs/fr/config/` + `docs/examples/config.example.yaml` + valeurs par défaut sensées
- **Jamais** de secrets dans `config.yaml` — `.env` (0600) seulement

---

## Documentation

### Où écrire
| Contenu | Emplacement |
|---------|-------------|
| Installer neo, un mode par page | `docs/installation/` |
| Régler et vérifier un serveur Linux | `docs/administration/` |
| Utiliser neo (web, CLI, skills, configuration, dépannage) | `docs/*.md` |
| Architecture, vérifications, releases | `docs/contributing/` |
| La version française de chaque page | `docs/fr/`, même nom de fichier |
| Contrats, modèles de menace, décisions et notes de conception (en français seulement pour l'instant) | `docs/fr/contributing/` |

Index : [utilisation](docs/fr/README.md), [contribution](docs/fr/contributing/README.md). Règles d'écriture : [`docs/fr/contributing/documentation.md`](docs/fr/contributing/documentation.md).

### Standards
- **L'anglais d'abord, le français à côté** : changer une page met à jour les deux versions
- Phrases courtes, termes expliqués à leur première apparition
- **Pas de numéro de jalon, de lot ou de phase** : dites ce que la chose fait
- **Exemples vérifiés** : chaque commande et chaque clé vient du dépôt
- **Images** dans `docs/assets/` ; les captures sont **générées** par `scripts/screenshots`, jamais retouchées à la main

### Captures d'écran de l'interface

Les images de la WebUI et de la CLI qui illustrent le `README.md` et `docs/` se régénèrent en une commande, sur des données fictives et un faux modèle local (rien d'externe) :

```bash
cd scripts/screenshots && npm ci
node capture.mjs                  # tout ; --only web/today pour une image ; --check pour contrôler sans rien lancer
```

**Une pull request qui change l'apparence de l'interface** (écran, libellé, mise en page, thème, commande ou sortie de la CLI) **régénère les captures concernées**, relit les images et commite les PNG **et** `docs/assets/screenshots/manifest.json`. La CI vérifie la cohérence du manifeste et des liens Markdown (`capture.mjs --check`) ; elle ne peut pas juger si une image est à jour : c'est à l'auteur de la PR. Mode d'emploi complet, ajout d'une capture et limites : [`scripts/screenshots/README.md`](scripts/screenshots/README.md).

### Vérifier la documentation
```bash
node scripts/check-doc-links.mjs                 # liens, ancres, paires anglais-français
node scripts/screenshots/capture.mjs --check     # captures
```

### Le site de la documentation

Il est construit à partir de `docs/` par [`site/`](site/README.md), et publié par GitHub Actions :

```bash
cd site && npm ci
npm run dev                       # http://localhost:5173
```

---

## Tests

### Lancer les tests
```bash
# Tous
cargo test --workspace

# Un crate spécifique
cargo test -p neo-server

# Tests d'intégration (certains sont #[ignore] — ex: soak, outils)
cargo test -p neo-server --test e2e_tools -- --ignored --nocapture

# Tests Linux seul (démon outils, cgroups) — dans conteneur privilégié
scripts/linux-test.sh --privileged --release -p neo-server --test soak_tools -- --ignored --nocapture
```

### Écrire des tests
- **Unitaires** : dans le même fichier, module `tests`
- **Intégration** : `crates/<crate>/tests/*.rs` ou `tests/*.rs`
- **E2E** : `crates/server/tests/e2e_*.rs` — marqueurs `#[ignore]` si besoin VPS/cgroups
- **Property-based** : `proptest` bienvenu pour parsers, validateurs

---

## Release & versioning

- **SemVer** : `MAJOR.MINOR.PATCH`
- **Automatique** : les titres des pull requests décident du prochain numéro ; ne le changez jamais vous-même
- **`develop`** publie des préversions à la demande (`1.14.0-rc.1`), **`main`** les versions stables. Voir [vérifications et releases](docs/fr/contributing/ci-cd.md)
- **Archive Linux** : `scripts/package-release.sh`

---

## Labels GitHub utiles

| Label | Usage |
|-------|-------|
| `good first issue` | Première contribution bienvenue |
| `help wanted` | Besoin d'aide / bloqué |
| `documentation` | Amélioration doc |
| `security` | Impact sécurité (revue stricte) |
| `breaking change` | API/config incompatible |
| `needs triage` | Nouvel issue non trié |

---

## Code of Conduct

Ce projet suit le **Contributor Covenant v2.1**. En participant, vous vous engagez à respecter une communauté inclusive et bienveillante.

---

## Revue

Les fichiers sensibles (installation, sécurité, confinement, authentification) ont un propriétaire désigné dans `.github/CODEOWNERS` ; sa revue est demandée.

---

## Licence

En contribuant, vous acceptez que vos contributions soient sous **licence MIT** (comme le projet).