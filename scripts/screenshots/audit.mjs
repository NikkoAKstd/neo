// Audit de l'interface sur le serveur de démonstration (mêmes données que les captures, rien d'externe) :
//   node audit.mjs                 toutes les pages, en 390 px (téléphone) et en 1280 px (bureau)
//   node audit.mjs --only /artifacts/,/settings/   quelques pages
//   node audit.mjs --mode mobile                   un seul format (mobile ou bureau)
//   node audit.mjs --json out.json                 le rapport complet
//   node audit.mjs --sizes 360x740,768x1024,1920x1080   d'autres écrans (moins de 700 px de large : un téléphone)
//   node audit.mjs --theme light                   le thème clair
//   node audit.mjs --shots dossier                 une image de chaque écran, pour les regarder
//   node audit.mjs --menus                         ouvre aussi chaque menu, liste et explication des pages
// Six contrôles par page :
//   1. débordement horizontal (téléphone) : la page défile de côté, ou un contrôle sort de l'écran ;
//   2. cibles tactiles : au doigt, moins de 44 px de haut ou 36 px de large (zone de toucher élargie comprise) ;
//      à la souris, moins de 24 × 24 px (WCAG 2.2, 2.5.8) ;
//   … et, sur téléphone, tout texte de moins de 13 px ;
//   3. axe-core (WCAG 2.1 A/AA) : noms manquants, contrastes, rôles… ;
//   4. espacement : un bloc encadré (bordure, fond, cellule de tableau) dont le contenu touche le bord ;
//   5. densité : un texte d'interface de plus de 80 signes affiché d'office (l'explication va derrière un bouton « i »,
//      composant `Info` ; le contenu des personnes et de l'agent n'est pas concerné, la page Aide non plus) ;
//   6. mise en page (audit-layout.mjs) : superpositions, textes coupés, alignements, menus et fenêtres hors de l'écran.
// Sort avec un code ≠ 0 s'il reste une violation (utilisable en CI).

import { createRequire } from "node:module";
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { codeStack, startStack } from "./capture.mjs";
import { layout } from "./audit-layout.mjs";
import { connect } from "./client.mjs";
import { seed, seedCode } from "./seed.mjs";
import { fakeArtifacts } from "./artifacts-demo.mjs";
import { fakeMcp, fakeBalances, fakeGitSkills, fakeKanbanExtras } from "./shots.mjs";

const require = createRequire(import.meta.url);
const args = process.argv.slice(2);
const opt = (n) => (args.includes(`--${n}`) ? args[args.indexOf(`--${n}`) + 1] : undefined);
const PAGES = ["/", "/today/", "/projects/", "/rooms/", "/artifacts/", "/kanban/", "/cron/", "/oracle/", "/share/", "/offline/", "/memory/", "/files/", "/workspaces/", "/agents/", "/cli/", "/aide/", "/settings/"];
const pages = opt("only") ? opt("only").split(",") : PAGES;
const LOGIN = "demo@example.com";

