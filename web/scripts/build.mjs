#!/usr/bin/env node
// `npm run build` : l'export statique, pré-rendu en français (out/) ET en anglais (out/_en/).
//
// Le pré-rendu fige le texte des pages dans leur HTML. Une seule langue pré-rendue obligeait React à tout refaire
// à l'ouverture dans l'autre langue (éclair de français). Ici, la page est construite deux fois avec le même
// identifiant de build : les scripts (`_next/`) sont identiques, seuls le HTML et les données de navigation
// (`*.txt`) diffèrent. neo-server sert `_en/<chemin>` quand la langue du visiteur est l'anglais (cookie
// `neo.locale`, sinon `Accept-Language`).
//
//   node scripts/build.mjs           les deux langues
//   node scripts/build.mjs --fr-only le français seul (plus rapide ; l'anglais se refait alors au chargement)

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const web = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const out = path.join(web, "out");
const outEn = path.join(web, "out-en");
const next = path.join(web, "node_modules", "next", "dist", "bin", "next");
const frOnly = process.argv.includes("--fr-only");

// Un identifiant commun aux deux builds, tiré du contenu des sources (deux builds identiques -> même id).
function buildId() {
  const h = createHash("sha256");
  const walk = (d) => {
    for (const f of fs.readdirSync(d).sort()) {
      const p = path.join(d, f);
      if (fs.statSync(p).isDirectory()) walk(p);
      else h.update(p.slice(web.length)).update(fs.readFileSync(p));
    }
  };
  for (const d of ["src", "public"]) walk(path.join(web, d));
  for (const f of ["package-lock.json", "next.config.mjs"]) h.update(fs.readFileSync(path.join(web, f)));
  return h.digest("hex").slice(0, 20);
}

function build(env) {
  execFileSync(process.execPath, [next, "build"], { cwd: web, stdio: "inherit", env: { ...process.env, ...env } });
}

const id = buildId();
fs.rmSync(outEn, { recursive: true, force: true });
build({ NEO_BUILD_ID: id, NEO_BUILD_LOCALE: "fr" });
if (frOnly) process.exit(0);
build({ NEO_BUILD_ID: id, NEO_BUILD_LOCALE: "en", NEO_DIST_DIR: "out-en" });

// Les scripts doivent être les mêmes : sinon la page anglaise chargerait des modules que out/ n'a pas.
let differ = 0;
fs.rmSync(path.join(out, "_en"), { recursive: true, force: true });
(function merge(rel) {
  const src = path.join(outEn, rel);
  for (const f of fs.readdirSync(src)) {
    const r = path.join(rel, f);
    const p = path.join(outEn, r);
    if (fs.statSync(p).isDirectory()) {
      merge(r);
      continue;
    }
    if (r.startsWith(`_next${path.sep}`)) {
      const twin = path.join(out, r);
      if (!fs.existsSync(twin)) {
        fs.mkdirSync(path.dirname(twin), { recursive: true });
        fs.copyFileSync(p, twin);
        differ++;
      } else if (!fs.readFileSync(twin).equals(fs.readFileSync(p))) {
        differ++;
      }
      continue;
    }
    if (!/\.(html|txt)$/.test(f)) continue;
    const dest = path.join(out, "_en", r);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.copyFileSync(p, dest);
  }
})("");
fs.rmSync(outEn, { recursive: true, force: true });
if (differ > 0) console.warn(`build: ${differ} script(s) differ between the French and English builds (added to out/_next)`);
console.log("build: out/ (français) and out/_en/ (English) are ready");
