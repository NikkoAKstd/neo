// Faux GitHub pour les captures du mode Code : l'API REST dont le serveur se sert, et de vrais dépôts git servis par
// `git http-backend` (fourni avec git). Local, données fictives, un seul jeton accepté.

import http from "node:http";
import { writeFile } from "node:fs/promises";
import path from "node:path";
import { git, serveRepos } from "./git-http.mjs";

export const TOKEN = "ghp_demo";
const FRENCH_REPOS = [
  { full_name: "atelier/boutique", private: true, description: "La boutique en ligne : catalogue, panier, paiement", branches: ["main", "correction-panier", "refonte-paiement"] },
  { full_name: "atelier/api-commandes", private: true, description: "L'API des commandes et des stocks", branches: ["main", "v2"] },
  { full_name: "atelier/site-vitrine", private: false, description: "Le site public", branches: ["main"] },
];
/** Démarre le faux GitHub ; ses dépôts vivent dans `dir`, `to` traduit ce qu'il montre. */
export async function startMockGithub(dir, to = (x) => x) {
  const REPOS = to(FRENCH_REPOS);
  const SHOP = to("atelier/boutique");
  const backend = await serveRepos(dir, REPOS.map((r) => ({ path: r.full_name, branches: r.branches })), to);
  const pulls = [];

  // La PR 42 (« api-commandes ») : un test échoue sur son premier commit ; les suivants sont encore en cours.
  const bare = path.join(dir, to("atelier/api-commandes.git"));
  let first = null;
  function discussion(what, json) {
    const p = pulls.find((x) => x.number === 42);
    const head = p && git(bare, "rev-parse", p.head).trim();
    first ??= head;
    const run = (id, name, conclusion) => ({ id, name, status: conclusion ? "completed" : "in_progress", conclusion, app: { slug: "github-actions" } });
    if (what === "pulls/42") return json({ title: p.title, state: "open", merged: false, mergeable: true, mergeable_state: "unstable", head: { sha: head }, base: { sha: "0", ref: "v2" } });
    if (/\/check-runs$/.test(what)) return json({ check_runs: [run(1, "style", "success"), run(2, "types", "success"), run(3, "tests", head === first ? "failure" : null)] });
    if (/\/status$/.test(what)) return json({ statuses: [] });
    if (/^commits\//.test(what)) return json({ commit: { committer: { date: "2026-01-01T00:00:00Z" } } });
    if (what === "actions/jobs/3/logs") return json({ log: "not ok 4 - la sixième tentative est refusée" });
    if (what === "pulls/42/comments") return json([{ id: 12, body: "Peux-tu nommer cette durée ?", path: "src/limite.js", line: 1, author_association: "MEMBER", user: { login: "sacha-dev", type: "User" }, created_at: "2026-01-02T00:00:00Z" }]);
    if (/^pulls\/42\/comments\/12\/replies$|^issues\/42\/comments$|^pulls\/42\/reviews$/.test(what)) return json([]);
    if (what === "pulls/comments/12") return json({ id: 12, pull_request_url: `https://api.github.com/repos/${p.repo}/pulls/42` });
    return json({ message: "Not Found" }, 404);
  }

  // Deux issues étiquetées « neo » : l'une par une personne du dépôt, l'autre par un visiteur (refusée).
  const user = (login) => ({ login, type: "User" });
  const ISSUES = [
    { number: 28, title: "Ajouter un mode sombre", body: "Ce serait plus agréable le soir.", state: "open", updated_at: "2026-01-02T00:00:00Z", author_association: "NONE", user: user("visiteur-42"), labels: [{ name: "neo" }], by: "visiteur-42" },
    { number: 31, title: "Le total du panier oublie les frais de port", body: "Avec deux articles, le total affiché n'inclut pas la livraison.", state: "open", updated_at: "2026-01-03T00:00:00Z", author_association: "MEMBER", user: user("sacha-dev"), labels: [{ name: "neo" }], by: "camille-dev" },
  ];
  function issues(repo, what, json) {
    if (repo !== SHOP) return false;
    if (what === "issues") return json(ISSUES), true;
    const who = /^collaborators\/([^/]+)\/permission$/.exec(what)?.[1];
    if (who) return json({ permission: decodeURIComponent(who) === "camille-dev" ? "admin" : "read" }), true;
    // La PR ouverte pour l'issue : tous ses contrôles passent.
    const pull = pulls.find((p) => p.repo === repo);
    if (pull && what === `pulls/${pull.number}`) {
      const sha = git(path.join(dir, `${repo}.git`), "rev-parse", pull.head).trim();
      return json({ title: pull.title, state: "open", merged: false, mergeable: true, mergeable_state: "clean", head: { sha }, base: { sha: "0", ref: "main" } }), true;
    }
    if (pull && (what === `issues/${pull.number}/comments` || new RegExp(`^pulls/${pull.number}/(comments|reviews)$`).test(what))) return json([]), true;
    if (/\/check-runs$/.test(what)) return json({ check_runs: [{ id: 5, name: "tests", status: "completed", conclusion: "success", app: { slug: "github-actions" } }] }), true;
    const [, n, more] = /^issues\/(\d+)(?:\/(events|comments))?$/.exec(what) ?? [];
    const issue = ISSUES.find((i) => i.number === Number(n));
    if (!issue) return false;
    if (more === "events") return json([{ id: issue.number, event: "labeled", label: { name: "neo" }, actor: user(issue.by) }]), true;
    return json(more ? [] : issue), true;
  }

  // La PR 15 (« boutique »), écrite par une collègue : Neo la relit.
  const boutique = path.join(dir, `${SHOP}.git`);
  const theirs = path.join(dir, "travail", SHOP);
  await writeFile(path.join(theirs, to("src/panier.js")), to("export function total(lignes, remise) {\n  const somme = lignes.reduce((s, l) => s + l.prix * l.quantite, 0);\n  return somme - (somme * remise) / 100;\n}\n"));
  git(theirs, "commit", "-q", "-am", "Applique le code promo au total");
  const asked = git(theirs, "rev-parse", "HEAD").trim();
  git(theirs, "push", "-q", boutique, "HEAD:refs/pull/15/head");
  const PR15 = { number: 15, title: "Applique le code promo au total du panier", body: "Le code promo réduit maintenant le total.", state: "open", draft: false, merged: false, mergeable: true, mergeable_state: "clean", user: user("sacha-dev"), head: { sha: asked }, base: { sha: "0", ref: "main" } };
  const PATCH = "@@ -1,3 +1,4 @@\n-export function total(lignes) {\n-  return lignes.reduce((s, l) => s + l.prix * l.quantite, 0);\n+export function total(lignes, remise) {\n+  const somme = lignes.reduce((s, l) => s + l.prix * l.quantite, 0);\n+  return somme - (somme * remise) / 100;\n }";
  function review(what, json) {
    if (what === "pulls/15") return json(PR15), true;
    if (what === "pulls/15/files") return json([{ filename: "src/panier.js", status: "modified", patch: PATCH }]), true;
    if (/^(issues\/15\/comments|pulls\/15\/(comments|reviews))$/.test(what)) return json([]), true;
    return false;
  }

  const server = http.createServer((req, res) => {
    const parts = [];
    req.on("data", (d) => parts.push(d));
    req.on("end", () => {
      const url = new URL(req.url, "http://localhost");
      const body = Buffer.concat(parts);
      const json = (o, status = 200) => res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(to(o)));
      const auth = req.headers.authorization ?? "";
      const ok = auth === `Bearer ${TOKEN}` || Buffer.from(auth.replace(/^Basic /i, ""), "base64").toString().endsWith(`:${TOKEN}`);
      if (!ok) return res.writeHead(401, { "www-authenticate": 'Basic realm="GitHub"' }).end();
      if (url.pathname.includes(".git/")) return backend(req, res, url, body);
      const shown = (r) => ({ full_name: r.full_name, private: r.private, description: r.description, default_branch: "main", permissions: { push: true } });
      if (url.pathname === "/user") return json({ login: "camille-dev", id: 7, name: "Camille" });
      if (url.pathname === "/user/repos") return json(REPOS.map(shown));
      const m = /^\/repos\/([^/]+\/[^/]+)(?:\/(.*))?$/.exec(url.pathname);
      const repo = REPOS.find((r) => r.full_name === m?.[1]);
      if (!repo) return json({ message: "Not Found" }, 404);
      const names = git(path.join(dir, `${repo.full_name}.git`), "for-each-ref", "--format=%(refname:short)", "refs/heads").trim().split("\n");
      const branch = (name) => ({ name, protected: name === "main" });
      if (!m[2]) return json(shown(repo));
      if (m[2] === "branches") return json(names.map(branch));
      if (m[2].startsWith("git/matching-refs/heads/")) return json(names.filter((n) => n.startsWith(decodeURIComponent(m[2].slice(24)))).map((n) => ({ ref: `refs/heads/${n}` })));
      if (m[2].startsWith("branches/")) {
        const name = decodeURIComponent(m[2].slice(9));
        return names.includes(name) ? json(branch(name)) : json({ message: "Branch not found" }, 404);
      }
      if (m[2] === "pulls" && req.method === "POST") {
        const p = { ...JSON.parse(body), html_url: `https://github.com/${repo.full_name}/pull/${42 + pulls.length}`, number: 42 + pulls.length };
        pulls.push({ repo: repo.full_name, ...p });
        return json(p, 201);
      }
      if (m[2] === "pulls" && !url.searchParams.has("head")) return json(repo.full_name === SHOP ? [PR15] : []);
      if (repo.full_name === SHOP && review(m[2], json)) return undefined;
      if (m[2] === "pulls") return json(pulls.filter((p) => p.repo === repo.full_name && url.searchParams.get("head")?.endsWith(`:${p.head}`)));
      if (issues(repo.full_name, m[2], json)) return undefined;
      return discussion(m[2], json);
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  return { url: `http://127.0.0.1:${server.address().port}`, token: TOKEN, close: () => new Promise((r) => (server.closeAllConnections(), server.close(r))) };
}
