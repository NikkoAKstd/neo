// Données de démonstration : ce que le serveur de capture contient quand on le photographie. Tout est fictif.
// Chaque section est indépendante : une qui échoue est signalée, les autres continuent (la capture concernée
// sera simplement vide, ce qui se voit à la relecture des images).

import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";

/** Dossiers et fichiers de l'hôte, créés AVANT le démarrage du serveur (la racine `projets` est déclarée dans config.yaml). */
export async function prepareHome(home, to = (x) => x) {
  const root = path.join(home, "projets");
  const files = {
    "neo-demo/README.md": "# Neo demo\n\nUn petit dépôt pour essayer l'agent.\n\n- `src/` : le code\n- `docs/` : la documentation\n",
    "neo-demo/src/main.rs": 'fn main() {\n    println!("bonjour depuis neo-demo");\n}\n',
    "neo-demo/docs/architecture.md": "# Architecture\n\nLe serveur et la CLI partagent le même noyau.\n",
    "site-vitrine/index.html": "<!doctype html>\n<title>Site vitrine</title>\n<h1>Bienvenue</h1>\n",
    "site-vitrine/styles.css": "body { font: 16px/1.5 system-ui; margin: 2rem auto; max-width: 40rem; }\n",
  };
  await mkdir(path.join(home, "skills"), { recursive: true });
  for (const [rel, text] of Object.entries(files).map(to)) {
    await mkdir(path.dirname(path.join(root, rel)), { recursive: true });
    await writeFile(path.join(root, rel), text);
  }
  // Deux commandes personnalisées (Réglages › Skills et la liste « / »).
  await mkdir(path.join(home, "commands"), { recursive: true });
  await writeFile(path.join(home, "commands/notes-version.md"), "---\ndescription: Rédiger les notes d'une version depuis le journal Git\nargument-hint: <version>\n---\nRédige les notes de la version $1 à partir des commits depuis la version précédente.\n\n- une ligne par changement visible, sans jargon ;\n- les ruptures en premier ;\n- rien d'inventé : cite le commit.\n");
  await writeFile(path.join(home, "commands/revue.md"), "---\ndescription: Relire un fichier et signaler les vrais problèmes\nargument-hint: <fichier>\n---\nRelis $ARGUMENTS. Signale les défauts réels, du plus grave au plus léger, avec la ligne.\n");
  await seedMarketplace(home);
  await seedMod(home);
  await seedPanelMod(home);
  return root;
}

/** Catalogue Hermes Agent fictif dans le cache de la marketplace (lu tel quel tant qu'il a moins d'une heure) :
 *  la capture n'a besoin d'aucun accès réseau, et rien de ce qui est listé ne s'installe (sha factices). */
async function seedMarketplace(home) {
  const dir = path.join(home, "cache", "marketplaces", "hermes", "plugin-catalog");
  await mkdir(dir, { recursive: true });
  const sha = "0123456789abcdef0123456789abcdef01234567";
  const plugins = [
    ["agenda-demo", "official", "tools", "1.4.0", "Agenda : lit et crée des événements depuis la conversation (calendrier fictif de démonstration)."],
    ["notes-wiki", "official", "memory", "0.9.2", "Mémoire en wiki : l'agent range ses notes par sujet et les relit au bon moment."],
    ["meteo-demo", "verified", "tools", "2.0.1", "Prévisions météo par ville, avec un skill pour rédiger le point du matin."],
    ["carnet-mcp", "verified", "platform", "1.1.0", "Serveur MCP local pour interroger un carnet d'adresses (démonstration)."],
    ["traducteur", "community", "general", "0.3.0", "Traduction de documents avec glossaire personnalisé."],
    ["relecteur", "community", "tools", "0.5.4", "Relecture de code : checklist de revue et skill de synthèse."],
  ];
  for (const [name, tier, category, version, description] of plugins) {
    const yaml = [`name: ${name}`, "repo: https://github.com/exemple/plugins-demo", `sha: ${sha}`, `subdir: ${name}`, `description: ${JSON.stringify(description)}`, "maintainer: exemple", `tier: ${tier}`, `category: ${category}`, `version: "${version}"`, ""].join("\n");
    await writeFile(path.join(dir, `${name}.yaml`), yaml);
  }
}

