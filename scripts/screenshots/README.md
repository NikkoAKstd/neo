# Captures d'écran de la WebUI et de la CLI

Les images de `docs/assets/screenshots/` illustrent le `README.md` et les pages de `docs/`. Elles sont **générées**, pas dessinées : ce dossier contient tout ce qu'il faut pour les refaire à l'identique à chaque évolution de l'interface.

```
docs/assets/screenshots/
├── manifest.json     # une entrée par image : fichier, titre (texte alternatif), type, thème, taille
├── web/              # la WebUI (Chromium piloté par Playwright)
└── cli/              # la CLI `neo` (rejouée dans un vrai pseudo-terminal)
```

## Régénérer

```bash
NEO_BUILD_VERSION=1.18.0 cargo build -p neo-server -p neo-cli   # target/debug (ou --release) ; la dernière version stable, que la bannière affiche
(cd web && npm ci && npm run build)             # web/out : l'interface servie par le serveur
cd scripts/screenshots
npm ci                                          # xterm.js et Playwright (une fois)
npx playwright install chromium                 # une fois, si Chromium n'est pas déjà là
node capture.mjs                                # tout
node capture.mjs --only web/today               # une image, en français et en anglais
node capture.mjs --only cli                     # toutes les images de la CLI
node capture.mjs --only web/today --lang en     # sa version anglaise seulement (ou `--lang fr`)
node capture.mjs --check                        # contrôle sans rien lancer (utilisé par la CI)
```

`CHROMIUM_PATH=/chemin/vers/chromium` force un autre binaire de navigateur.

`NEO_DRAWIO_DIR=/chemin/vers/webapp` (un dossier `webapp` de draw.io, par exemple celui du paquet npm `cryptpad-diagram` déballé : `package/src/main/webapp`) est nécessaire aux captures du Studio (`web/studio-*`) : draw.io n'est pas dans le dépôt. Sans elle, ces captures sont sautées et leurs entrées du manifeste restent telles quelles.

`NEO_NPM_DIR=/chemin/vers/dossier` (un dossier contenant `mermaid-13.0.0.tgz`, `excalidraw-0.17.6.tgz`, `react-18.3.1.tgz` et `react-dom-18.3.1.tgz`, obtenus par `npm pack`) est nécessaire aux captures `web/studio-mermaid` et `web/studio-excalidraw-mobile` : la vraie CLI les installe (`neo studio install … --from`), empreintes vérifiées.

## Comment ça marche

Rien d'externe, rien de réel : tout tourne en local, dans un dossier temporaire supprimé à la fin.

