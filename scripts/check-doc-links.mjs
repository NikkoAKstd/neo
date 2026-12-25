#!/usr/bin/env node
// Vérifie la documentation, sans dépendance ni réseau :
//   1. liens internes des fichiers Markdown : le fichier existe, et l'ancre aussi (règle de GitHub) ;
//   2. chemins `docs/….md` cités par le reste du dépôt (code, scripts, services) : le fichier et l'ancre existent ;
//   3. pas de repère interne (jalon, lot, phase numérotés) dans la documentation ;
//   4. chaque page existe en anglais (docs/) et en français (docs/fr/).
//
// Usage : node scripts/check-doc-links.mjs
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, statSync } from "node:fs";
import { dirname, join, posix } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
// Copies tierces, données de test, migrations (figées par leur somme de contrôle) ou généré : ni liens ni vocabulaire à surveiller.
const SKIP = [/^\.claude\//, /^graphify-out\//, /^crates\/[^/]+\/tests\/data\//, /^crates\/store\/migrations\//, /^scripts\/screenshots\/seed\.mjs$/];
// Les fichiers suivis et les nouveaux, pas encore ajoutés à git ; un fichier supprimé du disque est ignoré.
const files = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 26 })
  .split("\0")
  .filter((f) => f && !SKIP.some((re) => re.test(f)) && existsSync(join(ROOT, f)) && statSync(join(ROOT, f)).isFile());

const read = (f) => readFileSync(join(ROOT, f), "utf8");
const problems = [];
const report = (file, line, text) => problems.push(`${file}:${line}: ${text}`);

/** Les lignes d'un Markdown, `null` à l'intérieur d'un bloc de code (la numérotation est gardée). */
function proseLines(text) {
  let fence = null;
  return text.split("\n").map((l) => {
    const m = l.match(/^\s*(?:>\s*)*(`{3,}|~{3,})/);
    if (fence) {
      if (m && m[1][0] === fence[0] && m[1].length >= fence.length) fence = null;
      return null;
    }
    if (m) {
      fence = m[1];
      return null;
    }
    return l;
  });
}

/** L'ancre que GitHub donne à un titre. */
function slug(title) {
  return title
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/`[^`]*`|<[^>]+>/g, (s) => (s.startsWith("`") ? s : "")) // une balise disparaît, sauf dans du code
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{M}\p{N}\p{Pc}\- ]/gu, "")
    .replace(/ /g, "-");
}

const anchorCache = new Map();
function anchors(file) {
  if (anchorCache.has(file)) return anchorCache.get(file);
  const found = new Set();
  const seen = new Map();
  for (const l of proseLines(read(file))) {
    if (l === null) continue;
    for (const m of l.matchAll(/<[^>]*\b(?:id|name)="([^"]+)"/g)) found.add(m[1]);
    const h = l.match(/^ {0,3}#{1,6}\s+(.*?)\s*#*\s*$/);
    if (!h) continue;
    const s = slug(h[1]);
    const n = seen.get(s) ?? 0;
    seen.set(s, n + 1);
    found.add(n ? `${s}-${n}` : s);
  }
  anchorCache.set(file, found);
  return found;
}

function checkTarget(file, line, target, hash) {
  if (target.startsWith("../") || !existsSync(join(ROOT, target))) return report(file, line, `lien mort : ${target}`);
  if (hash && target.endsWith(".md") && !anchors(target).has(hash)) report(file, line, `ancre absente : ${target}#${hash}`);
}

const decode = (s) => {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
};

// --- 1. Liens des fichiers Markdown ---
let links = 0;
const markdown = files.filter((f) => f.endsWith(".md"));
for (const file of markdown) {
  proseLines(read(file)).forEach((raw, i) => {
    if (raw === null) return;
    const l = raw.replace(/<!--.*?-->/g, "").replace(/(`+)(?!`).*?[^`]\1(?!`)/g, (c) => "x".repeat(c.length));
    const targets = [
      ...l.matchAll(/\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)/g),
      ...l.matchAll(/\b(?:src|href|srcset)="([^"]+)"/g),
      ...l.matchAll(/^\s*\[[^\]]+\]:\s+(\S+)/g),
    ].map((m) => m[1]);
    for (const t of targets) {
      if (/^[a-z][a-z0-9+.-]*:/i.test(t) || t.startsWith("//")) continue;
      links += 1;
      const [path, hash = ""] = t.split("#");
      const target = path === "" ? file : posix.normalize(posix.join(posix.dirname(file), decode(path)));
      checkTarget(file, i + 1, target, decode(hash));
    }
  });
}