/** Exécuté dans la page : ce qui dépasse de l'écran, et les cibles trop petites. */
function probe({ mobile }) {
  const vw = document.documentElement.clientWidth;
  const sel = (el) => {
    const id = el.id ? `#${el.id}` : "";
    const cls = typeof el.className === "string" && el.className.trim() ? "." + el.className.trim().split(/\s+/).slice(0, 2).join(".") : "";
    const label = (el.getAttribute("aria-label") || el.textContent || "").trim().replace(/\s+/g, " ").slice(0, 40);
    return `${el.tagName.toLowerCase()}${id}${cls}${label ? ` « ${label} »` : ""}`;
  };
  const visible = (el) => {
    const r = el.getBoundingClientRect();
    const cs = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && cs.visibility !== "hidden" && cs.display !== "none" && !el.closest("[hidden],[inert],[aria-hidden='true']");
  };
  // Un parent qui DÉFILE en X contient ses enfants (on les atteint en faisant défiler). Un parent qui ROGNE
  // (`overflow: hidden`) les perd : un bouton coupé par la marge de l'écran est inatteignable, il est signalé.
  const clipped = (el) => {
    for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
      const ox = getComputedStyle(p).overflowX;
      if (ox === "auto" || ox === "scroll") return true;
    }
    return false;
  };
  const out = { pageScrollsSideways: document.documentElement.scrollWidth > vw + 1, scrollWidth: document.documentElement.scrollWidth, vw, offscreen: [], small: [] };
  if (out.pageScrollsSideways) {
    const wide = [...document.querySelectorAll("body *")].filter((e) => visible(e) && !clipped(e) && e.getBoundingClientRect().right > vw + 1).slice(0, 3).map((e) => `${sel(e)} →${Math.round(e.getBoundingClientRect().right)}`);
    out.wide = wide;
  }
  const interactive = document.querySelectorAll("button, a[href], input:not([type=hidden]), select, textarea, [role=button], [role=tab], [role=menuitem], summary");
  for (const el of interactive) {
    if (!visible(el)) continue;
    const r = el.getBoundingClientRect();
    if (mobile && !clipped(el) && (r.right > vw + 1 || r.left < -1)) out.offscreen.push(`${sel(el)} (x ${Math.round(r.left)}→${Math.round(r.right)})`);
    // Une case ou un bouton radio natif est agrandi par son libellé cliquable.
    // Un champ dans son <label> se cible par le libellé ; un lien au fil d'un texte est exempté (WCAG 2.5.8).
    const [minW, minH] = mobile ? [36, 44] : [24, 24];
    const labelled = el.matches("input,select,textarea") && el.closest("label") && el.closest("label").getBoundingClientRect().height >= minH - 0.5;
    const inline = el.matches("a") && getComputedStyle(el).display === "inline";
    // Un `::after` en position absolue agrandit la zone de toucher sans changer le dessin.
    const after = getComputedStyle(el, "::after");
    const grow = (a, b) => (after.content !== "none" && after.position === "absolute" ? Math.max(0, -parseFloat(after[a]) || 0) + Math.max(0, -parseFloat(after[b]) || 0) : 0);
    const [w, h] = [r.width + grow("left", "right"), r.height + grow("top", "bottom")];
    if (!labelled && !inline && (w < minW - 0.5 || h < minH - 0.5)) out.small.push(`${sel(el)} ${Math.round(r.width)}×${Math.round(r.height)} [${(el.parentElement?.textContent || "").trim().slice(0, 40)}]`);
  }
  // La page entière ne défile jamais : chaque écran défile chez lui, sinon la barre du bas bouge avec le contenu.
  if (document.querySelector(".shell")) { const d = document.scrollingElement; const over = Math.max(d.scrollHeight, document.body.scrollHeight) - innerHeight; if (over > 1) out.pageOver = over; }
  out.tiny = [];
  if (mobile) {
    const texts = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let n = texts.nextNode(); n; n = texts.nextNode()) {
      const el = n.parentElement;
      if (!n.textContent.trim() || !el || el.closest("script,style,noscript") || !visible(el)) continue;
      const size = parseFloat(getComputedStyle(el).fontSize);
      if (size < 12.95) out.tiny.push(`${sel(el)} ${size} px`);
    }
  }
  // 4. Espacement : un bloc encadré (bordure, fond, ligne de tableau) dont le contenu touche le bord.
  out.cramped = [];
  const alpha = (c) => { const m = c.match(/rgba?\(([^)]+)\)/); if (!m) return 0; const p = m[1].split(/[ ,\/]+/).filter(Boolean); return p.length > 3 ? parseFloat(p[3]) : 1; };
  const contentBox = (el, textOnly) => {
    let l = Infinity, t = Infinity, r = -Infinity, b = -Infinity, n = 0;
    const add = (q) => { if (q.width < 1 || q.height < 1) return; l = Math.min(l, q.left); t = Math.min(t, q.top); r = Math.max(r, q.right); b = Math.max(b, q.bottom); n++; };
    for (const c of el.childNodes) {
      if (c.nodeType === 3 && c.textContent.trim()) { const rg = document.createRange(); rg.selectNodeContents(c); for (const q of rg.getClientRects()) add(q); }
      else if (c.nodeType === 1 && !textOnly) { const cs = getComputedStyle(c); if (cs.position === "absolute" || cs.position === "fixed" || cs.display === "none" || cs.visibility === "hidden") continue; add(c.getBoundingClientRect()); }
    }
    return n ? { l, t, r, b } : null;
  };
  for (const el of document.querySelectorAll("body *")) {
    if (el.matches("input,select,textarea,img,svg,svg *,canvas,iframe,progress,option,tr,tbody,thead,table,.sr-only,[class*=skeleton],.sk") || !visible(el)) continue;
    const cs = getComputedStyle(el);
    const bw = (k) => (parseFloat(cs[`border${k}Width`]) > 0 && alpha(cs[`border${k}Color`]) > 0.05 ? parseFloat(cs[`border${k}Width`]) : 0);
    const cell = el.matches("td,th");
    const boxed = cell ? bw("Bottom") > 0 || bw("Top") > 0 : bw("Top") + bw("Bottom") + bw("Left") + bw("Right") > 0 || alpha(cs.backgroundColor) > 0.05;
    // Un tableau posé dans un panneau s'aligne sur son titre : ses cellules du bord n'ont pas de retrait.
    if (cell && el.closest(".tbl-wrap") && (el.matches(":first-child") || el.matches(":last-child"))) continue;
    if (!boxed || cs.overflowX === "auto" || cs.overflowX === "scroll") continue;
    const r = el.getBoundingClientRect();
    if (r.height < 16 || r.width < 24) continue;
    const c = contentBox(el, !cell);
    if (!c) continue;
    if (!cell && (r.height < 24 || cs.display.startsWith("inline") || el.matches("kbd,code,.badge,.tag,.cfg-tag,.session-where,button,a,label,summary,li,.seg *"))) continue;
    // Pastilles, boutons et champs sont compacts par nature (leur contenu est centré) : seuil bas. Cellules, cartes, listes : plus exigeant.
    const roomy = cell;
    const minY = roomy ? 5 : 1.5, minX = roomy && r.width >= 80 && !el.matches("button,a,.tag,.seg *") ? 4 : 2;
    const sides = [];
    if (c.t - r.top - bw("Top") < minY) sides.push(`haut ${Math.round(c.t - r.top - bw("Top"))}px`);
    if (r.bottom - c.b - bw("Bottom") < minY) sides.push(`bas ${Math.round(r.bottom - c.b - bw("Bottom"))}px`);
    if (c.l - r.left - bw("Left") < minX && !el.matches("button,a,.tag")) sides.push(`gauche ${Math.round(c.l - r.left - bw("Left"))}px`);
    if (r.right - c.r - bw("Right") < minX && !el.matches("button,a,.tag")) sides.push(`droite ${Math.round(r.right - c.r - bw("Right"))}px`);
    if (sides.length) out.cramped.push(`${sel(el)} : contenu collé (${sides.join(", ")})`);
  }
  // Densité : ce que l'interface dit d'elle-même tient en une phrase courte ; le reste s'ouvre à la demande.
  out.wordy = [];
  if (!location.pathname.startsWith("/aide")) {
    const content = ".clamp,.msg,.md,.doc,pre,code,textarea,select,[role=tooltip],.info-pop,.sr-only,[data-content]";
    for (const el of document.querySelectorAll("main p, main span, main div, main small, main label, main li, main td, .dlg p, .dlg span, .dlg small, .dlg div, .dlg label")) {
      if (!visible(el) || !el.checkVisibility({ contentVisibilityAuto: true }) || el.closest(content)) continue;
      const own = [...el.childNodes].filter((n) => n.nodeType === 3).map((n) => n.textContent).join("").trim();
      if (own.length < 20) continue;
      const all = [...el.childNodes].filter((n) => n.nodeType === 3 || (n.nodeType === 1 && getComputedStyle(n).display.startsWith("inline") && !n.matches("button,.info"))).map((n) => n.textContent).join("").replace(/\s+/g, " ").trim();
      if (all.length > 80) out.wordy.push(`${el.tagName.toLowerCase()}${typeof el.className === "string" && el.className ? "." + el.className.trim().split(/\s+/).join(".") : ""} (${all.length} signes) « ${all.slice(0, 90)}… »`);
    }
  }
  // 5. Collé au voisin : un bouton, champ ou groupe de contrôles à moins de 4 px du bloc encadré qui le suit (ou le précède).
  // 6. Cadre étiré : un groupe de boutons encadré qui s'étend bien au-delà de son contenu (inline-flex rendu en bloc par un parent flex/grid).
  out.stuck = [];
  out.stretched = [];
  const boxedEl = (el) => { const cs = getComputedStyle(el); return alpha(cs.backgroundColor) > 0.05 || ["Top", "Bottom", "Left", "Right"].some((k) => parseFloat(cs[`border${k}Width`]) > 0 && alpha(cs[`border${k}Color`]) > 0.05); };
  for (const el of document.querySelectorAll("button, .btn, select, input:not([type=checkbox]):not([type=radio]), .seg, summary")) {
    if (!visible(el) || el.closest(".seg") && !el.matches(".seg")) continue;
    const r = el.getBoundingClientRect();
    for (const nb of [el.nextElementSibling, el.parentElement?.nextElementSibling]) {
      if (!nb || !visible(nb) || nb.matches("script,style,[hidden]")) continue;
      const q = nb.getBoundingClientRect();
      const overlapX = Math.min(r.right, q.right) - Math.max(r.left, q.left);
      const gap = q.top - r.bottom;
      if (overlapX > 8 && gap > -1 && gap < 4 && q.height > 8 && (boxedEl(nb) || [...nb.children].some((c) => visible(c) && boxedEl(c) && c.getBoundingClientRect().top - r.bottom < 4)) && boxedEl(el) && !(nb.matches("button,.btn,select,input") && Math.abs(q.left - r.left) < 1 && gap < 1.5 && false)) {
        out.stuck.push(`${sel(el)} touche ${sel(nb)} (${Math.round(gap)}px)`);
        break;
      }
    }
  }
  for (const el of document.querySelectorAll(".seg")) {
    if (!visible(el) || !boxedEl(el)) continue;
    const kids = [...el.children].filter(visible);
    if (kids.length < 2 || !kids.every((k) => k.matches("button,a,[role=tab]"))) continue;
    const r = el.getBoundingClientRect();
    const right = Math.max(...kids.map((k) => k.getBoundingClientRect().right));
    const cs = getComputedStyle(el);
    if (r.right - right - parseFloat(cs.paddingRight) - parseFloat(cs.borderRightWidth) > 80) out.stretched.push(`${sel(el)} : ${Math.round(r.width)} px pour ${Math.round(right - r.left)} px de contenu`);
  }
  return out;
}

