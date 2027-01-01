# Consignes pour les agents

## Branches, titres et versions

- Une branche part de `develop` et sa pull request vise `develop` ; seuls `develop` et `hotfix/*` vont vers `main`. Le corps suit `.github/pull_request_template.md`.
- Le titre de la PR est un Conventional Commit (`feat(web): …`, `fix: …`, `!` pour une rupture) : il décide de la version et devient la note de version. Écrivez-le pour la personne qui utilise neo.
- **Ne changez jamais un numéro de version** (Cargo.toml, extension VS Code) : `release.yml` le calcule. Un merge sur `develop` ne publie rien : une préversion `X.Y.Z-rc.N` se déclenche à la main, à la clôture de chaque phase du plan (Actions › Release › Run workflow, `prerelease`, sur `develop`) ; `develop` fusionné dans `main` par un commit de merge = version stable.
- Détails : `docs/contributing/ci-cd.md`.

## Captures d'écran de l'interface : à tenir à jour

`docs/assets/screenshots/` contient les captures de la WebUI et de la CLI qui illustrent les README et la documentation, en anglais (`docs/`) et en français (`docs/fr/`). Elles sont **générées** par `scripts/screenshots/` (faux modèle local, données fictives, rien d'externe) : ne jamais les retoucher à la main.

**Dès que vous changez l'apparence de la WebUI ou de la CLI** (nouvel écran, libellé, mise en page, thème, commande ou sortie du REPL) :

1. régénérez les captures concernées : `cd scripts/screenshots && node capture.mjs --only web/<nom>` (ou `--only cli`, ou sans option pour tout) ; les binaires `neo-server` et `neo` (`NEO_BUILD_VERSION=<dernière version stable> cargo build -p neo-server -p neo-cli`, sinon la bannière montre une version de développement) et `web/out` (`cd web && npm run build`) doivent être à jour ;
2. **regardez les images produites** (elles peuvent être vides ou tronquées sans que la commande échoue) ;
3. commitez les PNG **et** `docs/assets/screenshots/manifest.json` dans le même commit que le changement d'interface ;
4. un nouvel écran = une entrée dans `scripts/screenshots/shots.mjs`, des données dans `seed.mjs` si besoin, et l'image référencée dans le Markdown concerné ;
5. chaque capture a sa version anglaise (`<nom>-en`), produite en même temps et montrée dans `docs/` ; un texte de démonstration nouveau se traduit dans `scripts/screenshots/english.mjs`.

`node scripts/screenshots/capture.mjs --check` (sans dépendance, lancé par la CI) vérifie que le manifeste, les fichiers et les liens Markdown sont cohérents. Détails et limites : `scripts/screenshots/README.md`.

## Documentation : anglais et français ensemble

`docs/` est en anglais, `docs/fr/` en français, avec les mêmes noms de fichiers : une page modifiée l'est dans les deux langues. Le site (`site/`) est construit depuis ces fichiers ; une nouvelle page s'ajoute à son menu, `site/.vitepress/nav.mjs`. `node scripts/check-doc-links.mjs` vérifie les liens et les paires.

## Espace disque : `target/` peut devenir critique

`target/` grossit vite (jusqu'à ~58 Go en debug) et l'espace d'écriture est un quota fixe : « No space left on device » en plein build. **Avant chaque build ou campagne de tests, si la taille devient critique** (`du -sh target`, ou erreur d'écriture), supprimez-la : `rm -rf target/debug/incremental`, puis au besoin `cargo clean` (ou `cargo clean -p <crate>`). Pour les tests, `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0` réduit fortement l'empreinte.

## graphify

This project has a knowledge graph at graphify-out/ with god nodes, community structure, and cross-file relationships.

Rules:
- When graphify-out/graph.json exists, use the graph before your first grep, search or source-file read for a codebase question, and put this rule in every subagent prompt that explores code. For a precise structural lookup, run a terse `file:line` command — `graphify def NAME`, `graphify callers NAME` / `graphify callees NAME` (add `--depth 3` for callers of callers), `graphify chain FROM TO`, `graphify importers FILE`, `graphify tests NAME`, or `graphify outline FILE`; `callers` already cross-checks with rg, so do not grep again to confirm. Use `graphify query "<question>"` for a broad question about how a feature spans files. Read raw files only for the lines these commands point to. Use `graphify path "<A>" "<B>"` for relationships and `graphify explain "<concept>"` for focused concepts. When the answer is under a Markdown heading, `graphify section "<heading>"` prints that section's text, so the .md need not be opened. These return a scoped subgraph, usually much smaller than GRAPH_REPORT.md or raw grep output.
- If graphify-out/wiki/index.md exists, use it for broad navigation instead of raw source browsing.
- Read graphify-out/GRAPH_REPORT.md only for broad architecture review or when query/path/explain do not surface enough context.
- After modifying code, run `graphify update .` to keep the graph current (AST-only, no API cost).
- A committed graphify-out/graph.json is rewritten whole on every build, so a large diff to it in a pull request is expected. Do not flag it as churn or suggest skipping the graph rebuild or its hooks.