const MEMORY = `Le dépôt principal s'appelle neo-demo ; la branche de travail est \`main\`.
§
Les tests se lancent avec \`cargo test --workspace\` ; la CI tourne sur chaque pull request.
§
Préférer les réponses courtes, en français, avec un exemple de code quand c'est utile.
§
Dépôt de travail : neo-demo (branche \`main\`).`;
/** La consolidation que la revue périodique aurait proposée (le démo n'appelle aucun vrai modèle). */
const MEMORY_AFTER = `Le dépôt principal s'appelle neo-demo ; la branche de travail est \`main\`.
§
Les tests se lancent avec \`cargo test --workspace\` ; la CI tourne sur chaque pull request.
§
Préférer les réponses courtes, en français, avec un exemple de code quand c'est utile.`;
const USER = `Opérateur technique, utilise Neo tous les jours depuis son poste, derrière Tailscale.
§
Travaille surtout sur deux projets : neo-demo et site-vitrine.`;
const SOUL = `Tu es Neo, un assistant sobre et précis. Tu expliques ce que tu fais avant de le faire, tu demandes avant toute action risquée, et tu réponds en français.`;

async function section(name, fn) {
  try {
    return await fn();
  } catch (e) {
    console.warn(`  ! données « ${name} » non créées : ${e.message}`);
    return undefined;
  }
}