/** Des écrans qui n'existent qu'après une action : on y passe aussi, avec les mêmes contrôles. */
const SETTINGS_TABS = ["Modèles", "Agents", "Compétences", "MCP", "Plugins", "Configuration", "Système", "Organisation", "Apparence", "Analytique"];
const STATES = [
  { id: "usage sur 90 jours", path: "/today/", steps: async (page) => { await page.waitForSelector(".bars"); const panel = page.locator(".today-panel", { has: page.locator(".bars") }).first(); await panel.getByRole("button", { name: "90 j" }).or(panel.getByRole("radio", { name: "90 j" })).or(panel.getByRole("tab", { name: "90 j" })).first().click(); await page.waitForSelector(".bars.dense"); await panel.scrollIntoViewIfNeeded(); } },
  { id: "artefact ouvert", path: "/artifacts/?id=art_5f1c2a9e0b7d4c31", steps: async (page) => page.waitForSelector(".art-toolbar") },
  { id: "artefact : menu d'actions", path: "/artifacts/?id=art_9a03be4471c2d8e5", steps: async (page) => { await page.getByRole("button", { name: "Actions de l'artefact" }).click(); await page.waitForSelector("[role=menu]"); } },
  { id: "artefacts : sélection", path: "/artifacts/", steps: async (page) => { await page.getByRole("button", { name: "Sélectionner" }).click(); await page.getByLabel("Tout sélectionner").check(); } },
  { id: "artefacts : déplacer", path: "/artifacts/", steps: async (page) => { await page.getByRole("button", { name: "Sélectionner" }).click(); await page.getByLabel("Tout sélectionner").check(); await page.getByRole("button", { name: /Déplacer/ }).click(); await page.waitForSelector(".dlg"); } },
  { id: "tiroir des conversations", path: "/", mobileOnly: true, steps: async (page) => { await page.getByRole("button", { name: /conversations|menu/i }).first().click().catch(() => undefined); } },
  { id: "Kanban : outils du tableau", path: "/kanban/", steps: async (page) => { await page.getByRole("button", { name: "Outils", exact: true }).click(); await page.waitForSelector("text=Orchestration"); await page.getByText("Descriptions des agents").click(); } },
  { id: "Kanban : outils du tableau, données riches", path: "/kanban/", before: fakeKanbanExtras, steps: async (page) => { await page.getByRole("button", { name: "Outils", exact: true }).click(); await page.waitForSelector("text=Bloquée depuis 3 jours"); await page.getByText("Descriptions des agents").click(); await page.waitForTimeout(500); } },
  { id: "Kanban : fiche d'une tâche, journal, pièces jointes, estimation", path: "/kanban/", before: fakeKanbanExtras, steps: async (page) => { await page.waitForSelector("text=Relire la PR sur le verrou"); await page.getByText("Relire la PR sur le verrou").first().click(); await page.waitForSelector("text=Estimer"); await page.getByRole("button", { name: "Estimer" }).click(); await page.waitForSelector("text=Trois fichiers"); const j = page.getByRole("button", { name: /journal/i }); if (await j.count()) await j.first().click(); await page.waitForSelector("text=cahier-des-charges"); } },
  { id: "Kanban : fiche d'une tâche et ses outils", path: "/kanban/", steps: async (page) => { await page.waitForSelector("text=Relire la PR sur le verrou"); await page.getByText("Relire la PR sur le verrou").first().click(); await page.waitForSelector("text=Estimer"); await page.getByRole("button", { name: "Estimer" }).click().catch(() => undefined); } },
  { id: "Fichiers : panneau Git", path: "/files/", before: fakeGitSkills, steps: async (page) => { await page.waitForSelector(".git-head"); await page.getByText(/Depuis la branche de base/).click(); await page.waitForSelector("text=docs/recherche.md"); } },
  { id: "Fichiers : Git, non commité, diff ouvert, worktrees", path: "/files/", before: fakeGitSkills, steps: async (page) => { await page.waitForSelector(".git-head"); await page.getByRole("button", { name: /Dossiers de travail liés/ }).click().catch(() => page.getByText(/Dossiers de travail liés/).click()); await page.getByText("src/lib.rs").first().click(); await page.waitForTimeout(500); } },
  { id: "Skills : diff ouvert et analyse", path: "/settings/", before: fakeGitSkills, steps: async (page) => { await page.getByRole("tab", { name: "Skills" }).click(); await page.waitForSelector("text=Voir le diff"); await page.getByText("Voir le diff").first().click(); await page.getByPlaceholder(/Rechercher un skill/).fill("pdf"); await page.getByRole("button", { name: "Chercher", exact: true }).click(); await page.waitForSelector("text=csv-clean"); await page.waitForTimeout(400); const b = page.getByRole("button", { name: /Analyser/ }); if (await b.count()) { await b.first().click(); await page.waitForTimeout(800); } } },
  { id: "Skills : propositions, mises à jour, analyse", path: "/settings/", before: fakeGitSkills, steps: async (page) => { await page.getByRole("tab", { name: "Skills" }).click(); await page.waitForSelector("text=Ajouter une étape de lecture des tests"); await page.getByRole("button", { name: /Chercher des mises à jour/ }).click(); await page.waitForSelector("text=pdf-tools"); } },
  { id: "Usage : budgets des providers", path: "/settings/", before: fakeBalances, steps: async (page) => { await page.getByRole("tab", { name: "Usage" }).click(); await page.waitForSelector("text=limite de cette clé"); } },
  { id: "MCP : client OAuth du serveur (déplié)", path: "/settings/", before: (pg) => fakeMcp(true)({ context: pg }), steps: async (page) => { await page.getByRole("tab", { name: "MCP" }).click(); const row = page.locator(".rows li", { hasText: "notion" }).first(); await row.getByText("Client OAuth (optionnel)").click(); await row.getByRole("button", { name: "Remplir pour Gmail" }).click(); await row.getByRole("tab", { name: "Sans navigateur (client_credentials)" }).click(); } },
  { id: "MCP : adresse de retour OAuth absente", path: "/settings/", before: (pg) => fakeMcp(true, Infinity, null)({ context: pg }), steps: async (page) => { await page.getByRole("tab", { name: "MCP" }).click(); await page.waitForSelector(".oauth-settings"); await page.locator(".rows li", { hasText: "notion" }).first().getByRole("button", { name: "Autoriser" }).click(); await page.waitForSelector("text=Renseignez d'abord l"); } },
  { id: "palette Ctrl K", path: "/artifacts/", steps: async (page) => { await page.keyboard.press("Control+k"); await page.waitForSelector("[role=dialog] input, .pal input"); } },
];

