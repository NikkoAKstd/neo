#!/usr/bin/env node
// Les paquets npm livrés respectent-ils les règles de scripts/npm-policy.json ? Licence permise, aucune faille connue de
// gravité haute ou critique, exceptions justifiées et datées. Une exception périmée ou devenue inutile fait échouer.
//
// Usage : node scripts/check-npm.mjs [--offline]   (--offline : les licences seulement)
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { npmPackages } from "./sbom.mjs";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const PROJECTS = ["web", "editors/vscode"];

const covers = (pattern, name) => (pattern.endsWith("*") ? name.startsWith(pattern.slice(0, -1)) : pattern === name);

/** `A OR B` : un choix permis suffit ; `A AND B` : tous. Rend les licences non permises (vide : tout va bien). */
export function refused(expression, allowed) {
  const choices = expression.replace(/[()]/g, " ").split(/\s+OR\s+/).map((c) => c.trim().split(/\s+AND\s+/).filter((l) => !allowed.includes(l)));
  return choices.some((c) => c.length === 0) ? [] : [...new Set(choices.flat())];
}

/** Les problèmes de `packages` au regard de `policy`, à la date `today` (AAAA-MM-JJ). */
export function problems(policy, packages, advisories, today) {
  const out = [];
  const used = new Set();
  const exception = (list, match) => {
    const e = list.find(match);
    if (e) used.add(e);
    return e;
  };
  for (const e of [...policy.licenseExceptions, ...policy.advisories]) {
    const what = e.package ?? e.id;
    if (!e.reason || !/^\d{4}-\d{2}-\d{2}$/.test(e.until ?? "")) out.push(`exception ${what} : il faut « reason » et « until » (AAAA-MM-JJ)`);
    else if (e.until < today) out.push(`exception ${what} : périmée depuis le ${e.until}, à revoir`);
  }
  for (const p of packages) {
    const licence = p.licenses?.[0].expression;
    const bad = licence ? refused(licence, policy.licenses) : ["(aucune licence déclarée)"];
    for (const l of bad) {
      if (!exception(policy.licenseExceptions, (e) => e.license === l && covers(e.package, p.name))) out.push(`${p.name}@${p.version} : licence non permise : ${l}`);
    }
  }
  for (const a of advisories ?? []) {
    if (!exception(policy.advisories, (e) => e.id === a.id)) out.push(`${a.package} : ${a.id} (${a.severity}) : ${a.title}`);
  }
  const checked = advisories ? [...policy.licenseExceptions, ...policy.advisories] : policy.licenseExceptions;
  for (const e of checked) if (!used.has(e)) out.push(`exception ${e.package ?? e.id} : ne sert plus, à retirer`);
  return out;
}

/** Les failles hautes et critiques d'un rapport `npm audit --json`. */
export function advisoriesOf(report) {
  const found = new Map();
  for (const v of Object.values(report.vulnerabilities ?? {})) {
    for (const x of v.via) {
      if (typeof x === "string" || !["high", "critical"].includes(x.severity)) continue;
      const id = /GHSA-[0-9a-z-]+/.exec(x.url ?? "")?.[0] ?? String(x.source);
      found.set(id, { id, package: x.name, severity: x.severity, title: x.title });
    }
  }
  return [...found.values()];
}

function audit(dir) {
  const r = spawnSync("npm", ["audit", "--json", "--omit=dev", "--package-lock-only"], { cwd: join(ROOT, dir), encoding: "utf8", maxBuffer: 1 << 27 });
  const report = JSON.parse(r.stdout || "{}");
  // npm rend aussi un code non nul quand il trouve quelque chose : seule l'absence de rapport est une panne.
  if (!report.metadata) throw new Error(`npm audit (${dir}) n'a rien rendu : ${JSON.stringify(report.error ?? r.stderr).slice(0, 300)}`);
  return advisoriesOf(report);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const policy = JSON.parse(readFileSync(join(ROOT, "scripts/npm-policy.json"), "utf8"));
  const packages = PROJECTS.flatMap((d) => npmPackages(JSON.parse(readFileSync(join(ROOT, d, "package-lock.json"), "utf8"))));
  const advisories = process.argv.includes("--offline") ? null : PROJECTS.flatMap(audit);
  const bad = problems(policy, packages, advisories, new Date().toISOString().slice(0, 10));
  for (const b of bad) console.error(`check-npm : ${b}`);
  if (bad.length) process.exit(1);
  console.log(`check-npm : ${packages.length} paquets livrés, ${policy.licenseExceptions.length + policy.advisories.length} exceptions${advisories ? "" : " (licences seulement)"} : tout est permis.`);
}
