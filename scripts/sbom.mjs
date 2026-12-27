#!/usr/bin/env node
// La nomenclature (SBOM, CycloneDX 1.6) d'une archive de neo : les crates de ses binaires, les paquets npm de l'interface
// web et rtk, chacun avec sa version, sa licence et sa somme. Sans dépendance ; ne lit que les fichiers de verrouillage et
// `cargo metadata`, donc la même entrée donne le même fichier, octet pour octet.
//
// Usage : node scripts/sbom.mjs --target x86_64-unknown-linux-gnu|…-apple-darwin|vscode --name NOM [--out FICHIER]
//   --name  ce que décrit la nomenclature, ex. neo-v1.2.3-x86_64-linux.tar.gz
//
// Les crates sont celles que cargo retient pour la cible et les paquets livrés ; celles qui ne servent qu'à compiler
// portent `scope: excluded`. Les fonctionnalités (features) sont celles de tout l'espace de travail : la liste peut
// contenir une crate de trop, jamais une de moins.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (p) => readFileSync(join(ROOT, p), "utf8");
const run = (cmd, args) => execFileSync(cmd, args, { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28 });
const byRef = (a, b) => (a["bom-ref"] < b["bom-ref"] ? -1 : a["bom-ref"] > b["bom-ref"] ? 1 : 0);

const LINUX = ["neo-server", "neo-tools", "neo-cli"];
const MACOS = ["neo-server", "neo-cli"];

/** Les sommes de Cargo.lock, `nom@version` → sha256. */
export function lockSums(text) {
  const sums = new Map();
  for (const block of text.split("[[package]]").slice(1)) {
    const get = (k) => new RegExp(`^${k} = "([^"]*)"$`, "m").exec(block)?.[1];
    if (get("checksum")) sums.set(`${get("name")}@${get("version")}`, get("checksum"));
  }
  return sums;
}

const licences = (text) => (text ? [{ expression: text.replace(/\s*\/\s*/g, " OR ") }] : undefined);

/** Les crates atteintes depuis `roots`. `meta` : la sortie de `cargo metadata`. */
export function crates(meta, sums, roots) {
  const packages = new Map(meta.packages.map((p) => [p.id, p]));
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const start = roots.map((name) => {
    const p = meta.packages.find((p) => p.name === name && p.source === null);
    if (!p) throw new Error(`crate absente de l'espace de travail : ${name}`);
    return p.id;
  });
  // Deux passes : ce qui est lié dans les binaires, puis ce qui ne sert qu'à les construire.
  const walk = (from, kinds) => {
    const seen = new Set(from);
    const todo = [...from];
    while (todo.length) {
      const p = packages.get(todo.pop());
      // Une macro s'exécute à la compilation : ni elle ni ses dépendances ne sont dans le binaire.
      for (const d of nodes.get(p.id).deps) {
        if (seen.has(d.pkg) || !d.dep_kinds.some((k) => kinds.includes(k.kind))) continue;
        const macro = packages.get(d.pkg).targets.some((t) => t.kind.includes("proc-macro"));
        if (macro && !kinds.includes("build")) continue;
        seen.add(d.pkg);
        todo.push(d.pkg);
      }
    }
    return seen;
  };
  const linked = walk(start, [null]);
  const all = walk([...linked], [null, "build"]);
  const ref = (p) => `pkg:cargo/${p.name}@${p.version}`;
  const components = [...all].map((id) => {
    const p = packages.get(id);
    const sum = sums.get(`${p.name}@${p.version}`);
    return {
      type: "library",
      "bom-ref": ref(p),
      name: p.name,
      version: p.version,
      scope: linked.has(id) ? "required" : "excluded",
      ...(sum && { hashes: [{ alg: "SHA-256", content: sum }] }),
      ...(licences(p.license) && { licenses: licences(p.license) }),
      purl: ref(p),
    };
  });
  const dependencies = [...all].map((id) => ({
    ref: ref(packages.get(id)),
    dependsOn: [...new Set(nodes.get(id).deps.filter((d) => all.has(d.pkg)).map((d) => ref(packages.get(d.pkg))))].sort(),
  }));
  return { components, dependencies, roots: start.map((id) => ref(packages.get(id))) };
}