export async function seed(client, stack) {
  const { call, rest, conversation } = client;
  const projets = path.join(stack.home, "projets");
  const data = {};

  await section("profils", async () => {
    for (const name of ["coder", "veille"]) await call("profiles.create", { name });
    await rest("/api/profiles/coder/subagents/relecteur", { method: "PUT", body: JSON.stringify({ text: "---\ndescription: Relit un diff sans rien modifier\ntools: [file, search]\nmax_rounds: 8\n---\nTu es un relecteur exigeant. Cherche les bogues, pas le style.\n" }) });
    await rest("/api/profiles/coder/subagents/testeur", { method: "PUT", body: JSON.stringify({ text: "---\ndescription: Écrit et lance les tests\ntools: [file, terminal]\n---\nTu écris des tests ciblés puis tu les lances.\n" }) });
    await rest("/api/profiles/coder/http-tools", { method: "PUT", body: JSON.stringify({ tools: { meteo: { description: "Météo actuelle d'une ville", method: "GET", url: "https://api.exemple.com/v1/meteo?ville={{ville}}", headers: { Authorization: "Bearer ${METEO_KEY}" }, params: [{ name: "ville", description: "Nom de la ville", required: true }], timeout_s: 20 } } }) });
    await rest("/api/profiles/coder/avatar", { method: "PUT", body: JSON.stringify({ avatar: { outfit: "sky", skin: "tan", hair: "spiky", hair_color: "red", face: "happy", accessory: "headphones" } }) });
  });

  data.sessions = await section("conversations", async () => {
    const wanted = [
      { texts: ["Peux-tu résumer l'architecture du dépôt ?"], title: "Architecture du dépôt", cwd: path.join(projets, "neo-demo") },
      { texts: ["Un test échoue de façon intermittente, une idée ?"], title: "Test instable (verrou)", cwd: path.join(projets, "neo-demo") },
      { texts: ["Peux-tu planifier une veille des dépendances Rust ?"], title: "Veille des dépendances" },
      { texts: ["Bonjour"], title: "Premiers pas" },
      { texts: ["Prépare la page d'accueil du site vitrine."], title: "Page d'accueil", cwd: path.join(projets, "site-vitrine") },
      { texts: ["Quelles sont les prochaines étapes pour la CLI ?"], title: "Feuille de route CLI" },
    ];
    const out = [];
    for (const w of wanted) out.push(await conversation(w.texts, w));
    return out;
  });

  data.projects = await section("projets", async () => {
    const a = await call("projects.create", { name: "neo-demo", folders: [path.join(projets, "neo-demo")], primary_path: path.join(projets, "neo-demo") });
    const b = await call("projects.create", { name: "site-vitrine", folders: [path.join(projets, "site-vitrine")], primary_path: path.join(projets, "site-vitrine") });
    return { a: a.project, b: b.project };
  });

  await section("workspaces", async () => {
    await call("workspaces.shared.create", { profile: "default", name: "equipe" });
    await call("workspaces.shared.invite", { profile: "default", name: "equipe", member: "coder", mode: "rw" });
    await call("workspaces.shared.invite", { profile: "default", name: "equipe", member: "veille", mode: "ro" });
    if (data.projects) await call("projects.update", { id: data.projects.a.id, workspace: "equipe", profile: "default" });
    if (data.projects) await call("projects.update", { id: data.projects.a.id, color: "#3e63dd", profile: "default" });
    if (data.projects) await call("projects.update", { id: data.projects.b.id, color: "#30a46c", profile: "default" });
  });

  // Le salon est créé DEPUIS le workspace (comme le bouton « Créer un salon » de la page) : ses membres sont ceux du workspace.
  data.room = await section("salons", async () => {
    const r = await call("groups.create", { room_id: "room-demo-equipe", name: "Équipe", workspace: "equipe", profile: "default" });
    await call("groups.send", { room_id: "room-demo-equipe", event_id: "msg-demo-1", payload: { text: "@coder peux-tu relire le test qui échoue ?", thread_id: "main" } });
    return r.room;
  });

  await section("tâches Kanban", async () => {
    const boards = await rest("/api/plugins/kanban/boards");
    const board = boards.current ?? "default";
    const mk = (title, body, extra = {}) => rest(`/api/plugins/kanban/tasks?board=${encodeURIComponent(board)}`, { method: "POST", body: JSON.stringify({ title, body, ...extra }) });
    // Une ou deux tâches par colonne, de « À trier » à « Bloqué » : le tableau se lit d'un coup d'œil.
    const t = [];
    t.push(await mk("Relire la PR sur le verrou", "Vérifier l'écriture atomique du fichier de verrou.", { triage: true }));
    t.push(await mk("Répondre aux retours de la CI", "Deux jobs rouges sur la dernière PR.", { triage: true }));
    t.push(await mk("Rédiger le guide de déploiement", "Pas à pas pour le VPS, avec Tailscale.", { priority: 0 }));
    t.push(await mk("Planifier la mise à jour mensuelle", "cargo update, puis relance de la CI.", { priority: 1 }));
    t.push(await mk("Écrire la page d'accueil", "Titre, accroche, bouton de contact.", { priority: 2 }));
    t.push(await mk("Mettre à jour les dépendances", "cargo update puis relancer la CI.", { priority: 1 }));
    t.push(await mk("Corriger le test instable", "Course sur le fichier de verrou.", { priority: 3 }));
    t.push(await mk("Publier la version 0.22", "En attente de la validation du guide.", { priority: 2 }));
    for (const [i, status] of [[2, "todo"], [3, "scheduled"], [4, "ready"], [5, "ready"], [6, "blocked"], [7, "done"]]) {
      await rest(`/api/plugins/kanban/tasks/${encodeURIComponent(t[i].task.id)}`, { method: "PATCH", body: JSON.stringify({ status }) }).catch((e) => console.warn(`  ! statut ${status} : ${e.message}`));
    }
    // Échéances (midi local, en jours à partir d'aujourd'hui) et étiquettes : vues Semaine et Calendrier.
    const day = (n) => { const d = new Date(); return Math.floor(new Date(d.getFullYear(), d.getMonth(), d.getDate() + n, 12).getTime() / 1000); };
    for (const [i, n, labels] of [[2, 3, ["docs"]], [3, 1, ["ci"]], [4, 0, ["web"]], [5, 2, ["ci"]], [6, -1, ["bug", "urgent"]], [7, -2, []], [0, 4, ["revue"]]]) {
      await rest(`/api/plugins/kanban/tasks/${encodeURIComponent(t[i].task.id)}`, { method: "PATCH", body: JSON.stringify({ due: day(n), labels }) }).catch((e) => console.warn(`  ! échéance : ${e.message}`));
    }
  });

  await section("tâches planifiées", async () => {
    const job = (name, prompt, schedule) => rest("/api/cron/jobs", { method: "POST", body: JSON.stringify({ name, prompt, schedule, deliver: "local" }) });
    const veille = await job("Veille des dépendances", "Résume les nouveautés des dépendances Rust suivies et signale les failles.", "30 8 * * *");
    // Un lancement manuel : sa fin alimente le journal de notifications (widget « Journal »).
    const id = veille?.job?.id ?? veille?.id;
    if (id) await rest(`/api/cron/jobs/${encodeURIComponent(id)}/trigger`, { method: "POST" }).catch((e) => console.warn(`  ! lancement : ${e.message}`));
    await job("Rapport hebdomadaire", "Prépare le rapport de la semaine : sessions, tâches terminées, points ouverts.", "0 17 * * 5");
    await job("Sauvegarde de la base", "Rappelle de vérifier la dernière sauvegarde de neo.db.", "0 3 * * *");
    // Une tâche sans horaire, déclenchée par l'appel de son adresse.
    const alerte = await job("Alerte de production", "Voici une alerte. Cherche la cause dans les journaux et résume-la en cinq lignes.", "webhook");
    const aid = alerte?.job?.id ?? alerte?.id;
    if (aid) {
      const { hook } = await rest(`/api/cron/hooks/${encodeURIComponent(aid)}`, { method: "POST" });
      const r = await fetch(`${stack.origin}${hook.path}`, {
        method: "POST",
        headers: { Authorization: `Bearer ${hook.secret}`, "Content-Type": "application/json", "X-Neo-Event": "alert.firing" },
        body: JSON.stringify({ service: "paiement", message: "taux d'erreur à 12 %" }),
      });
      if (r.status !== 202) console.warn(`  ! webhook : ${r.status}`);
    }
  });

  await section("mémoire", async () => {
    const put = (file, text) =>
      rest("/api/files/upload", {
        method: "POST",
        body: JSON.stringify({ path: `profiles/default/memories/${file}`, data_url: `data:text/markdown;base64,${Buffer.from(text).toString("base64")}`, overwrite: true }),
      });
    await put("MEMORY.md", MEMORY);
    await put("USER.md", USER);
    await rest("/api/profiles/default/soul", { method: "PUT", body: JSON.stringify({ content: SOUL }) });
    // La proposition de la revue périodique : un fichier du dossier de données, comme celui qu'écrit le serveur.
    const dir = path.join(stack.home, "memory-proposals", "default");
    await mkdir(dir, { recursive: true });
    await writeFile(path.join(dir, "memory.json"), JSON.stringify({ profile: "default", target: "memory", created_at: Date.now(), before: MEMORY, after: MEMORY_AFTER, summary: "Retire un doublon : la dernière note répète la première." }));
  });

  // Oracle : activé, une demande confiée à deux sessions ; leurs rapports reviennent et Oracle y répond (faux modèle).
  await section("oracle", async () => {
    await rest("/api/oracle/settings", { method: "PUT", body: JSON.stringify({ enabled: true, brief_time: "", night_time: "" }) });
    await rest("/api/oracle/notes", { method: "PUT", body: JSON.stringify({ text: "Blog : un article par semaine, ton direct. Newsletter : jamais envoyée sans accord." }) });
    const st = await rest("/api/oracle");
    const r = await call("session.resume", { session_id: st.session_id, cols: 100, source: "web" });
    await call("prompt.submit", { session_id: r.session_id, text: "Écris l'article 3 du blog et prépare la newsletter de décembre." });
    // Les deux sessions répondent, leurs rapports reviennent dans la conversation et Oracle y répond.
    const deadline = Date.now() + 60_000;
    for (;;) {
      const s = await rest("/api/oracle");
      const msgs = await call("session.resume", { session_id: st.session_id, cols: 100, source: "web" });
      const rows = Array.isArray(msgs.messages) ? msgs.messages : [];
      const answered = s.work.length >= 2 && s.work.every((w) => w.status === "answered");
      const replied = rows.some((m) => m.role === "assistant" && String(m.text ?? "").includes((stack.words?.to ?? String)("newsletter de décembre** est prête")));
      if (answered && replied && !s.running) break;
      if (Date.now() > deadline) throw new Error("les rapports d'Oracle ne sont pas revenus");
      await new Promise((res) => setTimeout(res, 300));
    }
  });

  return data;
}

