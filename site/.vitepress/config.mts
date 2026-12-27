// Le site de la documentation : les pages de docs/, telles quelles. Rien n'est recopié ici.
import { copyFileSync } from "node:fs";
import { dirname, join, posix } from "node:path";
import { fileURLToPath } from "node:url";
import type { Plugin } from "vite";
import type { MarkdownRenderer } from "vitepress";
import { defineConfig } from "vitepress";

import { en, fr } from "./nav.mjs";

const REPO = "https://github.com/NikkoAKstd/neo";
const ROOT = join(dirname(fileURLToPath(import.meta.url)), "../..");
/** `/neo/` sur GitHub Pages ; `SITE_BASE=/` pour un domaine à soi. */
const base = process.env.SITE_BASE ?? "/neo/";
const DESCRIPTION = "neo is an AI agent you host yourself. It reads files, runs commands and works on your repositories, and asks before every risky action.";

/** L'adresse d'une page à partir de son chemin sous docs/ : `installation/README.md` devient `/installation/`. */
const route = (page: string) => `/${page.replace(/(^|\/)README\.md$/, "$1").replace(/\.md$/, "")}`;

/** L'ancre que GitHub donne à un titre, pour que les mêmes liens marchent des deux côtés (voir check-doc-links.mjs). */
const slugify = (title: string) =>
  title
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{M}\p{N}\p{Pc}\- ]/gu, "")
    .replace(/ /g, "-");