/** Le mode Code a son serveur à lui (un faux GitHub, un vrai démon d'outils). */
const CODE_STATES = [
  { id: "accueil", path: "/code/", steps: async (page) => page.waitForSelector(".code-picks") },
  { id: "une explication ouverte", path: "/code/", steps: async (page) => { await page.waitForSelector(".code-picks"); await page.locator(".code-intro .info-btn").click(); await page.waitForSelector(".info-pop"); } },
  { id: "une session", path: "/code/", steps: async (page) => { await page.getByText("Limite des essais de connexion").first().click(); await page.waitForSelector("button.code-stat"); } },
  { id: "une session GitLab", path: "/code/", steps: async (page) => { await page.getByText("Connexion des livreurs").first().click(); await page.waitForSelector(".code-watch"); } },
  { id: "relire une PR", path: "/code/", steps: async (page) => { await page.getByText("Relire une PR").click(); await page.getByLabel("Adresse de la PR, ou dépôt").fill("boutique"); await page.waitForTimeout(700); } },
  { id: "relire une PR : laquelle", path: "/code/", steps: async (page) => { await page.getByText("Relire une PR").click(); await page.getByRole("dialog").getByText("atelier/boutique").first().click(); await page.getByRole("dialog").getByText("#15").waitFor(); } },
  { id: "une relecture", path: "/code/", steps: async (page) => { await page.getByText("Applique le code promo").first().click(); await page.getByRole("button", { name: /Voir 2 commentaires/ }).click(); await page.waitForSelector(".review-note"); } },
  { id: "issues confiées", path: "/code/", steps: async (page) => { await page.getByText("Confier des issues à Neo").click(); await page.waitForSelector(".issue-list li"); } },
  { id: "issues : un dépôt de plus", path: "/code/", steps: async (page) => { await page.getByText("Confier des issues à Neo").click(); await page.getByRole("button", { name: "Ajouter un dépôt" }).click(); await page.waitForTimeout(500); } },
  { id: "nouvel environnement", path: "/code/", steps: async (page) => { await page.waitForSelector(".code-picks"); await page.getByRole("button", { name: /^Environnement/ }).click(); await page.getByRole("button", { name: /Nouvel environnement/ }).click(); await page.waitForSelector(".code-dlg"); } },
];