/** Les paquets npm livrés (pas ceux de développement) d'un package-lock.json, version 2 ou 3. */
export function npmPackages(lock) {
  const found = new Map();
  for (const [path, p] of Object.entries(lock.packages)) {
    if (!path || p.dev || p.link) continue;
    const name = p.name ?? path.slice(path.lastIndexOf("node_modules/") + "node_modules/".length);
    const purl = `pkg:npm/${name.replace("@", "%40")}@${p.version}`;
    const [alg, digest] = (p.integrity ?? "").split("-");
    found.set(purl, {
      type: "library",
      "bom-ref": purl,
      name,
      version: p.version,
      scope: p.optional || p.devOptional ? "optional" : "required",
      ...(alg === "sha512" && { hashes: [{ alg: "SHA-512", content: Buffer.from(digest, "base64").toString("hex") }] }),
      ...(typeof p.license === "string" && { licenses: licences(p.license) }),
      purl,
    });
  }
  return [...found.values()];
}

function rtk(arch) {
  const text = read("deploy/rtk/fetch.sh");
  const version = /^VERSION=(\S+)$/m.exec(text)?.[1];
  const sum = new RegExp(`linux-${arch}\\) triple=\\S+ sum=([0-9a-f]{64})`).exec(text)?.[1];
  if (!version || !sum) throw new Error("version ou somme de rtk introuvable dans deploy/rtk/fetch.sh");
  const purl = `pkg:github/rtk-ai/rtk@v${version}`;
  // La somme est celle de l'archive téléchargée.
  return { type: "application", "bom-ref": purl, name: "rtk", version, scope: "required", hashes: [{ alg: "SHA-256", content: sum }], licenses: licences("Apache-2.0"), purl };
}

export function sbom(target, name) {
  const root = { type: "application", "bom-ref": "neo", name: "neo", description: name, licenses: undefined };
  const components = [];
  const dependencies = [];
  const direct = [];
  if (target === "vscode") {
    const pkg = JSON.parse(read("editors/vscode/package.json"));
    Object.assign(root, { name: pkg.name, version: pkg.version });
    const npm = npmPackages(JSON.parse(read("editors/vscode/package-lock.json")));
    components.push(...npm);
    direct.push(...npm.map((c) => c["bom-ref"]));
  } else {
    const meta = JSON.parse(run("cargo", ["metadata", "--format-version", "1", "--locked", "--filter-platform", target]));
    const c = crates(meta, lockSums(read("Cargo.lock")), target.includes("linux") ? LINUX : MACOS);
    root.version = meta.packages.find((p) => p.name === "neo-server").version;
    components.push(...c.components);
    dependencies.push(...c.dependencies);
    direct.push(...c.roots);
    const web = npmPackages(JSON.parse(read("web/package-lock.json")));
    components.push({ type: "application", "bom-ref": "neo-web", name: "neo-web", version: root.version, scope: "required" }, ...web);
    dependencies.push({ ref: "neo-web", dependsOn: web.map((c) => c["bom-ref"]).sort() });
    direct.push("neo-web");
    if (target.includes("linux")) {
      const r = rtk(target.split("-")[0]);
      components.push(r);
      direct.push(r["bom-ref"]);
    }
  }
  delete root.licenses;
  const commit = run("git", ["log", "-1", "--format=%H %cI"]).trim().split(" ");
  const body = {
    bomFormat: "CycloneDX",
    specVersion: "1.6",
    version: 1,
    metadata: {
      // La date du commit : deux constructions du même commit donnent le même fichier.
      timestamp: new Date(commit[1]).toISOString(),
      tools: { components: [{ type: "application", name: "neo scripts/sbom.mjs" }] },
      component: root,
      properties: [
        { name: "neo:commit", value: commit[0] },
        { name: "neo:target", value: target },
      ],
    },
    components: components.sort(byRef),
    dependencies: [{ ref: "neo", dependsOn: direct.sort() }, ...dependencies.sort((a, b) => (a.ref < b.ref ? -1 : 1))],
  };
  const h = createHash("sha256").update(JSON.stringify(body)).digest("hex");
  const uuid = `${h.slice(0, 8)}-${h.slice(8, 12)}-5${h.slice(13, 16)}-a${h.slice(17, 20)}-${h.slice(20, 32)}`;
  return { $schema: "http://cyclonedx.org/schema/bom-1.6.schema.json", ...body, serialNumber: `urn:uuid:${uuid}` };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const arg = (n) => {
    const i = process.argv.indexOf(n);
    return i < 0 ? undefined : process.argv[i + 1];
  };
  const [target, name, out] = [arg("--target"), arg("--name"), arg("--out")];
  if (!target || !name) {
    console.error("usage : node scripts/sbom.mjs --target CIBLE --name NOM [--out FICHIER]");
    process.exit(2);
  }
  const bom = sbom(target, name);
  const text = `${JSON.stringify(bom, null, 1)}\n`;
  if (out) {
    writeFileSync(out, text);
    console.log(`${out} : ${bom.components.length} composants`);
  } else process.stdout.write(text);
}
