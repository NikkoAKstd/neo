# Vérifier une version

Chaque fichier et chaque image que neo publie est accompagné de la liste de ce qui le compose et d'une déclaration signée de l'endroit où il a été construit. Cette page dit comment les vérifier, ce qu'ils prouvent, et les règles que suivent les dépendances.

Les versions publiées avant cette page (jusqu'à la 1.18) n'ont qu'un `.sha256`.

## Vérifier ce que vous avez téléchargé

Il faut [la CLI de GitHub](https://cli.github.com), connectée (`gh auth login`), version 2.67 ou plus récente. Remplacez la version et la plateforme :

```bash
VERSION=v1.19.0 FILE=neo-$VERSION-x86_64-linux.tar.gz
gh release download "$VERSION" --repo NikkoAKstd/neo -p "$FILE*"

sha256sum -c "$FILE.sha256"                      # le téléchargement est entier
gh attestation verify "$FILE" --repo NikkoAKstd/neo \
  --signer-workflow NikkoAKstd/neo/.github/workflows/attest-files.yml
```

La seconde commande doit finir par `Verification succeeded!` et nommer le dépôt. Sur macOS : `shasum -a 256 -c`. La même commande vérifie `neo-vscode.vsix` et `get.sh`.

Une image ou le chart Helm :

```bash
gh attestation verify oci://ghcr.io/nikkoakstd/neo:1.19.0 --repo NikkoAKstd/neo \
  --signer-workflow NikkoAKstd/neo/.github/workflows/attest-image.yml
```

De même pour `ghcr.io/nikkoakstd/neo-sandbox` et `ghcr.io/nikkoakstd/charts/neo`. Une étiquette peut bouger : en production, déployez l'empreinte vérifiée (`ghcr.io/nikkoakstd/neo@sha256:…`, affichée par la commande).

**Sans accès à l'API de GitHub**, servez-vous des signatures jointes à la version :

```bash
gh attestation verify "$FILE" --repo NikkoAKstd/neo --bundle "$FILE.sigstore.jsonl" \
  --signer-workflow NikkoAKstd/neo/.github/workflows/attest-files.yml
```

Sur une machine sans aucun réseau, ajoutez `--custom-trusted-root trusted_root.jsonl`, un fichier fait ailleurs avec `gh attestation trusted-root > trusted_root.jsonl`.

Une vérification échoue : n'installez pas le fichier et [signalez-le en privé](https://github.com/NikkoAKstd/neo/security/advisories/new).

## Lire ce qui le compose

| Quoi | Où | Format |
|---|---|---|
| Archives, extension VS Code | `<fichier>.cdx.json`, à côté du fichier | CycloneDX 1.6 |
| Images | dans l'image, une par architecture | SPDX |

```bash
gh attestation verify "$FILE" --repo NikkoAKstd/neo --predicate-type https://cyclonedx.org/bom   # la liste est signée aussi
jq -r '.components[] | select(.scope == "required") | "\(.name) \(.version)"' "$FILE.cdx.json"
docker buildx imagetools inspect ghcr.io/nikkoakstd/neo:1.19.0 --format '{{json (index .SBOM "linux/amd64").SPDX}}'
```

Dans la liste d'une archive, `required` est dans les programmes, `excluded` n'a servi qu'à les construire, `optional` est un paquet npm qui n'a peut-être pas été installé. Elle pèche par excès : les crates sont résolues pour tout l'espace de travail, et l'interface web est un export statique qui ne contient qu'une partie de ses paquets npm. La liste vide de l'extension VS Code est exacte : elle n'a aucune dépendance.

## Ce que cela prouve, et ce que cela ne prouve pas

- **La somme de contrôle** prouve que le téléchargement est entier. Elle vient du même endroit que le fichier : elle ne dit rien de qui l'a fait.
- **La provenance** prouve que le fichier sort du workflow de publication de ce dépôt, et de quel commit. Le commit nommé est celui qui a été fusionné ; le tag désigne son enfant, qui ne fait qu'écrire le numéro de version.
- **Le signataire** est `attest-files.yml` ou `attest-image.yml`, sur leur propre machine. Les jobs qui compilent, et donc exécutent le code des dépendances, n'ont pas le droit de signer. Aucune clé n'est gardée nulle part : l'identité dure quelques minutes et chaque signature est inscrite dans un journal public.
- **Rien de cela ne prouve que le code est bon.** Une faille fusionnée dans le dépôt est signée comme le reste. Qui contrôle le dépôt contrôle ce qui est signé.

`neo update` et `get.sh` vérifient les sommes, pas les signatures : ils n'exigent pas la CLI de GitHub. Sur un serveur où cela compte, vérifiez l'archive vous-même et installez-la depuis le fichier (`sudo ./install.sh update`).

La signature est jointe quelques minutes après le fichier. Si elle manque plus longtemps, son job a échoué : l'exécution du workflow le dit, et ce job se relance seul.

## Règles des dépendances

Vérifiées à chaque pull request ; un échec la bloque.

| Quoi | Règle | Écrite dans |
|---|---|---|
| Crates : licences | permissives et MPL-2.0 seulement | `deny.toml` |
| Crates : failles connues, versions retirées | aucune | `deny.toml`, `cargo audit` |
| Crates : origine | crates.io seulement | `deny.toml` |
| Paquets npm livrés : licences | permissives seulement | `scripts/npm-policy.json` |
| Paquets npm livrés : failles connues | aucune haute ni critique | `scripts/npm-policy.json` |
| Versions | figées par `Cargo.lock` et `package-lock.json`, avec leurs sommes | |
| rtk, livré avec les archives Linux | version et somme figées | `deploy/rtk/fetch.sh` |

```bash
cargo deny check && cargo audit
node scripts/check-npm.mjs
```

### Demander une exception

1. Cherchez d'abord une issue : mettre à jour, remplacer, retirer, ou couper la fonctionnalité qui amène le paquet.
2. Sinon, ajoutez l'exception dans le fichier du tableau, dans une pull request à elle : le paquet ou l'avis, **pourquoi il ne concerne pas neo ou pourquoi rien de mieux n'existe**, et pour npm la date (`until`) où il faudra la revoir, un an au plus pour une faille.
3. La relecture juge la raison, pas seulement la syntaxe. Une faille atteignable dans neo n'a jamais d'exception : elle se corrige.

Une exception npm périmée, ou qui ne sert plus, fait échouer la vérification. Celles de `deny.toml` n'ont pas de date : elles se relisent à chaque version stable.

## Reproductibilité : mesurée, pas promise

Les archives sont faites pour pouvoir être refaites à l'identique : fichiers triés, dates prises du commit, aucun propriétaire, aucun nom dans l'en-tête compressé ; les listes de composants aussi. La compilation n'est pas tenue aussi strictement (chemins, machine, version de l'éditeur de liens).

neo n'affirme donc pas que ses constructions sont reproductibles. Il le mesure : une fois par mois, `reproducibility.yml` construit le même commit deux fois sur deux machines neuves et compare chaque fichier. Le dernier chiffre est dans le résumé de sa [dernière exécution](https://github.com/NikkoAKstd/neo/actions/workflows/reproducibility.yml). À la main, avec deux archives du même commit :

```bash
scripts/compare-archives.sh premiere.tar.gz seconde.tar.gz
```