| Fichier | Rôle |
|---|---|
| `audit.mjs` | contrôle d'accessibilité et de mobile sur les mêmes données : `node audit.mjs` (ou `--only /artifacts/`, `--mode mobile`, `--json rapport.json`) ; débordements horizontaux, cibles < 24 px à la souris et < 44 px de haut au doigt, textes < 13 px sur téléphone, textes d'interface de plus de 80 caractères affichés d'office (le contenu produit par l'agent ou la personne se marque `data-content`), mode Code compris, axe-core WCAG 2.1 AA ; code de sortie non nul s'il trouve quelque chose. `--sizes 360x740,768x1024` essaie d'autres écrans, `--theme light` le thème clair, `--menus` ouvre chaque menu et chaque explication, `--shots dossier` garde une image de chaque écran pour la regarder |
| `audit-layout.mjs` | ce que l'œil voit et qu'`audit.mjs` lit dans la page : superpositions, textes coupés, contrôles désalignés, contenu qui sort de sa carte, menus hors de l'écran. `node capture.mjs --layout` fait la même mesure sur les écrans des captures |
| `studio-demo.mjs` | le diagramme réel et le lien vers draw.io (`NEO_DRAWIO_DIR`), puis les archives npm de Mermaid et Excalidraw (`NEO_NPM_DIR`), des captures du Studio |
| `capture.mjs` | chef d'orchestre : démarre le faux modèle et un `neo-server` jetable (`NEO_HOME` temporaire), peuple, photographie, écrit `manifest.json` |
| `mock-llm.mjs` | faux fournisseur OpenAI-compatible : même question, même réponse (Markdown, tableau, code). Aucune clé, aucun réseau |
| `mock-github.mjs`, `mock-gitlab.mjs` | faux GitHub et faux GitLab du mode Code : ce que le serveur lit de leur API REST, en local |
| `git-http.mjs` | leurs dépôts, de vrais dépôts git servis par `git http-backend` (il faut `git`) |
| `shell-relay.mjs` | relais devant le vrai démon d'outils pour le mode Code : lance lui-même les commandes shell, sans cloisonnement, là où le démon ne peut pas (cgroups v2 non délégués, comme dans un conteneur). Démonstration seulement |
| `seed.mjs` | données fictives : profils, conversations, projets, workspace partagé, salon, tâches Kanban, tâches planifiées, mémoire |
| `shots.mjs` | **la liste des captures** : route, thème, taille, étapes de préparation |
| `client.mjs` | petit client JSON-RPC (même chemin d'authentification que la page) |
| `english.mjs` | la traduction des captures anglaises (ci-dessous) |
| `pty_run.py` | lance `neo` dans un pseudo-terminal et lui envoie des saisies scriptées (bibliothèque standard Python) |
| `render-cli.mjs` | rejoue la sortie brute du terminal dans xterm.js (couleurs, curseur, invite) et la photographie |

La capture `web/artifacts-video` fabrique sa courte vidéo (motif de test) avec `ffmpeg` (`libvpx`) : il doit être installé pour la régénérer ; `--check` n'en a pas besoin.

Les captures `web/computer*` montrent un vrai LibreOffice sur un vrai affichage virtuel : il faut `Xvfb`, `libreoffice-calc` et le démon de démonstration (`cargo build -p neo-tools --example screen_demo`). La capture `cli/computer-share` demande `Xvfb` et `xterm`. Sans eux, elles sont sautées.

L'identité Tailscale est simulée par l'en-tête `Tailscale-User-Login` (le serveur de capture n'écoute qu'en loopback).

## En français et en anglais

Chaque capture existe deux fois : `<nom>.png` pour les pages françaises, `<nom>-en.png` pour les pages anglaises. La variante anglaise n'a pas d'entrée à écrire : `shots.mjs` la déduit de la française. Exceptions : `FRENCH_ONLY` (vues que la documentation anglaise ne montre pas), `cli/doctor` et `cli/mcp-serve`. Tout ce qui la concerne est dans `english.mjs` :

- **l'interface** se traduit elle-même (langue du navigateur). `inEnglish` cherche chaque libellé des étapes dans les deux langues, à partir du dictionnaire de l'interface (`web/src/lib/i18n.en.ts`) : on écrit les étapes une fois, avec les libellés français ;
- **les données de démonstration de la WebUI** restent en français et sont traduites dans la page juste avant la photo : `TEXTS` pour un texte entier, `DEMO` pour un bout de phrase. Un texte oublié est signalé pendant la génération (« encore en français dans … ») ;
- **la CLI** ne se retouche pas après coup : ses données de départ et les réponses du faux modèle passent par la table `WORDS`.

Un mot français resté dans l'interface elle-même (un libellé sans `tr()`) se corrige dans `web/`, pas ici.

## Ajouter ou modifier une capture

1. Une entrée dans `shots.mjs` (`web/<nom>` ou `cli/<nom>`). Le fichier produit est `<nom>.png` ; une variante claire se nomme `<nom>-light`.
2. Si l'écran a besoin de données, les ajouter dans `seed.mjs` (en français, fictives, sans rien de réel), et leur traduction dans `english.mjs`.
3. `node capture.mjs --only web/<nom>`, **regarder les deux images**, puis les committer **avec** `manifest.json`.
4. Référencer `<nom>.png` dans la page française et `<nom>-en.png` dans l'anglaise (voir ci-dessous).

## Les utiliser dans un Markdown

Chemins relatifs au fichier Markdown. **Uniquement du Markdown** : `![texte alternatif](docs/assets/screenshots/web/kanban.png)`. Pas de `<picture>` / `<source>` ni de `<img>` dans un `<p align>` : beaucoup d'afficheurs (application mobile GitHub, aperçus d'éditeur, registres de paquets) les ignorent ou les rendent mal. Une variante claire se montre comme une seconde image, juste après la sombre. Seule exception : une capture de téléphone, trop haute à pleine largeur, en `<img src="…" alt="…" width="320">` seul sur sa ligne.

Le texte alternatif de chaque image est son `title` dans `manifest.json`.

`node capture.mjs --check` échoue si une image du manifeste manque, si `shots.mjs` et le manifeste divergent, si un Markdown du dépôt référence une image de `docs/assets/screenshots/` qui n'existe pas, ou si une page anglaise montre une capture en français alors que la version anglaise existe.

## Quand les mettre à jour

**À chaque changement visible de l'interface** (nouvel écran, libellé, mise en page, thème, commande de la CLI) : relancer les captures concernées dans la même pull request que le changement, relire les images, committer. Une image périmée dans le README est pire qu'aucune image.

## Ce qui n'est pas photographié

- **Cartes d'approbation et appels d'outils** : ils exigent le démon d'outils isolé (`tools.enabled`), absent de ce serveur jetable.
- **Page Fichiers** : elle liste les racines `tools.roots`, que le serveur n'offre que si le démon d'outils est là.
- Les dates et les durées relatives (« à l'instant », « demain 04:00 ») sont celles du jour de la capture ; les horodatages réels changent donc d'une génération à l'autre.

## Dépannage

- **Image vide ou ancienne interface** : `web/out` est périmé, relancer `npm run build` dans `web/`, puis la capture.
- **« binaire introuvable »** : construire `neo-server` et `neo-cli` (`cargo build -p neo-server -p neo-cli`), ou passer `--release` si ce sont les binaires de `target/release` qu'il faut.
- **Chromium introuvable** : `npx playwright install chromium`, ou `CHROMIUM_PATH=/chemin/vers/chromium`.
