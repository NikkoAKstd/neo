// Faux GitLab pour les captures du mode Code : ce que le serveur lit de l'API v4, pour un projet rangé dans un sous-groupe.
// Local, données fictives, un seul jeton accepté.

import http from "node:http";
import path from "node:path";
import { git, serveRepos } from "./git-http.mjs";

const TOKEN = "glpat-demo";

/** Démarre le faux GitLab ; son dépôt vit dans `dir`. */
export async function startMockGitlab(dir, to = (x) => x) {
  const PROJECT = to("atelier/mobile/livreurs");
  const backend = await serveRepos(dir, [{ path: PROJECT, branches: ["main", "mode-hors-ligne"] }], to);
  const bare = path.join(dir, `${PROJECT}.git`);
  const project = { id: 5, path_with_namespace: PROJECT, visibility: "private", default_branch: "main", description: "L'application des livreurs", permissions: { project_access: { access_level: 40 } } };
  const merges = [];

  // La MR 17 : son pipeline est passé.
  function merge(what, json) {
    const m = merges[0];
    const sha = m && git(bare, "rev-parse", m.source_branch).trim();
    if (m && what === "merge_requests/17") return json({ iid: 17, title: m.title, state: "opened", sha, target_branch: m.target_branch, has_conflicts: false, detailed_merge_status: "not_approved", diff_refs: { base_sha: "0", head_sha: sha }, head_pipeline: { id: 90, project_id: 5, sha, ref: "refs/merge-requests/17/head", status: "success" } });
    if (what === "pipelines/90/jobs") return json(["style", "types", "tests"].map((name, i) => ({ id: i + 1, name, stage: "test", status: "success", allow_failure: false })));
    if (/^repository\/commits\//.test(what)) return json({ id: sha, parent_ids: [], committed_date: "2026-01-01T00:00:00.000Z" });
    if (what === "pipelines/90/bridges" || what === "merge_requests/17/discussions") return json([]);
    return json({ message: "404 Not found" }, 404);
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
      if (!ok) return res.writeHead(401, { "www-authenticate": 'Basic realm="GitLab"' }).end();
      if (url.pathname.includes(".git/")) return backend(req, res, url, body);
      const at = url.pathname.replace("/api/v4/", "");
      if (at === "user") return json({ id: 7, username: "camille-dev", name: "Camille" });
      if (at === "projects") return json([project]);
      const root = `projects/${encodeURIComponent(PROJECT)}`;
      if (at === root) return json(project);
      if (!at.startsWith(`${root}/`)) return json({ message: "404 Project Not Found" }, 404);
      const what = at.slice(root.length + 1);
      const names = git(bare, "for-each-ref", "--format=%(refname:short)", "refs/heads").trim().split("\n");
      const branch = (name) => ({ name, protected: name === "main" });
      if (what === "repository/branches") return json(names.map(branch));
      if (what.startsWith("repository/branches/")) {
        const name = decodeURIComponent(what.slice(20));
        return names.includes(name) ? json(branch(name)) : json({ message: "404 Branch Not Found" }, 404);
      }
      if (what === "merge_requests" && req.method === "POST") {
        merges.push({ ...JSON.parse(body), iid: 17, source_project_id: 5, target_project_id: 5, web_url: `https://gitlab.com/${PROJECT}/-/merge_requests/17` });
        return json(merges[0], 201);
      }
      if (what === "merge_requests") return json(merges);
      return merge(what, json);
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  return { url: `http://127.0.0.1:${server.address().port}`, token: TOKEN, close: () => new Promise((r) => (server.closeAllConnections(), server.close(r))) };
}