/** Un mod à panneau et à hook proposé (installé, non actif) : page autonome qui lit `session`. */
async function seedPanelMod(home) {
  const dir = path.join(home, "plugins", "tableau-session");
  await mkdir(path.join(dir, "panels"), { recursive: true });
  await writeFile(path.join(dir, "plugin.yaml"), "name: tableau-session\nversion: 1.0.0\ndescription: Panneau d'état de la session et rappel en fin de tour (mod de démonstration)\nmod:\n  panels:\n    - id: session\n      title: Session\n      entry: panels/session.html\n      data: [session, theme]\n  hooks:\n    - event: turn_end\n      command: echo tour terminé >> ~/.neo/tours.log\n");
  await writeFile(path.join(dir, "panels", "session.html"), `<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;padding:14px;font:13px/1.5 system-ui,sans-serif;background:transparent;color:#cdd6e6}
h1{margin:0 0 10px;font-size:13px;letter-spacing:.04em;text-transform:uppercase;opacity:.7}
dl{display:grid;grid-template-columns:auto 1fr;gap:6px 14px;margin:0}dt{opacity:.6}dd{margin:0;text-align:right}
.bar{height:6px;border-radius:3px;background:rgba(127,127,127,.25);margin-top:12px;overflow:hidden}.bar i{display:block;height:100%;width:0;background:#6bb6ff}
</style></head><body><h1>Cette session</h1><dl id="d"></dl><div class="bar"><i id="b"></i></div><script>
function show(s){var rows=[["Modèle",s.model],["Profil",s.profile],["Appels",s.calls],["Jetons (entrée)",s.tokens_in],["Jetons (sortie)",s.tokens_out],["Contexte",(s.context_pct==null?"—":s.context_pct+" %")]];
var d=document.getElementById("d");d.textContent="";rows.forEach(function(r){var a=document.createElement("dt"),b=document.createElement("dd");a.textContent=r[0];b.textContent=r[1];d.append(a,b)});
document.getElementById("b").style.width=(s.context_pct||0)+"%"}
addEventListener("message",function(e){if(e.data&&e.data.type==="neo:update"&&e.data.source==="session")show(e.data.data)});
parent.postMessage({type:"neo:subscribe",source:"session"},"*");
</script></body></html>`);
}