// --- 2. Chemins de documentation cités ailleurs (et en texte dans le Markdown) ---
// Noms de fichiers inventés par des tests et des captures : ce ne sont pas des pages.
const FIXTURES = new Set(["a", "guide", "notes", "readme", "recherche", "runbook"].map((n) => `docs/${n}.md`));
let mentions = 0;
for (const file of files) {
  if (/\.(png|gif|jpe?g|ico|icns|woff2?|zip|gz|lock|db|wasm|pdf|svg)$/.test(file)) continue;
  read(file).split("\n").forEach((l, i) => {
    for (const m of l.matchAll(/(?<![\w./-])(?:\.\.?\/)*(docs\/[\w./-]+\.md)(?:#([\p{L}\p{N}_-]+))?/gu)) {
      if (FIXTURES.has(m[1])) continue;
      mentions += 1;
      checkTarget(file, i + 1, m[1], m[2] ?? "");
    }
  });
}

// --- 3. Repères internes ---
const MARKERS = [
  /(?<!puce |Apple )\bM[0-9]{1,2}\b/,
  /\bP[0-9]{1,2}\b(?!%)/,
  /\bA[1-9](?:[SW]\.[0-9]|\.[0-9]|-syst|-web)/,
  /\bBS\.[0-9]|\bB-(?:MCP|Sécurité)/,
  /\b[Ll]ots? (?:[A-Z]|[0-9])/,
  /\b[Jj]alons? (?:[A-Z]|[0-9])/,
  /\b[Pp]hase [A-Z]?[0-9]/,
  /\b(?:[Rr]uling|[Rr]ègle|[Dd]écision) [A-Z][0-9]/,
];
const documentation = markdown.filter((f) => /^(?:README|CONTRIBUTING|SECURITY|DISCLAIMER|DESIGN|PRODUCT)(?:\.fr)?\.md$/.test(f) || /^(?:docs|deploy|editors|web|scripts|site)\//.test(f));
for (const file of documentation) {
  if (/(?:^|[/_-])[mM][0-9](?:[-_.]|$)/.test(file)) report(file, 1, "jalon dans le nom du fichier");
  read(file).split("\n").forEach((l, i) => {
    for (const re of MARKERS) {
      const m = l.match(re);
      if (m) report(file, i + 1, `repère interne « ${m[0]} » : dites ce que la chose fait`);
    }
  });
}

// --- 4. Une page, deux langues ---
// En français seulement, pour l'instant : contrats, modèles de menace, notes et décisions.
const FRENCH_ONLY = /^docs\/fr\/contributing\/(?:contract|security|adr|notes)\/|^docs\/fr\/contributing\/cli-checks\.md$/;
const pages = new Set(markdown.filter((f) => f.startsWith("docs/") || /^(?:README|CONTRIBUTING|SECURITY|DISCLAIMER)(?:\.fr)?\.md$/.test(f)));
for (const file of pages) {
  if (FRENCH_ONLY.test(file)) continue;
  const other = file.startsWith("docs/fr/")
    ? file.replace("docs/fr/", "docs/")
    : file.startsWith("docs/")
      ? file.replace("docs/", "docs/fr/")
      : file.endsWith(".fr.md")
        ? file.replace(".fr.md", ".md")
        : file.replace(".md", ".fr.md");
  if (!pages.has(other)) report(file, 1, `pas de traduction : ${other}`);
}

if (problems.length) {
  console.error(problems.join("\n"));
  console.error(`\n${problems.length} problème(s) dans la documentation.`);
  process.exit(1);
}
console.log(`Documentation : ${markdown.length} fichiers, ${links} liens et ${mentions} chemins cités, tous valides ; pages dans les deux langues, aucun repère interne.`);
