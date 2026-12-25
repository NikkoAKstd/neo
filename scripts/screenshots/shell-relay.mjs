// Entre le serveur et le vrai démon d'outils, pour les captures du mode Code : tout passe tel quel, sauf `shell_exec`,
// lancé ici sans confinement. Le démon refuse d'exécuter une commande sans cgroup v2 délégué, que peu de machines de
// développement ont. Les commandes sont celles du scénario de `mock-llm.mjs` et du serveur, dans un dossier temporaire.

import { spawn } from "node:child_process";
import { chownSync, existsSync, mkdirSync } from "node:fs";
import { createInterface } from "node:readline";
import net from "node:net";
import path from "node:path";

/** Écoute sur `socket` ; relaie vers `daemon` ; `workspaces` : le dossier de travail du démon. */
export async function startRelay({ socket, daemon, workspaces, uid }) {
  const run = (req, reply) => {
    const env = { PATH: process.env.PATH, HOME: "/nonexistent", LANG: "C.UTF-8", GIT_CONFIG_GLOBAL: "/dev/null" };
    // Comme le démon : le premier appel d'une session crée son dossier.
    const cwd = path.join(workspaces, req.session_id);
    if (!existsSync(cwd)) {
      mkdirSync(cwd, { mode: 0o700 });
      if (uid) chownSync(cwd, uid, uid);
    }
    const child = spawn("sh", ["-c", req.args.command], { cwd, env, stdio: ["ignore", "pipe", "pipe"], ...(uid ? { uid, gid: uid } : {}) });
    let out = "";
    child.stdout.on("data", (d) => (out += d));
    child.stderr.on("data", (d) => (out += d));
    child.on("error", (e) => reply({ op: "result", call_id: req.call_id, ok: false, content: String(e), truncated: false }));
    child.on("close", (code) => reply({ op: "result", call_id: req.call_id, ok: code === 0, content: `${out}\n[exit code ${code}]`, truncated: false }));
  };
  const server = net.createServer((up) => {
    const down = net.connect(daemon);
    down.pipe(up);
    createInterface({ input: up }).on("line", (line) => {
      const req = JSON.parse(line);
      if (req.op === "exec" && req.tool === "shell_exec") return run(req, (r) => up.writable && up.write(`${JSON.stringify(r)}\n`));
      down.write(`${line}\n`);
    });
    for (const [a, b] of [[up, down], [down, up]]) (a.on("error", () => b.destroy()), a.on("close", () => b.destroy()));
  });
  await new Promise((r) => server.listen(socket, r));
  return { close: () => server.close() };
}