/** Un PDF de texte (Helvetica), une liste de lignes par page. */
function makePdf(pages) {
  const objects = ["<</Type/Catalog/Pages 2 0 R>>", "", "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>"];
  const kids = [];
  for (const lines of pages) {
    const text = lines.map((l) => `(${l.replace(/[\\()]/g, "\\$&")}) Tj T*`).join("\n");
    const stream = `BT /F1 12 Tf 18 TL 60 760 Td\n${text}\nET`;
    objects.push(`<</Length ${stream.length}>>stream\n${stream}\nendstream`);
    objects.push(`<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Resources<</Font<</F1 3 0 R>>>>/Contents ${objects.length} 0 R>>`);
    kids.push(`${objects.length} 0 R`);
  }
  objects[1] = `<</Type/Pages/Kids[${kids.join(" ")}]/Count ${kids.length}>>`;
  let out = "%PDF-1.4\n";
  const at = objects.map((o, i) => {
    const here = out.length;
    out += `${i + 1} 0 obj\n${o}\nendobj\n`;
    return here;
  });
  const xref = out.length;
  out += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n${at.map((n) => `${String(n).padStart(10, "0")} 00000 n \n`).join("")}trailer\n<</Size ${objects.length + 1}/Root 1 0 R>>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(out, "latin1");
}

/** Un projet dont on a déposé les documents, et une question à laquelle ils répondent. */
async function seedDocuments({ call, rest, conversation }) {
  await call("workspaces.shared.create", { profile: "default", name: "local-atelier" });
  const { project } = await call("projects.create", { name: "Local de l'atelier", folders: [], workspace: "local-atelier" });
  await call("projects.update", { id: project.id, color: "#12a594", profile: "default" });
  const dir = `/project/${project.id}/documents`;
  await rest("/api/fs/mkdir", { method: "POST", body: JSON.stringify({ path: dir }) });
  const lease = makePdf([
    ["Bail professionnel", "", "Le bailleur loue au preneur un atelier de 80 m2, rue des Tilleuls."],
    ["Article 4 - Loyer et charges", "", "Le loyer est de 900 euros par mois, charges comprises,", "payable le 5 de chaque mois."],
    ["Article 7 - Résiliation", "", "Le preneur peut résilier le bail à tout moment, avec un préavis de trois mois,", "par lettre recommandée ou remise en main propre."],
    ["Article 9 - Dépôt de garantie", "", "Après résiliation, le dépôt est rendu dans les deux mois", "qui suivent la remise des clés, moins les charges dues."],
  ]);
  const files = {
    "bail-atelier.pdf": lease,
    "etat-des-lieux.pdf": makePdf([["État des lieux d'entrée", "", "Murs repeints, deux prises à revoir."]]),
    "visite-octobre.md": "# Visite d'octobre\n\nLa propriétaire accepte un préavis plus court si un repreneur est trouvé.\n",
  };
  for (const [name, body] of Object.entries(files)) await rest(`/api/fs/upload?path=${encodeURIComponent(`${dir}/${name}`)}`, { method: "POST", headers: { "Content-Type": "application/octet-stream" }, body });
  return conversation(["Quel est le préavis pour quitter l'atelier, et que devient le dépôt de garantie ?"], { workspace: "local-atelier", title: "Quitter l'atelier" });
}

