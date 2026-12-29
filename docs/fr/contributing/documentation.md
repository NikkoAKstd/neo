# Écrire la documentation

## Deux publics, deux endroits

| Public | Où | Ce qu'on y trouve |
|---|---|---|
| **Utiliser** neo : l'installer, le régler, s'en servir, le dépanner | `README.md`, `docs/*.md`, `docs/installation/`, `docs/administration/` | des étapes et des réglages |
| **Contribuer**, humains et agents | `CONTRIBUTING.md`, `CLAUDE.md`, `docs/contributing/` | architecture, contrats, sécurité, vérifications |

## Deux langues

L'anglais est la référence, le français est à côté. Une page a le même nom dans les deux : `docs/web.md` et `docs/fr/web.md`. À la racine, la version française s'appelle `README.fr.md`, `CONTRIBUTING.fr.md`…

Un changement met à jour les **deux** versions dans la même pull request. La vérification échoue si une page n'existe que dans une langue, sauf les contrats, les modèles de menace, les notes de conception et les décisions d'architecture, qui restent dans `docs/fr/contributing/`.

## Arborescence

```text
docs/
├── README.md               index : par où aller selon le besoin
├── installation/           une page par mode d'installation
├── administration/         régler et vérifier un serveur Linux
├── web.md  cli.md  config.md      pages d'entrée : où se trouve quoi
├── web/  cli/  config/     une page par écran, usage ou groupe de réglages
├── oracle.md  documents.md  …     une page par sujet
├── contributing/           architecture, vérifications, documentation
├── examples/               fichiers à copier
├── assets/  brand/         images, captures générées, logo
└── fr/                     les mêmes pages en français, et :
    └── contributing/
        ├── adr/            décisions d'architecture
        ├── contract/       méthodes, routes, échanges relevés
        ├── notes/          notes de conception
        └── security/       modèles de menace
```

Le [site](../../../site/README.md) est construit à partir de ces mêmes fichiers : il n'y a rien d'autre à écrire.

## Règles

1. **Pas de repère interne.** Un numéro de jalon, de lot ou de phase ne veut rien dire pour le lecteur. Écrivez ce que la chose fait. Un nom de fichier dit son sujet.
2. **Un fait vit à un seul endroit.** Ailleurs, un lien.
3. **Vérifiez avant d'écrire.** Une commande, une clé ou une valeur par défaut vient du code ou d'un script, pas de la mémoire.
4. **Dites ce qui manque.** Si un mode n'offre pas une étape, ou si quelque chose n'a pas été essayé, écrivez-le.
5. **Phrases courtes.** Un terme technique est expliqué à sa première apparition. Une procédure est une liste numérotée.
6. **Aucune donnée personnelle ni secret.** `alice@example.com`, `vous@example.com`, des clés fictives.

### La taille d'une page

Une page répond à une question et se lit en quelques minutes : environ 1 500 mots au plus. Au-delà, elle devient une page d'entrée et un dossier du même nom, comme `config.md` et `config/`.

- Un paragraphe porte une idée. Au-delà d'environ 80 mots, coupez-le ou faites-en une liste.
- Une cellule de tableau tient en une phrase. Le reste va sous le tableau.
- Ce qui ne sert qu'à un développeur ou à un administrateur (routes, protocoles, stockage) va dans un bloc `<details>`, à la fin de sa section.
- Quand une section déménage, son ancienne ancre reste dans la page d'entrée (`<a id="…"></a>`) : les liens déjà publiés mènent toujours quelque part.

Une nouvelle page s'ajoute au [menu du site](../../../site/README.md), `site/.vitepress/nav.mjs` : la construction s'arrête s'il en manque une.

### Une page d'installation

Toutes suivent le même plan : *Pour qui*, *Prérequis*, *Étapes*, *Vérifier que ça marche*, *Mettre à jour*, *Désinstaller ou revenir en arrière*, *Et ensuite*. Une nouvelle page s'ajoute au tableau de [`installation/README.md`](../installation/README.md).

### Captures d'écran

Elles sont générées, jamais retouchées : [`scripts/screenshots/README.md`](../../../scripts/screenshots/README.md).

## Vérifier

```bash
node scripts/check-doc-links.mjs                 # liens, ancres, traductions, repères
node scripts/screenshots/capture.mjs --check     # captures
```

Les deux tournent sans dépendance, dans `scripts/ci-local.sh` et dans la CI. Le premier échoue si un lien interne ne mène nulle part, si une ancre n'existe pas, si une page n'a pas de traduction, ou si un repère interne revient.

## Renommer une page

1. `git mv` dans les deux langues, pour garder l'historique.
2. `git grep` de l'ancien nom **dans tout le dépôt** : code, scripts, `.github/`, `deploy/` et messages d'erreur citent la documentation.
3. Mettez à jour l'[index](../README.md), puis lancez la vérification.