async function main() {
  const { chromium } = await import("playwright");
  const axeSrc = await readFile(require.resolve("axe-core/axe.min.js"), "utf8");
  const wantCode = !opt("only") || opt("only").includes("/code/");
  // Les deux serveurs démarrent et se remplissent en même temps.
  // Chaque lancement a son dossier : deux audits (téléphone et ordinateur) peuvent tourner côte à côte.
  const dir = await mkdtemp(path.join(os.tmpdir(), "neo-a-"));
  await chmod(dir, 0o755); // le démon d'outils tourne sous un autre utilisateur
  const [stack, code] = await Promise.all([startStack({ home: path.join(dir, "neo-demo") }), wantCode ? codeStack({ dir }) : null]);
  const report = [];
  try {
    const client = await connect(stack.origin, LOGIN);
    const data = await seed(client, stack);
    client.close();
    if (code) {
      const c = await connect(code.origin, LOGIN);
      await seedCode(c);
      c.close();
    }
    const browser = await chromium.launch({ args: ["--no-sandbox"], executablePath: process.env.CHROMIUM_PATH || undefined });
    const sizes = (opt("sizes") ?? (opt("mode") === "mobile" ? "390x844" : opt("mode") ? "1280x800" : "390x844,1280x800")).split(",").map((x) => x.split("x").map(Number));
    const shots = opt("shots");
    if (shots) await mkdir(shots, { recursive: true });
    for (const [width, height] of sizes) {
      const mobile = width < 700;
      const mode = `${width}`;
      // Quatre pages à la fois : chacune est indépendante, et le rapport garde l'ordre des tâches.
      const jobs = [];
      const context = await browser.newContext({
        viewport: { width, height },
        isMobile: mobile,
        hasTouch: mobile,
        locale: "fr-FR",
        extraHTTPHeaders: { "Tailscale-User-Login": LOGIN },
      });
      await context.addInitScript((t) => localStorage.setItem("neo.theme", t), opt("theme") ?? "dark");
      // Le tableau de bord avec tous ses widgets (le défaut n'en montre que quelques-uns).
      await context.addInitScript(() => localStorage.setItem("neo.today.layout", JSON.stringify({ v: 1, widgets: ["now", "plan", "upcoming", "tasks", "metrics", "spend", "recent", "server", "feed"].map((t, i) => ({ id: `w${i + 1}`, type: t, size: 1, config: {} })) })));
      await fakeArtifacts()({ context });
      // --css "<règles>" : injecte du CSS pour vérifier que le contrôle attrape bien un défaut connu.
      if (opt("css")) await context.addInitScript((css) => document.addEventListener("DOMContentLoaded", () => { const st = document.createElement("style"); st.textContent = css; document.head.append(st); }), opt("css"));
      const record = async (page, id) => {
        if (shots) await page.screenshot({ path: path.join(shots, `${mode} ${id.replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-|-$/g, "") || "accueil"}.png`), animations: "disabled" });
        const found = { ...(await page.evaluate(probe, { mobile })), ...(await page.evaluate(layout)) };
        await page.evaluate(axeSrc);
        const axe = await page.evaluate(() => axe.run({ include: [["body"]], exclude: [["[role=menu]"], [".pal-back"], [".info-pop"]] }, { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "best-practice"] }, resultTypes: ["violations"] }));
        return { page: id, mode, ...found, axe: axe.violations.map((v) => ({ id: v.id, impact: v.impact, help: v.help, count: v.nodes.length, first: v.nodes[0]?.target?.join(" "), html: v.nodes[0]?.html?.slice(0, 400), why: v.nodes[0]?.failureSummary?.slice(0, 300) })) };
      };
      const open = async (path, before, origin = stack.origin) => {
        const page = await context.newPage();
        await before?.(page);
        await page.goto(`${origin}${path}`, { waitUntil: "load" });
        await page.waitForSelector("main, .page, .chat-layout, .app", { timeout: 20_000 }).catch(() => undefined);
        await page.waitForTimeout(1200);
        return page;
      };
      for (const path of pages.filter((x) => x !== "/code/")) jobs.push(async () => record(await open(path), path));
      // Tout ce qui s'ouvre d'un clic : menus, listes, explications. La mise en page seulement, dans la même page.
      if (args.includes("--menus")) {
        const targets = pages.map((path) => ({ path, origin: path === "/code/" ? code?.origin : stack.origin })).filter((t) => t.origin);
        const talk = data.sessions?.[0]?.stored;
        if (!opt("only") && talk) targets.push({ path: `/?id=${talk}`, origin: stack.origin });
        for (const t of targets) {
          jobs.push(async () => {
            const OPENERS = "[aria-haspopup]:visible, [aria-expanded=false]:visible, .info-btn:visible, summary:visible";
            let page = await open(t.path, undefined, t.origin);
            const n = Math.min(await page.locator(OPENERS).count(), 40);
            const found = { page: `${t.path} › menus`, mode, pageScrollsSideways: false, offscreen: [], small: [], axe: [], covered: [], overlap: [], cut: [], misaligned: [], outside: [], floating: [] };
            for (let i = 0; i < n; i++) {
              const el = page.locator(OPENERS).nth(i);
              const name = ((await el.getAttribute("aria-label", { timeout: 1000 }).catch(() => "")) || (await el.innerText({ timeout: 1000 }).catch(() => "")) || "").trim().replace(/\s+/g, " ").slice(0, 40);
              const ok = await el.click({ timeout: 1500 }).then(() => true, () => false);
              if (ok) {
                await page.waitForTimeout(350);
                if (shots) await page.screenshot({ path: path.join(shots, `${mode} ${t.path.replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-|-$/g, "") || "accueil"} menu ${i} ${name.replace(/[^\p{L}\p{N}]+/gu, "-")}.png`), animations: "disabled" });
                const l = await page.evaluate(layout);
                for (const k of Object.keys(l)) for (const x of l[k]) if (!found[k].some((y) => y.endsWith(x))) found[k].push(`[${name || i}] ${x}`);
              }
              // Une page neuve à chaque fois : l'ouverture suivante ne dépend pas de la précédente.
              await page.close();
              if (i + 1 < n) page = await open(t.path, undefined, t.origin);
            }
            return found;
          });
          jobs.at(-1).title = `${t.path} › menus`;
        }
      }
      // Les onglets de Réglages, un par un, puis les états ci-dessus et une conversation.
      if (!opt("only")) {
        const sp = await open("/settings/");
        await sp.waitForSelector(".tabs [role=tab]", { timeout: 20_000 });
        const names = await sp.locator(".tabs [role=tab]").allInnerTexts();
        await sp.close();
        for (const name of names) {
          jobs.push(async () => {
            const page = await open("/settings/");
            await page.locator(".tabs [role=tab]", { hasText: name.trim() }).first().click();
            await page.waitForTimeout(700);
            return record(page, `/settings/ › ${name.trim()}`);
          });
        }
        const talk = { id: "conversation", path: `/?id=${data.sessions?.[0]?.stored}`, steps: async (page) => page.waitForSelector(".msg.assistant") };
        for (const st of [talk, ...STATES]) {
          if (st.mobileOnly && !mobile) continue;
          jobs.push(async () => {
            const page = await open(st.path, st.before);
            await st.steps(page);
            await page.waitForTimeout(400);
            return record(page, `${st.path} › ${st.id}`);
          });
          jobs.at(-1).title = `${st.path} › ${st.id}`;
        }
      }
      for (const st of code ? CODE_STATES : []) {
        jobs.push(async () => {
          const page = await open(st.path, undefined, code.origin);
          await st.steps(page);
          await page.waitForTimeout(400);
          return record(page, `${st.path} › ${st.id}`);
        });
        jobs.at(-1).title = `${st.path} › ${st.id}`;
      }
      const done = [];
      let next = 0;
      await Promise.all([0, 1, 2, 3].map(async () => {
        for (let i = next++; i < jobs.length; i = next++) {
          try {
            done[i] = await jobs[i]();
          } catch (e) {
            done[i] = { page: jobs[i].title ?? `tâche ${i}`, mode, pageScrollsSideways: false, offscreen: [], small: [], axe: [{ id: "scénario", impact: "?", help: `le scénario a échoué : ${String(e.message).split("\n")[0]}`, count: 1, first: "" }] };
          }
        }
      }));
      report.push(...done);
      await context.close();
    }
    await browser.close();
  } finally {
    await Promise.all([stack.stop(), code?.stop()]);
    await rm(dir, { recursive: true, force: true });
  }
  let bad = 0;
  for (const r of report) {
    const lines = [];
    if (r.pageScrollsSideways) lines.push(`  ↔ la page défile de côté (${r.scrollWidth} px pour ${r.vw})${r.wide?.length ? " : " + r.wide.join(" ; ") : ""}`);
    if (r.pageOver) lines.push(`  ↕ la page entière défile de ${r.pageOver} px : un écran ne défile pas chez lui`);
    for (const o of r.offscreen.slice(0, 6)) lines.push(`  ⇥ hors écran : ${o}`);
    for (const o of r.small.slice(0, 6)) lines.push(`  ▫ cible trop petite : ${o}`);
    if (r.small.length > 6) lines.push(`  ▫ … et ${r.small.length - 6} autres cibles`);
    for (const o of (r.tiny ?? []).slice(0, 6)) lines.push(`  ᴬ texte < 13 px : ${o}`);
    if ((r.tiny ?? []).length > 6) lines.push(`  ᴬ … et ${r.tiny.length - 6} autres textes`);
    for (const o of (r.stuck ?? []).slice(0, 6)) lines.push(`  ⇅ collé au voisin : ${o}`);
    for (const o of (r.stretched ?? []).slice(0, 6)) lines.push(`  ⇔ cadre étiré : ${o}`);
    for (const o of (r.cramped ?? []).slice(0, 6)) lines.push(`  ⬚ espacement : ${o}`);
    if ((r.cramped ?? []).length > 6) lines.push(`  ⬚ … et ${r.cramped.length - 6} autres`);
    for (const o of (r.wordy ?? []).slice(0, 12)) lines.push(`  ¶ trop de texte : ${o}`);
    if ((r.wordy ?? []).length > 12) lines.push(`  ¶ … et ${r.wordy.length - 12} autres textes`);
    for (const [k, what] of [["covered", "recouvert"], ["overlap", "chevauchement"], ["cut", "coupé"], ["misaligned", "désaligné"], ["outside", "hors cadre"], ["floating", "hors écran"]]) {
      for (const o of (r[k] ?? []).slice(0, 8)) lines.push(`  ◫ ${what} : ${o}`);
      if ((r[k] ?? []).length > 8) lines.push(`  ◫ … et ${r[k].length - 8} autres (${what})`);
    }
    for (const v of r.axe) lines.push(`  ♿ ${v.impact ?? "?"} ${v.id} ×${v.count} : ${v.help} — ${v.first}`);
    bad += lines.length;
    console.log(`${lines.length ? "✗" : "✓"} ${r.mode.padEnd(6)} ${r.page}`);
    for (const l of lines) console.log(l);
  }
  if (opt("json")) await writeFile(opt("json"), JSON.stringify(report, null, 2));
  console.log(bad ? `\n${bad} point(s) à corriger.` : "\nAucun point à corriger.");
  process.exit(bad ? 1 : 0);
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