/** Le mode Code : un environnement, et des sessions sur GitHub et sur GitLab, dont deux avec leur demande de fusion. */
export async function seedCode(client) {
  const { call, conversation, turnEnd } = client;
  const { environment } = await call("code.environment.save", { name: "Node 22", network: { mode: "allowlist", allow: ["@npm"] }, variables: { CI: "1" }, setup: "" });
  const code = (repo, branch) => ({ code: { repo, branch, environment: environment.id } });
  await conversation(["Relis le texte de la page d'accueil"], { ...code("atelier/site-vitrine", "main"), title: "Relecture de la page d'accueil" });
  const merge = await conversation(["Pose une limite d'essais à la connexion des livreurs"], { ...code("gitlab:atelier/mobile/livreurs", "main"), title: "Connexion des livreurs" });
  await call("code.pull_request", { session_id: merge.live, title: "Limite les essais de connexion", body: "", draft: false });
  await call("code.watch", { session_id: merge.live, on: true, auto: false });
  const pull = await conversation(["Pose une limite d'essais à la connexion"], { ...code("atelier/api-commandes", "v2"), title: "Trop de demandes sur l'API" });
  await call("code.pull_request", { session_id: pull.live, title: "Limite les demandes", body: "", draft: false });
  // Suivie : un contrôle échoue, l'agent corrige et répond ; le second passage voit les nouveaux contrôles.
  const fixed = turnEnd(pull.live);
  await call("code.watch", { session_id: pull.live, on: true, auto: true });
  await fixed;
  await call("code.watch", { session_id: pull.live, on: true, auto: true });
  await conversation(["Relis cette PR."], { code: { repo: "atelier/boutique", pull: 15, environment: environment.id } });
  const limit = await conversation(["Ajoute une limite d'essais sur la connexion"], { ...code("atelier/boutique", "main"), title: "Limite des essais de connexion" });
  // Une issue étiquetée devient une session, puis une PR que le passage suivant fait suivre.
  const watch = { repo: "atelier/boutique", label: "neo", environment: environment.id, auto: true };
  await call("code.issues.save", watch);
  let done = "";
  for (let i = 0; i < 60 && done !== "pull"; i++) {
    await new Promise((r) => setTimeout(r, 500));
    const { watches } = await call("code.issues", {});
    const last = watches[0].recent.find((x) => x.number === 31);
    if (last?.pr_url && done !== last.pr_url && last.state !== "pull") {
      done = last.pr_url;
      await call("code.issues.save", watch);
    }
    if (last?.state === "pull") done = "pull";
  }
  if (done !== "pull") console.warn("  ! l'issue 31 n'a pas sa PR suivie");
  const documents = await section("documents", () => seedDocuments(client));
  return { code: limit.stored, documents };
}

/** Un mod d'interface fictif, épinglé par `plugins.enabled` : thème bleu nuit, ligne d'état, un toast. */
async function seedMod(home) {
  const dir = path.join(home, "plugins", "nuit-bleue");
  await mkdir(dir, { recursive: true });
  await writeFile(path.join(dir, "plugin.yaml"), "name: nuit-bleue\nversion: 1.0.0\ndescription: Thème bleu nuit avec une ligne d'état (mod de démonstration)\nmod:\n  theme: theme.json\n  status: status.json\n  toasts: toasts.json\n");
  await writeFile(path.join(dir, "theme.json"), JSON.stringify({
    dark: { bg: "oklch(0.17 0.03 255)", panel: "oklch(0.2 0.035 255)", "panel-2": "oklch(0.25 0.04 255)", raised: "oklch(0.22 0.035 255)", field: "oklch(0.19 0.03 255)", line: "oklch(0.3 0.04 255)", "line-strong": "oklch(0.4 0.05 255)", accent: "oklch(0.78 0.13 225)", "accent-ink": "oklch(0.8 0.12 225)", "accent-text": "oklch(0.18 0.03 255)" },
    light: { accent: "oklch(0.62 0.14 235)", "accent-ink": "oklch(0.45 0.14 240)" },
  }));
  await writeFile(path.join(dir, "status.json"), JSON.stringify({ template: "{model} · profil {profile}" }));
  await writeFile(path.join(dir, "toasts.json"), JSON.stringify({ rules: [{ on: "turn_end", min_seconds: 30, message: "Tour terminé" }] }));
}
