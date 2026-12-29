// De vrais dépôts git, tous avec les mêmes fichiers, servis par `git http-backend` (fourni avec git) : la moitié commune du
// faux GitHub et du faux GitLab.

import { execFileSync, spawn } from "node:child_process";
import { mkdir, rm, writeFile } from "node:fs/promises";
import path from "node:path";

const FILES = {
  "README.md": "# Boutique\n\nCatalogue, panier et paiement.\n",
  "package.json": '{\n  "name": "boutique",\n  "scripts": { "test": "node --test" }\n}\n',
  "src/panier.js": "export function total(lignes) {\n  return lignes.reduce((s, l) => s + l.prix * l.quantite, 0);\n}\n",
  "src/connexion.js": "import { verifier } from \"./comptes.js\";\n\nexport async function connexion(req) {\n  const { email, code } = req.body;\n  return verifier(email, code);\n}\n",
  "src/comptes.js": "export async function verifier(email, code) {\n  return Boolean(email && code);\n}\n",
};

export const git = (cwd, ...args) =>
  execFileSync("git", ["-c", "user.name=Camille", "-c", "user.email=camille@exemple.fr", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false", ...args], { cwd, stdio: ["ignore", "pipe", "ignore"] }).toString();

/** Crée les dépôts `{ path, branches }` dans `dir`, leurs fichiers traduits par `to` ; rend ce qui répond à une requête `….git/…`. */
export async function serveRepos(dir, repos, to = (x) => x) {
  await rm(dir, { recursive: true, force: true });
  for (const r of repos) {
    const work = path.join(dir, "travail", r.path);
    const bare = path.join(dir, `${r.path}.git`);
    for (const [name, text] of Object.entries(FILES).map(to)) {
      await mkdir(path.dirname(path.join(work, name)), { recursive: true });
      await writeFile(path.join(work, name), text);
    }
    git(work, "init", "-q");
    git(work, "add", "-A");
    git(work, "commit", "-q", "-m", "Premier envoi");
    for (const b of r.branches.slice(1)) git(work, "branch", b);
    await mkdir(path.dirname(bare), { recursive: true });
    git(dir, "clone", "-q", "--bare", work, bare);
    git(bare, "config", "http.receivepack", "true");
  }
  const exec = git(dir, "--exec-path").trim();
  return function backend(req, res, url, body) {
    const child = spawn(`${exec}/git-http-backend`, [], {
      env: {
        PATH: process.env.PATH, GIT_PROJECT_ROOT: dir, GIT_HTTP_EXPORT_ALL: "1", PATH_INFO: url.pathname, QUERY_STRING: url.search.slice(1),
        REQUEST_METHOD: req.method, CONTENT_TYPE: req.headers["content-type"] ?? "", CONTENT_LENGTH: String(body.length),
        HTTP_CONTENT_ENCODING: req.headers["content-encoding"] ?? "", GIT_PROTOCOL: req.headers["git-protocol"] ?? "", REMOTE_USER: "camille",
      },
      stdio: ["pipe", "pipe", "ignore"],
    });
    const out = [];
    child.stdout.on("data", (d) => out.push(d));
    child.on("close", () => {
      const all = Buffer.concat(out);
      const cut = all.indexOf("\r\n\r\n");
      let status = 200;
      for (const l of all.subarray(0, cut).toString().split("\r\n")) {
        const at = l.indexOf(":");
        if (/^status$/i.test(l.slice(0, at))) status = Number.parseInt(l.slice(at + 1).trim(), 10);
        else res.setHeader(l.slice(0, at), l.slice(at + 1).trim());
      }
      res.writeHead(status).end(all.subarray(cut + 4));
    });
    // git ferme son entrée sans la lire quand la requête n'a pas de corps.
    child.stdin.on("error", () => {});
    child.stdin.end(body);
  };
}
