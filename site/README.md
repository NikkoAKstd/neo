# Le site de documentation

[VitePress](https://vitepress.dev) fait de [`docs/`](../docs/README.md) un site, en anglais (`/`) et en français (`/fr/`). Il n'y a aucun texte de documentation ici : tout vient de `docs/`.

```bash
cd site && npm ci
npm run dev        # http://localhost:5173/neo/, mis à jour à chaque enregistrement
npm run build      # site/.vitepress/dist
npm run preview    # sert ce qui vient d'être construit
```

## Ajouter une page

1. Écrire `docs/<page>.md` et sa version française `docs/fr/<page>.md`.
2. Ajouter sa ligne, avec ses deux titres, dans `.vitepress/nav.mjs`. Sans elle, la construction s'arrête en nommant la page.

Les liens restent ceux de GitHub (`[texte](autre-page.md#ancre)`) : le site les convertit, et renvoie vers GitHub ceux qui sortent de `docs/`.

## Où est quoi

| Fichier | Ce qu'il fait |
|---|---|
| `.vitepress/config.mts` | adresse, langues, recherche, conversion des liens, schémas Mermaid |
| `.vitepress/nav.mjs` | le menu, dans les deux langues |
| `.vitepress/theme/copy.ts` | les textes et les écrans de l'accueil, dans les deux langues |
| `.vitepress/theme/Landing.vue` | l'accueil ; `Approval.vue` est la démonstration, `Tour.vue` les écrans, `Rain.vue` la pluie |
| `.vitepress/theme/style.css` | les couleurs et la typographie, reprises de l'interface de neo |

Les écrans viennent de `docs/assets/screenshots/` : ils se régénèrent avec [`scripts/screenshots/`](../scripts/screenshots/README.md).

## Publication

`.github/workflows/site.yml` publie le site sur GitHub Pages à chaque merge sur `main` qui touche `docs/` ou `site/`. À faire une seule fois : **Settings › Pages › Source : GitHub Actions**. Pour une autre adresse que `/neo/`, construire avec `SITE_BASE=/`.