/** Les liens relatifs entre fichiers deviennent des adresses du site, ou de GitHub quand ils sortent de docs/. */
function repoLinks(md: MarkdownRenderer) {
  md.core.ruler.push("repo_links", (state) => {
    const from = posix.join("docs", posix.dirname(state.env.relativePath ?? ""));
    for (const block of state.tokens)
      for (const token of block.children ?? []) {
        if (token.type !== "link_open") continue;
        const href = token.attrGet("href") ?? "";
        if (!href || /^(?:[a-z][a-z0-9+.-]*:|\/\/|#|\/)/i.test(href)) continue;
        const [path, hash] = href.split("#");
        const target = posix.normalize(posix.join(from, decodeURIComponent(path)));
        const anchor = hash ? `#${hash}` : "";
        const page = target.replace(/\/$/, "/README.md");
        if (page.startsWith("docs/") && page.endsWith(".md")) token.attrSet("href", route(page.slice(5)) + anchor);
        else token.attrSet("href", `${REPO}/${/\.[a-z]+$|LICENSE$/i.test(target) ? "blob" : "tree"}/main/${target}${anchor}`);
      }
  });
}

/** Un bloc ```mermaid devient un schéma, dessiné dans la page (theme/Mermaid.vue). */
function mermaid(md: MarkdownRenderer) {
  const fence = md.renderer.rules.fence!;
  md.renderer.rules.fence = (tokens, i, options, env, self) =>
    tokens[i].info.trim() === "mermaid" ? `<Mermaid code="${encodeURIComponent(tokens[i].content)}" />\n` : fence(tokens, i, options, env, self);
}

/** Le HTML écrit dans les pages. Une balise inconnue (`<nom>` écrit hors d'un bloc de code) est du texte : Vue y verrait un composant. */
function plainTags(md: MarkdownRenderer) {
  const known = /^<!--|^<\/?(?:a|b|br|code|details|div|em|i|img|kbd|p|picture|source|span|strong|sub|summary|sup|table|tbody|td|th|thead|tr)\b/i;
  for (const rule of ["html_inline", "html_block"] as const) {
    const render = md.renderer.rules[rule]!;
    md.renderer.rules[rule] = (tokens, i, ...rest) => {
      const html = tokens[i].content;
      // Sans `<`, ce n'est pas une balise : c'est le caractère invisible que VitePress met dans l'ancre des titres.
      if (html.trim().startsWith("<") && !known.test(html.trim())) return md.utils.escapeHtml(html);
      // `src="assets/…"` : Vite prendrait un chemin sans `./` pour un paquet.
      tokens[i].content = html.replace(/\b(src|srcset)="(?!\.|\/|[a-z]+:)/g, '$1="./');
      return render(tokens, i, ...rest);
    };
  }
}

/** Les pages vivent hors de site/ : elles chercheraient Vue à côté d'elles. */
const vueFromHere: Plugin = {
  name: "vue-from-site",
  enforce: "pre",
  resolveId(id, importer, options) {
    if (/^vue(?:\/|$)/.test(id) && importer?.startsWith(join(ROOT, "docs"))) return this.resolve(id, join(ROOT, "site/package.json"), { ...options, skipSelf: true });
  },
};

export default defineConfig({
  srcDir: "../docs",
  base,
  title: "neo",
  description: DESCRIPTION,
  cleanUrls: true,
  appearance: "dark",
  rewrites: (id) => id.replace(/(^|\/)README\.md$/, "$1index.md"),
  ignoreDeadLinks: [/^https?:\/\/localhost/],
  sitemap: { hostname: `https://nikkoakstd.github.io${base}` },
  head: [
    ["link", { rel: "icon", href: `${base}icon.svg`, type: "image/svg+xml" }],
    ["link", { rel: "apple-touch-icon", href: `${base}apple-touch-icon.png` }],
    ["meta", { name: "theme-color", content: "#0c110e" }],
    ["meta", { property: "og:title", content: "neo" }],
    ["meta", { property: "og:description", content: DESCRIPTION }],
    ["meta", { property: "og:image", content: `https://nikkoakstd.github.io${base}banner.png` }],
  ],
  markdown: {
    theme: { light: "github-light", dark: "vitesse-dark" },
    anchor: { slugify },
    config: (md) => {
      repoLinks(md);
      mermaid(md);
      plainTags(md);
    },
  },
  vite: { plugins: [vueFromHere], server: { fs: { allow: [ROOT] } }, build: { chunkSizeWarningLimit: 2000 } },
  // L'index de la documentation (docs/README.md) sert de tableau de bord sur GitHub ; ici, theme/Landing.vue le remplace.
  transformPageData(page) {
    if (page.relativePath === "index.md" || page.relativePath === "fr/index.md") {
      page.frontmatter.layout = "landing";
      page.frontmatter.sidebar = false;
      page.title = page.relativePath === "index.md" ? "An AI agent you host yourself" : "Un agent IA que vous hébergez";
    }
  },
  buildEnd({ outDir }) {
    for (const f of ["icon.svg", "apple-touch-icon.png"]) copyFileSync(join(ROOT, "web/public", f), join(outDir, f));
    copyFileSync(join(ROOT, "docs/brand/banner.png"), join(outDir, "banner.png"));
  },
  themeConfig: {
    search: {
      provider: "local",
      options: {
        locales: {
          fr: {
            translations: {
              button: { buttonText: "Rechercher", buttonAriaLabel: "Rechercher" },
              modal: {
                displayDetails: "Afficher le détail",
                resetButtonTitle: "Effacer",
                backButtonTitle: "Fermer",
                noResultsText: "Aucun résultat pour",
                footer: { selectText: "ouvrir", navigateText: "parcourir", closeText: "fermer" },
              },
            },
          },
        },
      },
    },
    socialLinks: [{ icon: "github", link: REPO }],
    externalLinkIcon: true,
  },
  locales: {
    root: {
      label: "English",
      lang: "en",
      themeConfig: { ...en, editLink: { pattern: `${REPO}/edit/main/docs/:path`, text: "Edit this page" }, outline: { level: [2, 3], label: "On this page" } },
    },
    fr: {
      label: "Français",
      lang: "fr",
      description: "neo est un agent IA que vous hébergez vous-même. Il lit des fichiers, lance des commandes, travaille sur vos dépôts, et demande avant chaque action risquée.",
      themeConfig: {
        ...fr,
        editLink: { pattern: `${REPO}/edit/main/docs/:path`, text: "Modifier cette page" },
        outline: { level: [2, 3], label: "Sur cette page" },
        docFooter: { prev: "Page précédente", next: "Page suivante" },
        returnToTopLabel: "Haut de page",
        sidebarMenuLabel: "Menu",
        darkModeSwitchLabel: "Thème",
        lightModeSwitchTitle: "Passer au thème clair",
        darkModeSwitchTitle: "Passer au thème sombre",
        langMenuLabel: "Changer de langue",
        skipToContentLabel: "Aller au contenu",
      },
    },
  },
});
