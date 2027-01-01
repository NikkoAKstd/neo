// La liste des captures : une entrée par image de docs/assets/screenshots/. Ajouter un écran = ajouter une entrée ici
// (puis `node capture.mjs --only web/<nom>` et un lien dans le Markdown concerné).
//
// `id` : `web/<nom>` ou `cli/<nom>` ; le fichier est `<nom>.png` dans le sous-dossier. Les variantes claires finissent
// par `-light`. `title` sert de texte alternatif et de légende.

import { words } from "./english.mjs";
import { fakeArtifacts } from "./artifacts-demo.mjs";
import { realDiagram, realMarkdown, realMermaid, realExcalidraw, realImage, realVideo, IMAGE_ID, VIDEO_ID, DIAGRAM_ID, MARKDOWN_ID, MERMAID_ID, EXCALIDRAW_ID, DRAWIO_ENV, NPM_ENV } from "./studio-demo.mjs";

/** Un modèle qui publie ses niveaux d'effort, comme ceux du catalogue d'OpenRouter. */
async function fakeEfforts(context) {
  await context.route("**/api/model/options*", async (route) => {
    const r = await route.fetch();
    const body = await r.json();
    for (const p of body.providers ?? []) for (const d of p.model_details ?? []) Object.assign(d, { effort_levels: ["low", "medium", "high", "xhigh", "max"], effort_auto: "medium" });
    await route.fulfill({ json: body });
  });
}

/** L'accueil n'existe qu'en mode entreprise : la démonstration est personnelle, on le lui fait croire. */
async function fakeEnterprise({ context }) {
  await context.route("**/api/deployment", async (route) => {
    const r = await route.fetch();
    await route.fulfill({ json: { ...(await r.json()), mode: "enterprise", company: { message: "Aucune donnée de client dans une conversation. Règles : https://intranet.example.com/ia", contact: "support-ia@example.com" } } });
  });
}

const fanAgents = (labels, statusOf) => labels.map((label, i) => ({ label, status: statusOf(i), subagent_id: `${label}${i}`, seconds: 20 + ((i * 17) % 60), tool_count: 3 + (i % 5), last_tool: ["read_file", "search_files", "terminal"][i % 3], tokens: 9000 + i * 310, why: statusOf(i) === "failed" ? "Le fichier n'existe plus." : null }));
/** Une dispersion en cours (mode Matrix) : 28 modules lus, la vérification commence. */
export const FAN_RUN = {
  run_id: "fan_demo", title: "Audit de sécurité du dépôt", status: "running", started_at: 0, seconds: 146, input_tokens: 412_000, output_tokens: 38_500, notes: [],
  phases: [
    { name: "Lecture", agents: fanAgents(Array.from({ length: 28 }, (_, i) => `crates/${["server", "store", "tools", "core"][i % 4]}/src/${["auth", "sessions", "fs", "agent", "rest", "gateway", "config"][i % 7]}.rs`), (i) => (i === 11 ? "failed" : "completed")) },
    { name: "Vérification", agents: fanAgents(["Jeton relu sans expiration", "Chemin hors des racines", "Requête SQL assemblée", "Secret dans un journal", "Course sur le verrou", "Entrée non bornée", "Redirection ouverte", "Droits du fichier créé", "Cookie sans attribut", "Délai absent"], (i) => (i < 3 ? "completed" : i < 9 ? "running" : "queued")) },
    { name: "Synthèse", agents: [] },
  ],
};

/** Le mode Matrix demande les outils, que la démo n'a pas : on répond à sa place (réglage, exécution en cours). `run` : l'exécution montrée. */
export async function fakeFan(context, run) {
  await context.route("**/api/model/options*", async (route) => {
    const r = await route.fetch();
    await route.fulfill({ json: { ...(await r.json()), fan_out: { concurrency: 6, max_agents: 60 } } });
  });
  await context.routeWebSocket(/\/api\/ws/, (ws) => {
    const server = ws.connectToServer();
    server.onMessage((m) => ws.send(m));
    ws.onMessage((m) => {
      let req;
      try { req = JSON.parse(String(m)); } catch { return server.send(m); }
      if (req.method !== "fan_out.list") return server.send(m);
      ws.send(JSON.stringify({ jsonrpc: "2.0", id: req.id, result: { runs: run ? [run] : [] } }));
    });
  });
}

/** La démo n'a pas de service de partage : on répond à sa place (deux dossiers, des droits différents). */
async function fakeShares(context) {
  const result = { enabled: true, path: "/home/camille/neo-share", folders: [{ name: "site-vitrine", agents: { default: "rw", coder: "ro" } }, { name: "comptabilite", agents: {} }] };
  await context.routeWebSocket(/\/api\/ws/, (ws) => {
    const server = ws.connectToServer();
    server.onMessage((m) => ws.send(m));
    ws.onMessage((m) => {
      let req;
      try { req = JSON.parse(String(m)); } catch { return server.send(m); }
      if (req.method !== "share.list") return server.send(m);
      ws.send(JSON.stringify({ jsonrpc: "2.0", id: req.id, result }));
    });
  });
}

export const VIEWPORT = { width: 1280, height: 800 };
/** Facteur de pixels : 1 garde les images légères (le dépôt les versionne) ; 2 pour une netteté « rétine ». */
export const SCALE = 1;

const openSession = (title, text) => async ({ page }) => {
  await page.locator(".sessions .session-pick", { hasText: title }).first().click();
  await page.waitForSelector(`.transcript :text("${text}")`, { timeout: 20_000 });
};

/** Pose la même question aux trois modèles, et attend leurs réponses. */
const compareModels = async (page) => {
  await page.locator(".plus-btn").first().click();
  await page.getByRole("menuitem", { name: /Comparer des modèles/ }).click();
  await page.getByRole("button", { name: "Un troisième" }).click();
  await page.locator("textarea").first().fill("Les dernières commandes d'un client mettent 8 secondes à sortir d'une table de 40 millions de lignes. Quel index créer ?");
  await page.getByRole("button", { name: "Envoyer", exact: true }).click();
  await page.waitForFunction(() => document.querySelectorAll(".cmp-col footer").length === 3, null, { timeout: 30_000 });
};

/** Ouvre « Partager un lien » dans la conversation affichée, et crée un lien d'une semaine. */
const shareLink = async (page) => {
  await page.getByRole("button", { name: "Actions de la conversation" }).click();
  await page.getByRole("menuitem", { name: "Partager un lien" }).click();
  await page.getByRole("button", { name: "Créer le lien" }).click();
  await page.waitForSelector(".share-list li");
};

/** Un micro qui n'entend rien, et un serveur qui sait transcrire et parler : la conversation vocale attend. */
const quietMic = async ({ context }) => {
  await context.route("**/api/audio/voice-config", (r) => r.fulfill({ json: { ok: true, stt_ready: true, tts_ready: true } }));
  await context.addInitScript(() => {
    navigator.mediaDevices.getUserMedia = async () => new AudioContext().createMediaStreamDestination().stream;
  });
};

/** La demande qui mène l'agent dans le tableur, l'accord pour le fichier, puis pour son bureau. */
const askForTotal = async (page) => {
  await page.locator("textarea").first().fill("Ouvre ventes.csv dans le tableur et ajoute une ligne de total en gras");
  await page.locator("button.send").click();
  for (const what of ["ventes.csv", "computer:"]) {
    const card = page.locator(".card.approval", { hasText: what }).first();
    await card.waitFor({ timeout: 30_000 });
    await page.waitForTimeout(900); // une carte ignore un clic arrivé trop vite
    await card.locator(".btn", { hasText: "Pour la session" }).click();
  }
};

/** La personne montre une tâche dans un tableur vide : deux titres en gras, puis un texte qui ressemble à un mot de passe. */
const showTask = async (page) => {
  await page.locator("[data-tour=plus-menu]").first().click();
  await page.getByText("Montrer une tâche").click();
  await page.locator(".screen-apps .btn").first().click({ timeout: 30_000 });
  await page.waitForSelector(".screen-view.mine img", { timeout: 60_000 });
  await page.waitForTimeout(4000); // le tableur finit de s'ouvrir
  const on = async (x, y, clickCount = 1) => {
    const b = await page.locator(".screen-view").boundingBox();
    await page.mouse.click(b.x + (b.width * x) / 1280, b.y + (b.height * y) / 800, { clickCount });
    await page.waitForTimeout(700);
  };
  await on(160, 300);
  for (const word of ["Produit", "Ventes", "Tr0ub4dor&3"]) {
    await page.keyboard.type(word, { delay: 30 });
    await page.keyboard.press("Tab");
    await page.waitForTimeout(700);
  }
  await on(400, 400);
  await page.getByRole("button", { name: "J'ai fini" }).click();
  await page.waitForSelector(".demo-steps li");
};

const tab = (name) => async ({ page }) => {
  await page.getByRole("tab", { name }).click().catch(() => page.getByText(name, { exact: true }).first().click());
};

/** Ouvre le bouton « Avancé » d'un onglet entier (les cartes qu'on règle rarement). */
const more = async (page) => {
  const toggle = page.locator(".stack-lg > .cfg-adv > .cfg-adv-toggle");
  await toggle.waitFor({ timeout: 20_000 });
  if ((await toggle.getAttribute("aria-expanded")) !== "true") await toggle.click();
};

/** Active ou désactive un plugin depuis la page (même chemin que le bouton des Réglages), puis relit les mods. */
const setPlugin = (name, on) => ({ page }) =>
  page.evaluate(async ([n, enable]) => {
    const t = await (await fetch("/auth/web/session", { method: "POST", headers: { "X-Neo-Web": "1" } })).json();
    const r = await fetch(`/api/dashboard/agent-plugins/${n}/${enable ? "enable" : "disable"}`, { method: "POST", headers: { Authorization: `Bearer ${t.access_token}`, "Content-Type": "application/json" }, body: "{}" });
    if (!r.ok) throw new Error(`plugin ${n} : HTTP ${r.status}`);
    window.dispatchEvent(new Event("neo:mods"));
  }, [name, on]);

/** Remplace `rollback.*` (le démon d'instantanés n'existe pas dans la démo) par des réponses fixes ; le reste passe au serveur. */
const fakeRollback = (checkpoints, diffs) => async ({ context }) => {
  await context.routeWebSocket(/\/api\/ws/, (ws) => {
    const server = ws.connectToServer();
    server.onMessage((m) => ws.send(m));
    ws.onMessage((m) => {
      let req;
      try { req = JSON.parse(String(m)); } catch { return server.send(m); }
      const reply = (result) => ws.send(JSON.stringify({ jsonrpc: "2.0", id: req.id, result }));
      if (req.method === "rollback.list") return reply({ enabled: true, checkpoints });
      if (req.method === "rollback.diff") return reply({ stat: "2 insertion(s)(+), 1 deletion(s)(-)", diff: diffs[req.params?.hash] ?? "" });
      server.send(m);
    });
  });
};

/** Une carte d'approbation qui propose une règle, posée dans la conversation dès qu'elle s'ouvre (la démo n'a pas de shell). */
const fakeApproval = () => async ({ context }) => {
  await context.routeWebSocket(/\/api\/ws/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage((m) => server.send(m));
    server.onMessage((m) => {
      ws.send(m);
      let r;
      try { r = JSON.parse(String(m)); } catch { return; }
      if (!r.result?.resumed) return;
      ws.send(JSON.stringify({ jsonrpc: "2.0", id: "srq-0123456789ab", method: "approval", params: {
        session_id: r.result.session_id, command: "cargo test verrou", pattern_key: "shell_exec:cargo test verrou", description: "Run this shell command in the session workspace",
        request_id: "demo", timeout_s: 300, choices: ["once", "session", "always", "deny"], rule: { command: "cargo test …", times: 3 },
      } }));
    });
  });
};

/** Le dernier tour coupé par un redémarrage, tel que `session.resume` le rend (données fictives). */
const fakeInterrupted = () => async ({ context }) => {
  await context.routeWebSocket(/\/api\/ws/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage((m) => server.send(m));
    server.onMessage((m) => {
      let r;
      try { r = JSON.parse(String(m)); } catch { return ws.send(m); }
      if (!r.result?.resumed) return ws.send(m);
      const step = (n, tool, status, read_only = false) => ({ step: n, call_id: `c${n}`, tool, status, read_only, note: null });
      ws.send(JSON.stringify({ ...r, result: { ...r.result, interrupted_run: { run_id: "demo", status: "needs_reconciliation", resumable: true, steps: [
        step(1, "read_file", "succeeded", true), step(2, "shell_exec", "unknown_outcome"), step(3, "write_file", "not_run"),
      ] } } }));
    });
  });
};

/** Trois clés d'API : la clé affichée est fixe, pour que l'image ne change pas d'une génération à l'autre. */
async function fakeApiKeys(context) {
  const day = 86_400;
  const now = Math.floor(Date.now() / 1000);
  const key = (id, name, agents, more) => ({ id, name, agents, wait_cards: false, memory: false, created_at: now - 20 * day, expires_at: null, last_used_at: null, ...more });
  const keys = [key("k2", "Éditeur de code", ["coder"], { wait_cards: true, expires_at: now + 70 * day - 60, last_used_at: now - 7200 }), key("k3", "Script du matin", ["veille"], { memory: true })];
  await context.route(/\/api\/api-keys$/, async (route) => {
    if (route.request().method() !== "POST") return route.fulfill({ json: { enabled: true, keys } });
    const body = route.request().postDataJSON();
    keys.unshift(key("k1", body.name, body.agents, { created_at: now, expires_at: now + 90 * day }));
    await route.fulfill({ json: { key: "sk-neo-3f9a1c7e5b2d8f04a6c1e9b7d3f5a2c8e4b6d0f1a3c5e7b9", row: keys[0] } });
  });
}

/** Réglages › Intégrations : une clé d'API est créée, puis le formulaire s'ouvre pour la suivante. */
async function newApiKey(page, t = { panel: "Clés d'API", add: "Nouvelle clé", name: "Nom de la clé", named: "Messagerie de l'équipe", make: "Créer la clé", copy: "Copiez la clé" }) {
  await page.getByRole("tab", { name: "Intégrations" }).click();
  const panel = page.getByRole("region", { name: t.panel });
  await panel.getByRole("button", { name: t.add }).click();
  await panel.getByLabel(t.name).fill(t.named);
  await panel.getByRole("checkbox").first().check();
  await panel.getByRole("button", { name: t.make }).click();
  await panel.getByText(t.copy).waitFor();
  await panel.getByRole("button", { name: t.add }).click();
  // Le port du serveur de démonstration change à chaque fois.
  await panel.locator("p code").first().evaluate((el) => void (el.textContent = "https://neo.example.com/v1"));
  await panel.evaluate((el) => el.scrollIntoView({ block: "start" }));
}

/** Slack et Teams : le vrai état du serveur (rien de relié), ou les deux connectés ; l'adresse ne change pas d'une fois à l'autre. */
const fakeChatSetup = (context, on) =>
  context.route(/\/api\/chat\/setup$/, async (route) => {
    const v = await (await route.fetch()).json();
    v.public_url = "https://neo.example.com";
    v.vault = true;
    if (on) {
      for (const p of [v.slack, v.teams]) Object.assign(p, { enabled: true, running: true, connected: true, pending: false, secrets: p.secrets.map((s) => ({ ...s, set: true })) });
      v.teams.heard_at = Math.floor(Date.now() / 1000) - 540;
    }
    return route.fulfill({ json: v });
  });

/** Slack et Teams : un compte lié, et un autre qui vient d'envoyer son code. */
const fakeChatAccounts = async (context) => {
  await fakeChatSetup(context, true);
  await context.route(/\/api\/chat\/accounts$/, (route) => {
    const now = Math.floor(Date.now() / 1000);
    return route.fulfill({
      json: {
        platforms: [{ name: "slack", open: true, connected: true }, { name: "teams", open: true, connected: true }],
        accounts: [{ id: "a1", platform: "teams", name: "Camille Martin", account: "9f1c2b7e", created_at: now - 12 * 86_400 }],
        waiting: [{ id: "a2", platform: "slack", name: "Camille Martin", account: "U07A2BC3D4E", expires_at: now + 500 }],
      },
    });
  });
};

/** La recherche par le sens, allumée avec un modèle local, pendant que l'index se fait. */
const fakeSemantic = (context) =>
  context.route(/\/api\/semantic$/, (route) =>
    route.fulfill({
      json: {
        enabled: true, model: "bge-m3", host: "127.0.0.1", local: true, paused: false, working: true,
        documents: 412, passages: 3187, bytes: 3_290_000, waiting: 36, budget_reached: false,
        tokens_today: 418_000, max_tokens_per_day: 5_000_000, problem: null,
        provider: "local", left_out: 9, looked_at: Math.floor(Date.now() / 1000) - 120,
        scope: { local_only: true, exclude: ["*.csv", "@archives/2019"], exclude_workspaces: [], exclude_marked: ["Confidentiel"] },
      },
    }));

async function semanticPanel(page, tab = "Système", name = "Recherche par le sens") {
  await page.getByRole("tab", { name: tab }).click();
  const panel = page.getByRole("region", { name });
  await panel.waitFor();
  await panel.evaluate((el) => { el.scrollIntoView({ block: "start" }); window.scrollBy(0, -12); });
}

async function chatPanel(page, name = "Slack et Teams") {
  await page.getByRole("tab", { name: "Intégrations" }).click();
  const panel = page.getByRole("region", { name });
  await panel.waitFor();
  await panel.evaluate((el) => el.scrollIntoView({ block: "start" }));
}

/** Un graphe de sous-agents coupé en route, tel que `workflow.list` le rend (données fictives). */
const fakeWorkflow = () => async ({ context }) => {
  const task = (id, needs, status, extra = {}) => ({ id, needs, status, attempts: status === "pending" ? 0 : 1, verified: false, error: null, ...extra });
  await context.routeWebSocket(/\/api\/ws/, (ws) => {
    const server = ws.connectToServer();
    const asked = new Set(), passages = new Set();
    ws.onMessage((m) => {
      try { const q = JSON.parse(String(m)); if (q.method === "workflow.list") asked.add(q.id); if (q.method === "trace.timeline") passages.add(q.id); } catch { /* pas du JSON */ }
      server.send(m);
    });
    server.onMessage((m) => {
      let r;
      try { r = JSON.parse(String(m)); } catch { return ws.send(m); }
      if (passages.delete(r.id)) return ws.send(JSON.stringify({ jsonrpc: r.jsonrpc, id: r.id, result: { timeline: { segments: [
        { kind: "workflow", work_id: "demo", start_us: Date.parse("2026-03-02T09:12:00Z") * 1000, duration_us: null, status: "interrupted", after_restart: false, before: null },
        { kind: "workflow", work_id: "demo", start_us: Date.parse("2026-03-02T09:31:00Z") * 1000, duration_us: 95e6, status: "interrupted", after_restart: true, before: { state: "linked" } },
      ] } } }));
      if (!asked.delete(r.id)) return ws.send(m);
      ws.send(JSON.stringify({ jsonrpc: r.jsonrpc, id: r.id, result: { runs: [
        { run_id: "demo", title: "Préparer la version 2.0", status: "interrupted", seconds: 214, tokens: 48200, note: null, tasks: [
          task("inventaire", [], "completed", { verified: true }),
          task("changelog", ["inventaire"], "completed"),
          task("tests", ["inventaire"], "interrupted"),
          task("annonce", ["changelog", "tests"], "pending"),
        ] },
      ] } }));
    });
  });
};

/** Deux sous-agents au travail et ce qu'a fait le premier, tels que `subagent.tasks` et `subagent.steps` les rendent (données fictives). */
const fakeSubagents = () => async ({ context }) => {
  const task = (subagent_id, goal, status, ago, tool_count, summary = null) => ({ subagent_id, delegation_id: "deleg_demo", task_index: 0, goal, status, tool_count, started_at: Date.now() - ago * 1000, ended_at: status === "running" ? null : Date.now() - 20_000, summary, structured: null, structured_error: null });
  const tasks = [
    task("sa-1", "Trouver pourquoi le test du verrou échoue une fois sur vingt", "running", 74, 4),
    task("sa-2", "Chercher les autres tests qui dépendent de l'heure", "completed", 95, 6, "Deux tests lisent l'horloge."),
  ];
  const tool = (id, name, context, args, result, seconds) => ({ kind: "tool", id, name, context, args, ...(result ? { status: "done", result, seconds } : { status: "running" }) });
  const steps = [
    { kind: "text", text: "Je lis le test, puis je le relance en boucle pour voir l'échec." },
    tool("t1", "read_file", "src/lock.rs", { path: "src/lock.rs" }, { output: "1|pub fn acquire(&self) -> Guard {\n2|    while self.held.load(Relaxed) {}\n3|    self.held.store(true, Relaxed);\n4|    Guard(self)\n5|}" }, 0.1),
    tool("t2", "shell_exec", "cargo test lock -- --test-threads=8", { command: "cargo test lock -- --test-threads=8", timeout_s: 120 }, { output: "running 3 tests\ntest lock::fairness ... ok\ntest lock::reentry ... ok\ntest lock::two_holders ... FAILED", exit_code: 101 }, 12.4),
    { kind: "text", text: "Deux fils passent ensemble : la lecture et l'écriture du drapeau sont séparées." },
    tool("t3", "search_files", "Relaxed", { pattern: "Relaxed", path: "src" }, { output: "src/lock.rs\n  2: while self.held.load(Relaxed) {}\n  3: self.held.store(true, Relaxed);" }, 0.2),
    tool("t4", "shell_exec", "cargo test lock -- --test-threads=1", { command: "cargo test lock -- --test-threads=1" }),
  ];
  const answers = { "subagent.tasks": () => ({ tasks }), "subagent.steps": () => ({ found: true, task: tasks[0], epoch: "1", from: 0, total: steps.length, steps }) };
  await context.routeWebSocket(/\/api\/ws/, (ws) => {
    const server = ws.connectToServer();
    const asked = new Map();
    ws.onMessage((m) => {
      try { const q = JSON.parse(String(m)); if (answers[q.method]) asked.set(q.id, q.method); } catch { /* pas du JSON */ }
      server.send(m);
    });
    server.onMessage((m) => {
      let r;
      try { r = JSON.parse(String(m)); } catch { return ws.send(m); }
      const method = asked.get(r.id);
      if (!method) return ws.send(m);
      asked.delete(r.id);
      ws.send(JSON.stringify({ jsonrpc: r.jsonrpc, id: r.id, result: answers[method]() }));
    });
  });
};

/** Un bureau au travail : la démo n'a ni outils ni tours longs, la liste des tours en cours est donc écrite ici. */
const fakeOffice = () => async ({ context }) => {
  const at = Date.now() / 1000;
  const turn = (key, profile, title, ago, extra = {}) => ({ session_key: key, profile, title, status: "running", started_at: at - ago, ...extra });
  const agents = [["default", "Neo"], ["redaction", "Rédaction"], ["developpeur", "Développeur"], ["veille", "Veille"], ["comptes", "Comptes"], ["support", "Support"]];
  await context.route(/\/api\/profiles$/, (route) => route.fulfill({ json: { profiles: agents.map(([name, display_name]) => ({ name, display_name, is_default: name === "default" })) } }));
  await context.routeWebSocket(/\/api\/ws/, (ws) => {
    const server = ws.connectToServer();
    const asked = new Set();
    ws.onMessage((m) => {
      try { const q = JSON.parse(String(m)); if (q.method === "session.active_list") asked.add(q.id); } catch { /* pas du JSON */ }
      server.send(m);
    });
    server.onMessage((m) => {
      let r;
      try { r = JSON.parse(String(m)); } catch { return ws.send(m); }
      if (!asked.delete(r.id)) return ws.send(m);
      ws.send(JSON.stringify({ ...r, result: { sessions: [
        turn("a", "developpeur", "Refonte du tunnel de commande", 312, { tool: "shell_exec", helpers: 3 }),
        turn("b", "redaction", "Newsletter de décembre", 48, { tool: "write_file" }),
        turn("c", "veille", "Veille des dépendances", 95, { tool: "web_search" }),
        turn("d", "comptes", "Rapprocher les factures", 130, { status: "waiting", waiting_for: "approval" }),
      ] } }));
    });
  });
};

/** Une interview préparée par l'agent, à la fin de la conversation ouverte (la démo n'a pas d'outils). */
const INTERVIEW = { id: "5d0c8a71", title: "Refonte du site : vos priorités", who: "Léa" };
const INTERVIEW_LINK = `/interview/#${INTERVIEW.id}.nhk_${"5e".repeat(32)}`;
const fakeInterview = () => async ({ context }) => {
  const at = Math.floor(Date.now() / 1000);
  await context.route(/\/api\/sessions\/[^/]+\/interviews$/, (route) => route.fulfill({ json: { interviews: [
    { ...INTERVIEW, created_at: at - 3600, opened_at: at - 1500, answered_at: null, expires_at: at + 6 * 86400, path: INTERVIEW_LINK },
  ] } }));
  await context.routeWebSocket(/\/api\/ws/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage((m) => server.send(m));
    server.onMessage((m) => {
      let r;
      try { r = JSON.parse(String(m)); } catch { return ws.send(m); }
      if (!r.result?.resumed || !Array.isArray(r.result.messages)) return ws.send(m);
      r.result.messages.push(
        { role: "user", text: "Demande à Léa ses priorités pour la refonte du site, elle n'a pas de compte." },
        { role: "tool", name: "tool_call", tool_call_id: "demo", args: {}, result: JSON.stringify({ ok: true, interview: INTERVIEW }) },
        { role: "assistant", text: "J'ai préparé quatre questions pour Léa. Envoyez-lui le lien ; je reprendrai quand elle aura répondu." },
      );
      ws.send(JSON.stringify(r));
    });
  });
};
/** La page que Léa ouvre. */
const fakeInterviewPage = () => async ({ context }) => {
  await context.route(/\/api\/interviews\//, (route) => route.fulfill({ json: {
    answered: false, title: INTERVIEW.title, who: INTERVIEW.who, intro: "Quatre questions courtes pour préparer la première maquette.", expires_at: Math.floor(Date.now() / 1000) + 6 * 86400,
    questions: [
      { question: "Que doit-on pouvoir faire dès la page d'accueil ?", choices: ["Commander", "Prendre rendez-vous", "Trouver l'adresse"], many: true },
      { question: "Le ton du site ?", choices: ["Chaleureux", "Sobre"], many: false },
      { question: "Un site que vous aimez, et pourquoi ?", choices: [], many: false },
      { question: "Quand doit-il être en ligne ?", choices: [], many: false },
    ],
  } }));
};

/** Répond à `GET /api/analytics/cost` par des dépenses fixes : la démo n'a ni prix de modèle ni registre quotidien. */
const fakeCost = (payload) => async ({ context }) => {
  await context.route("**/api/analytics/cost*", (route) => route.fulfill({ json: payload }));
};

/** Le bilan d'un mois de travail : la démo n'a qu'un jour d'usage. */
const fakeMonth = () => async ({ context }) => {
  const conv = (id, title, model, usd) => ({ id, title, model, usd });
  await context.route("**/api/analytics/month*", (route) => route.fulfill({ json: {
    month: "2026-11", partial: false, total_usd: 41.86, previous_usd: 37.4,
    by_model: [{ model: "claude-opus", usd: 29.12 }, { model: "claude-sonnet", usd: 10.35 }, { model: "deepseek", usd: 2.39 }],
    unpriced: [],
    conversations: [conv("a", "Migration de la base vers PostgreSQL", "claude-opus", 8.42), conv("b", "Refonte du tunnel de commande", "claude-opus", 6.1), conv("c", "Audit des dépendances", "claude-sonnet", 3.75)],
    savings: [{ from: "claude-opus", to: "deepseek", conversations: 34, usd: 6.18, would_usd: 0.31, examples: [conv("d", "Reformuler un e-mail au transporteur", "claude-opus", 0.41)] }],
  } }));
};

/** La démo n'a pas de provider OpenRouter : on en ajoute un à la liste des providers et on répond aux listes de modèles qui ne sont pas de chat (décisions, images, vidéos, transcription, voix). */
const fakeOpenRouter = () => async ({ context }) => {
  await context.route("**/api/model/options*", async (route) => {
    const res = await route.fetch();
    const body = await res.json();
    body.providers = [...(body.providers ?? []), { slug: "openrouter", name: "openrouter", is_current: false, authenticated: true, api_url: "https://openrouter.ai/api/v1", models: ["flux", "whisper", "parler-tts", "veo"], model_details: [
      { alias: "flux", id: "black-forest-labs/flux-3-1-image", output: "image", context_window: 0, supports_vision: false, supports_tools: false, supports_reasoning: false, fast: false },
      { alias: "whisper", id: "openai/whisper-large-v3-turbo", output: "transcription", context_window: 0, supports_vision: false, supports_tools: false, supports_reasoning: false, fast: false },
      { alias: "parler-tts", id: "assemblyai/assemblyai-tts-1-1", output: "speech", context_window: 0, supports_vision: false, supports_tools: false, supports_reasoning: false, fast: false },
      { alias: "veo", id: "google/veo-3.1-fast", output: "video", context_window: 0, supports_vision: false, supports_tools: false, supports_reasoning: false, fast: false },
    ] }];
    await route.fulfill({ response: res, json: body });
  });
  const m = (id, price, usage, out) => ({ id, name: id, usage, context_source: "unknown", price_input: price, price_output: 0, input_modalities: ["text"], output_modalities: [out], declared: false, alias: null });
  const lists = {
    decisions: [m("typesafe/jev-1.13", 0.042, "other", "decisions"), m("typesafe/jev-1.14", 0.042, "other", "decisions"), m("typesafe/jev-1.16", 0.021, "other", "decisions"), m("google/gemini-decision-2", 0.1, "other", "decisions")],
    image: [m("black-forest-labs/flux-3-1-image", 0.04, "image", "image"), m("recraft/recraft-v4.1-flash-v2", 0.02, "image", "image")],
    transcription: [m("cohere/transcribe-2", 0.006, "audio", "transcription"), m("cohere/transcribe-2-nano", 0.002, "audio", "transcription")],
    video: [m("google/veo-3.1-fast", 0.15, "video", "video"), m("bytedance/seedance-2.0", 0.1, "video", "video")],
    speech: [m("assemblyai/assemblyai-tts-1-1", 0.015, "audio", "speech"), m("qwen/qwen-audio-3.1-tts-next", 0.01, "audio", "speech")],
  };
  await context.route("**/api/model/catalog?*output=*", (route) => {
    const q = new URL(route.request().url()).searchParams;
    const output = q.get("output");
    // Seul le faux OpenRouter publie ces modèles : un autre provider de la démo n'en a aucun.
    const models = q.get("provider") === "openrouter" ? (lists[output] ?? []) : [];
    return route.fulfill({ json: { provider: "openrouter", kind: "openai", format: output, manual: false, total: models.length, truncated: false, models } });
  });
};

/** La démo ne déclare que le modèle principal : on ajoute à la liste un modèle déclaré, avec un nom affiché, pour montrer « Modifier ». */
const fakeDeclaredModel = () => async ({ context }) => {
  await context.route("**/api/model/options*", async (route) => {
    const res = await route.fetch();
    const body = await res.json();
    body.providers = [...(body.providers ?? []), { slug: "anthropic", name: "anthropic", is_current: false, authenticated: true, api_url: "https://api.anthropic.com/v1", models: ["claude-sonnet-5-5"], model_details: [
      { alias: "claude", label: "Claude Sonnet (rédaction)", id: "claude-sonnet-5-5", context_window: 200000, max_output_tokens: 16000, supports_vision: true, supports_tools: true, supports_reasoning: true, fast: false, price_input: 3, price_output: 15, output: "chat", matrix: null },
    ] }];
    await route.fulfill({ response: res, json: body });
  });
};

/** La démo n'a pas de serveur MCP (il faudrait le démon des outils) : les deux routes de l'écran répondent par des données fixes. */
/** `oauth` : un serveur `auth: oauth` de plus, et son parcours d'autorisation (l'état « approuvé » vient après `approveAfter` interrogations). */
export const fakeMcp = (oauth = false, approveAfter = Infinity, base = "https://neo.exemple.fr") => async ({ context }) => {
  let signedIn = false, polls = 0, client = null;
  if (oauth) {
    const settings = () => ({ available: true, redirect_base: base, callback_url: base ? `${base}/api/mcp/oauth/callback` : null });
    await context.route("**/api/mcp/oauth/settings", async (route) => {
      if (route.request().method() === "PUT") { const b = route.request().postDataJSON().redirect_base; base = b ? String(b).trim().replace(/\/+$/, "") : null; }
      return route.fulfill({ json: settings() });
    });
    await context.route("**/api/mcp/servers/notion/auth", (route) => {
      if (route.request().method() === "DELETE") { signedIn = false; return route.fulfill({ json: { ok: true, name: "notion" } }); }
      polls = 0;
      if (!base) return route.fulfill({ status: 502, json: { detail: "mcp.oauth.redirect_base is not set (a human declares it in config.yaml or in the MCP settings)" } });
      return route.fulfill({ json: { flow_id: "flow_demo", session_id: "flow_demo", server: "notion", status: "authorization_required", auth_url: "https://mcp.notion.com/authorize?state=demo", expires_in: 600 } });
    });
    await context.route("**/api/mcp/oauth/flows/flow_demo", (route) => {
      if (route.request().method() === "DELETE") return route.fulfill({ json: { ok: true, status: "cancelled" } });
      polls++;
      if (polls > approveAfter) signedIn = true;
      return route.fulfill({ json: { flow_id: "flow_demo", server: "notion", status: signedIn ? "approved" : "authorization_required" } });
    });
    await context.route("https://mcp.notion.com/**", (route) => route.fulfill({ contentType: "text/html", body: "<h1>Autorisation Notion</h1>" }));
    // Le client OAuth propre au serveur (client pré-enregistré / client_credentials) : lu et écrit par l'écran, jamais de secret.
    await context.route("**/api/mcp/servers/notion/oauth", (route) => {
      if (route.request().method() === "PUT") { const c = route.request().postDataJSON().client; client = c ? { ...c, secret_set: false } : null; }
      return route.fulfill({ json: { server: "notion", oauth: true, client } });
    });
  }
  const tool = (name, description, enabled = true) => ({ name, description, enabled });
  const grants = { source: "config", runs: "local", network: false, files: "own_folder", files_read: null, files_write: [], isolation: "full", approval: "ask", credentials: ["CARNET_TOKEN"], oauth: false, elicitation: false, sampling: false, limits: { timeout_s: 60, output_bytes: 51_200, memory_mb: 128, processes: 64 }, tools: [], limited_agents: [{ agent: "coder", tools: ["chercher_contact"] }] };
  await context.route("**/api/mcp/servers", (route) => route.request().method() !== "GET" ? route.continue() : route.fulfill({ json: { servers: [
    { name: "drawio", transport: "http", url: "https://mcp.exemple.fr/mcp", enabled: true, connected: true, health: "healthy", status: "connected", grants: { ...grants, runs: "remote", credentials: ["DRAWIO_TOKEN"], tools: [], limited_agents: [] } },
    { name: "carnet", transport: "stdio", command: "/usr/local/bin/carnet-mcp", enabled: true, connected: false, health: "idle", status: "idle", grants },
    ...(oauth ? [{ name: "notion", transport: "http", url: "https://mcp.notion.com/mcp", enabled: true, connected: signedIn, health: signedIn ? "healthy" : "idle", status: signedIn ? "connected" : "idle", auth: "oauth", needs_auth: !signedIn }] : []),
  ] } }));
  await context.route("**/api/mcp/tools", (route) => route.fulfill({ json: {
    servers: [
      { name: "drawio", include: [], exclude: ["get_drawio_reference"], tools: [
        tool("create_diagram", "Crée un diagramme draw.io à partir de XML."),
        tool("create_semantic_diagram", "Crée un diagramme à partir d'une description structurée."),
        tool("search_shapes", "Cherche des formes dans les bibliothèques draw.io."),
        tool("get_drawio_reference", "Renvoie la référence du format XML.", false),
      ] },
      { name: "carnet", include: [], exclude: [], ask: ["ajouter_contact"], allow: ["chercher_contact"], tools: [
        tool("chercher_contact", "Cherche un contact par nom."),
        tool("ajouter_contact", "Ajoute un contact au carnet."),
      ] },
    ],
    agents: [
      { name: "default", tools: null },
      { name: "coder", tools: ["drawio/*", "carnet/chercher_contact"] },
    ],
  } }));
};

/** Un skill de l'agent que les contrôles retiennent : la liste, son état et son histoire (données fictives). */
async function fakeSkillReview(context) {
  const at = Date.UTC(2026, 10, 3, 9, 40);
  const checks = [{ id: "curl_pipe_shell", blocking: true, file: "SKILL.md", line: 8, message: "downloads a script and runs it directly" }];
  const record = { name: "installer-outils", state: "proposed", version: 2, hash: "b".repeat(64), creator: "agent", model: "demo-rapide", checks, updated_at: at };
  const history = [
    { version: 2, hash: "b".repeat(64), from: null, to: "proposed", actor: "agent", reason: "the checks found: curl_pipe_shell", at, details: {} },
    { version: 1, hash: "a".repeat(64), from: null, to: "active", actor: "agent", reason: "new version", at: at - 86_400_000, details: {} },
  ];
  const skills = [
    { name: "installer-outils", description: "Installer les outils d'un dépôt avant de lancer ses tests", category: "agent", enabled: false, provenance: "agent" },
    { name: "revue-de-code", description: "Relire une pull request : lire le diff, lancer les tests", category: "agent", enabled: true, provenance: "agent" },
  ];
  await context.route("**/api/skills", (route) => route.fulfill({ json: skills }));
  await context.route("**/api/skills/lifecycle", (route) => route.fulfill({ json: [record, { ...record, name: "revue-de-code", state: "active", version: 1, checks: [] }] }));
  await context.route("**/api/skills/lifecycle/detail?**", (route) => route.fulfill({ json: { record, history, fixtures: { cases: 2 } } }));
}

/** Faux serveur pour le panneau Git de Fichiers et les panneaux Skills (propositions, mises à jour, analyse). */
export const fakeGitSkills = async (target) => {
  const json = (route, body) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  await target.route("**/api/fs/roots", (route) => json(route, { roots: [ { name: "projet", mode: "rw", virtual: "/projet" } ] }));
  await target.route("**/api/fs/list**", (route) => json(route, { path: "/projet", entries: [ { name: "src", path: "/projet/src", isDirectory: true }, { name: "README.md", path: "/projet/README.md", isDirectory: false }, { name: "notes.txt", path: "/projet/notes.txt", isDirectory: false } ] }));
  await target.route("**/api/git/**", (route) => {
    const u = new URL(route.request().url());
    const p = u.pathname.replace("/api/git/", "");
    if (p === "status") return json(route, { branch: "feature/recherche", defaultBranch: "main", detached: false, ahead: 2, behind: 0, changed: 3, added: 41, removed: 7, files: [
      { path: "src/lib.rs", staged: false, unstaged: true, untracked: false, conflicted: false },
      { path: "README.md", staged: true, unstaged: false, untracked: false, conflicted: false },
      { path: "notes.txt", staged: false, unstaged: false, untracked: true, conflicted: false } ] });
    if (p === "branches") return json(route, { branches: [ { name: "feature/recherche", checkedOut: true, isDefault: false, isRemote: false }, { name: "main", isDefault: true, isRemote: false }, { name: "origin/main", isDefault: true, isRemote: true } ] });
    if (p === "base-branches") return json(route, { branches: [ { name: "main", isRemote: false, isDefault: true }, { name: "origin/main", isRemote: true, isDefault: true } ] });
    if (p === "worktrees") return json(route, { worktrees: [ { path: "/data/projet", branch: "feature/recherche", isMain: true, detached: false, locked: false }, { path: "/data/projet-hotfix", branch: "hotfix/401", isMain: false, detached: false, locked: false } ] });
    if (p === "review/list") return json(route, { base: "main", files: [ { path: "src/lib.rs", added: 30, removed: 4, status: "M", staged: false }, { path: "docs/recherche.md", added: 11, removed: 0, status: "A", staged: false } ] });
    return json(route, { diff: "@@ -1,2 +1,3 @@\n fn main() {}\n+// recherche\n" });
  });
  await target.route("**/api/skills/proposals**", (route) => route.request().method() !== "GET" ? json(route, { ok: true }) : json(route, { proposals: [
    { id: "p1", created_at: 1766000000, kind: "patch", skill: "revue-de-code", title: "Ajouter une étape de lecture des tests", rationale: "Trois sessions récentes ont oublié de lire les tests avant de commenter.", status: "pending", restorable: false, diff: "--- a/SKILL.md\n+++ b/SKILL.md\n@@ -3,2 +3,3 @@\n Lire le diff.\n+Lire les tests associés.\n" },
    { id: "p2", created_at: 1765900000, kind: "merge", skill: "git-flow", other_skills: ["git-branches"], title: "Fusionner git-flow et git-branches", rationale: "Deux skills au contenu presque identique.", status: "pending", restorable: false } ] }));
  await target.route("**/api/skills/hub/updates**", (route) => json(route, { updates: [ { name: "pdf-tools", identifier: "official/pdf-tools", source: "official" } ] }));
  await target.route("**/api/skills/hub/sources**", (route) => json(route, { sources: [ { id: "official", label: "Registre officiel" } ], index_available: true, featured: [], installed: {} }));
  await target.route("**/api/skills/hub/search**", (route) => json(route, { results: [ { identifier: "official/pdf-tools", name: "pdf-tools", description: "Lire, fusionner et remplir des PDF, avec une description assez longue pour vérifier le retour à la ligne dans la carte.", source: "official", trust_level: "trusted" }, { identifier: "community/csv-clean", name: "csv-clean", description: "Nettoyer des CSV.", source: "community", trust_level: "community" } ] }));
  await target.route("**/api/skills/hub/scan**", (route) => json(route, { verdict: "caution", summary: "1 point à vérifier", policy: "ask", policy_reason: "commande shell", findings: [ { severity: "medium", category: "exec", file: "scripts/run.sh", line: 12, description: "Appelle curl vers un hôte externe." } ] }));
};

/** Données riches pour les outils Kanban : pièces jointes, journal, estimation, diagnostics, workers. */
export const fakeKanbanExtras = async (target) => {
  const json = (route, body) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  await target.route("**/api/plugins/kanban/tasks/*/attachments", (route) => route.request().method() === "GET" ? json(route, { attachments: [
    { id: 1, filename: "cahier-des-charges-recherche-fulltext-v2-final.pdf", content_type: "application/pdf", size: 482113, uploaded_by: "web", created_at: 1766000000 },
    { id: 2, filename: "capture.png", content_type: "image/png", size: 91233, uploaded_by: null, created_at: 1766000100 } ] }) : json(route, { ok: true }));
  await target.route("**/api/plugins/kanban/tasks/*/log**", (route) => json(route, { exists: true, size_bytes: 612, truncated: false, content: "[12:01] agent démarré\n[12:02] lecture de src/lock.rs\n[12:05] 3 tests échouent : lock_timeout, lock_reentrant, lock_poison\n[12:09] correctif proposé, en attente de revue" }));
  await target.route("**/api/plugins/kanban/tasks/*/estimate", (route) => json(route, { ok: true, est_tokens: 48000, complexity: "M", rationale: "Trois fichiers à lire, un correctif ciblé et des tests à relancer.", model: "modèle de démonstration" }));
  await target.route("**/api/plugins/kanban/diagnostics**", (route) => json(route, { count: 2, diagnostics: [
    { task_id: "t1", task_title: "Corriger le test instable", task_status: "blocked", task_assignee: "default", diagnostics: [ { kind: "blocked", severity: "warning", title: "Bloquée depuis 3 jours", detail: "Aucune réponse de l'agent depuis le 16 déc." } ] },
    { task_id: "t2", task_title: "Mettre à jour les dépendances", task_status: "ready", task_assignee: null, diagnostics: [ { kind: "unassigned", severity: "info", title: "Sans agent", detail: "Aucun agent par défaut n'est réglé." } ] } ] }));
  await target.route("**/api/plugins/kanban/workers/active**", (route) => json(route, { count: 1, workers: [ { run_id: 7, task_id: "t3", task_title: "Écrire la page d'accueil avec un titre vraiment très long pour vérifier le retour à la ligne", profile: "default", started_at: Math.floor(Date.now() / 1000) - 600, last_heartbeat_at: Math.floor(Date.now() / 1000) - 20 } ] }));
};

/** Faux soldes de providers pour Réglages → Usage. */
export const fakeBalances = async (target) => {
  await target.route("**/api/provider/balance", (route) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ days: 30, budget: { daily_usd: 5, spent_today_usd: 4.62 }, providers: [
    { name: "openrouter", kind: "openai-compatible", base_url: "https://openrouter.ai/api/v1", status: "ok", error: null, spent_today_usd: 3.1, spent_30d_usd: 41.27, estimated_today_usd: 0, estimated_30d_usd: 0, balances: [
      { currency: "USD", remaining: 18.4, total: 60, used: 41.6, note: "crédits du compte" },
      { currency: "USD", remaining: 6.9, total: 10, used: 3.1, note: "limite de cette clé" } ] },
    { name: "deepseek", kind: "openai-compatible", base_url: "https://api.deepseek.com", status: "ok", error: null, spent_today_usd: 1.52, spent_30d_usd: 12.8, estimated_today_usd: 0, estimated_30d_usd: 2.35, balances: [ { currency: "CNY", remaining: 110, total: null, used: null, note: "dont crédit offert" } ] },
    { name: "moonshot", kind: "openai-compatible", base_url: "https://api.moonshot.ai/v1", status: "error", balances: [], error: "clé refusée ou sans droit de lire le solde", spent_today_usd: 0, spent_30d_usd: 0.4, estimated_today_usd: 0, estimated_30d_usd: 0 },
    { name: "openai", kind: "openai-compatible", base_url: "https://api.openai.com/v1", status: "unsupported", balances: [], error: null, spent_today_usd: 0, spent_30d_usd: 7.05, estimated_today_usd: 0, estimated_30d_usd: 0 },
    { name: "claude-code", kind: "engine-claude-code", base_url: "", status: "na", balances: [], error: null, spent_today_usd: 0, spent_30d_usd: 0, estimated_today_usd: 0, estimated_30d_usd: 0 } ] }) }));
};

/** Le jour UTC d'il y a `n` jours (« 2026-12-10 ») : une date fixe sortirait un jour de la période affichée. */
const daysAgo = (n) => new Date(Date.now() - n * 86_400_000).toISOString().slice(0, 10);

/** Mode Code : choisit un dépôt dans la liste. */
const pickRepo = async (page, repo) => {
  await page.getByRole("button", { name: /^Dépôt/ }).click();
  await page.getByRole("button", { name: new RegExp(repo) }).click();
};
/** Mode Code : ouvre la session qui a des changements à relire. */
const openCode = async (page) => {
  await page.waitForSelector(".code-picks", { timeout: 20_000 });
  await page.getByText("Limite des essais de connexion").first().click();
  await page.waitForSelector(".code-stat", { timeout: 20_000 });
};

export const WEB_SHOTS = [
  { id: "web/chat-home", title: "Chat : premier écran, agent et projet sous le titre, modèle et autonomie sous la zone de saisie", path: "/", waitFor: ".composer, textarea" },
  { id: "web/chat-conversation", title: "Chat : conversation avec réponse en Markdown (tableau, code)", path: "/", prepare: openSession("Architecture du dépôt", "carte du dépôt") },
  { id: "web/chat-tabs", title: "Chat : les dernières conversations ouvertes en onglets, avec leur état", path: "/", prepare: async (ctx) => {
    await openSession("Test instable", "")(ctx).catch(() => undefined);
    await ctx.page.waitForTimeout(800);
    await openSession("Architecture du dépôt", "carte du dépôt")(ctx);
    await ctx.page.waitForSelector(".stabs .stab", { timeout: 10_000 });
  } },
  { id: "web/chat-mentions", title: "Chat : en tapant @, la liste propose les agents et les conversations récentes", path: "/", waitFor: ".composer-bar", prepare: async ({ page }) => {
    await page.locator("textarea").first().fill("Reprends le travail de @");
    await page.waitForSelector(".mention-menu li", { timeout: 10_000 });
  } },
  { id: "web/chat-conversation-light", theme: "light", title: "Chat : conversation, thème clair", path: "/", prepare: openSession("Architecture du dépôt", "carte du dépôt") },
  { id: "web/chat-mobile", title: "Chat sur téléphone", path: "/", viewport: { width: 390, height: 844 }, mobile: true, scale: 2, prepare: async ({ page }) => {
      await page.getByRole("button", { name: "Conversations" }).click().catch(() => undefined);
      await page.locator(".sessions .session-pick", { hasText: "Architecture du dépôt" }).first().click();
      await page.waitForSelector('.transcript :text("carte du dépôt")', { timeout: 20_000 });
    } },
  { id: "web/compare", title: "Comparer des modèles : la même question, trois réponses côte à côte, avec leur durée et leur coût", path: "/", compare: true, waitFor: ".cmp-col footer", prepare: ({ page }) => compareModels(page) },
  { id: "web/compare-mobile", title: "Comparer des modèles, sur téléphone : une réponse par onglet", path: "/", compare: true, viewport: { width: 390, height: 844 }, mobile: true, scale: 2, prepare: async ({ page }) => {
      await compareModels(page);
      await page.getByRole("tab").nth(1).click();
    } },
  { id: "web/share", title: "Partager un lien : la durée, et les liens actifs", path: "/", prepare: async ({ page }) => {
      await openSession("Architecture du dépôt", "carte du dépôt")({ page });
      await shareLink(page);
    }, settleMs: 600 },
  { id: "web/shared-mobile", title: "La page d'un lien partagé, sur téléphone : la conversation à lire, sans compte", path: "/", viewport: { width: 390, height: 844 }, mobile: true, scale: 2, prepare: async ({ page, stack }) => {
      await page.getByRole("button", { name: "Conversations" }).click().catch(() => undefined);
      await openSession("Architecture du dépôt", "carte du dépôt")({ page });
      const made = page.waitForResponse((r) => /\/shares$/.test(r.url()) && r.request().method() === "POST");
      await shareLink(page);
      const { path } = await (await made).json();
      await page.goto(`${stack.origin}${path}`);
      await page.waitForSelector(".shared .msg.assistant");
    }, settleMs: 600 },
  { id: "web/search-everywhere", title: "Chercher partout : un mot trouvé dans les conversations et les tâches", path: "/today/", viewport: { width: 1280, height: 720 }, prepare: async ({ page }) => {
      await page.getByRole("button", { name: /^Rechercher/ }).first().click();
      await page.locator(".pal input").fill("verrou");
      await page.waitForSelector(".pal-snippet mark");
      await page.waitForSelector(".pal-busy", { state: "detached" });
    }, settleMs: 600 },
  { id: "web/offline-mobile", title: "Sans réseau : les dernières conversations, gardées sur le téléphone", path: "/settings/?tab=appearance", viewport: { width: 390, height: 844 }, mobile: true, scale: 2, prepare: async ({ page }) => {
      await page.getByRole("switch", { name: "Lecture hors connexion" }).click();
      await page.getByText("À jour").waitFor();
      await page.context().setOffline(true);
      await page.goto(new URL("/", page.url()).href);
      await page.getByRole("button", { name: "Réessayer" }).waitFor();
    }, settleMs: 600 },
  { id: "web/voice-mobile", title: "Conversation vocale, sur téléphone", path: "/", viewport: { width: 390, height: 844 }, mobile: true, scale: 2, before: quietMic, prepare: async ({ page }) => {
      await page.getByRole("button", { name: "Conversations" }).click().catch(() => undefined);
      await openSession("Architecture du dépôt", "carte du dépôt")({ page });
      await page.getByRole("button", { name: "Conversation vocale" }).click();
      await page.waitForSelector(".voice-orb.listening");
    }, settleMs: 600 },
  { id: "web/chat-mobile-plus", title: "Chat sur téléphone : le menu « + » propose l'appareil photo, la photothèque et les fichiers", path: "/", viewport: { width: 390, height: 844 }, mobile: true, scale: 2, waitFor: ".composer-bar", prepare: async ({ page }) => {
      await page.locator(".plus-btn").first().click();
      await page.waitForSelector(".plus-menu");
    } },
  { id: "web/chat-mobile-settings", title: "Chat sur téléphone : les réglages du modèle sur toute la largeur, au-dessus de la saisie", path: "/", viewport: { width: 390, height: 844 }, mobile: true, scale: 2, waitFor: ".composer-bar", prepare: async ({ page }) => {
      await page.locator(".model-pill").first().click();
      await page.waitForSelector(".model-menu");
    } },
  { id: "web/computer", screen: true, needs: "/usr/bin/soffice", title: "L'écran de l'agent, en direct à côté de la conversation : il complète un tableau dans un vrai tableur", path: "/", viewport: { width: 1440, height: 860 }, rail: "collapsed", prepare: async ({ page }) => {
    await askForTotal(page);
    await page.waitForSelector(".transcript :text('13 850')", { timeout: 60_000 });
    await page.waitForSelector(".screen-view img");
  }, settleMs: 3000, after: async ({ page }) => {
    // Le même fichier est rouvert par la capture suivante : ce bureau doit être fermé.
    await page.getByRole("button", { name: "Fermer l'écran" }).click();
    await page.waitForSelector(".screen-none");
  } },
  { id: "web/computer-control", screen: true, needs: "/usr/bin/soffice", title: "L'écran de l'agent sur téléphone, la souris et le clavier repris par la personne", path: "/", viewport: { width: 390, height: 844 }, mobile: true, scale: 2, prepare: async ({ page }) => {
    await askForTotal(page);
    await page.waitForSelector(".transcript :text('13 850')", { timeout: 60_000 });
    await page.getByRole("button", { name: "Écran de l'agent" }).click();
    await page.waitForSelector(".screen-view img");
    await page.getByRole("button", { name: "Prendre la main" }).click();
    await page.waitForSelector(".screen-type");
  }, settleMs: 1500 },
  { id: "web/computer-demo", screen: true, needs: "/usr/bin/soffice", title: "L'écran de l'agent : les gestes que la personne vient de montrer, à relire avant d'en faire un skill", path: "/", viewport: { width: 1440, height: 1000 }, rail: "collapsed", prepare: async ({ page }) => {
    await showTask(page);
    await page.locator(".demo-goal textarea").fill("Préparer l'en-tête du tableau des ventes du mois");
  }, settleMs: 800, after: async ({ page }) => {
    await page.getByRole("button", { name: "Abandonner" }).click();
    await page.getByRole("button", { name: "Fermer l'écran" }).click();
    await page.waitForSelector(".screen-apps");
  } },
  { id: "web/code", code: true, title: "Code : les sessions en cours, et le choix de l'environnement, du dépôt et de la branche au-dessus de la saisie", path: "/code/", waitFor: ".code-picks", prepare: async ({ page }) => {
    await pickRepo(page, "atelier/boutique");
    await page.locator("textarea").first().fill("Affiche le total du panier TTC");
  } },
  { id: "web/code-session", code: true, title: "Code : une session, son dépôt et sa branche, les changements à relire, le push et la pull request", path: "/code/", prepare: async ({ page }) => {
    await openCode(page);
    await page.locator("button.code-stat").click();
    await page.locator(".code-changes .tsum-file", { hasText: "connexion" }).first().click();
  }, settleMs: 1200 },
  { id: "web/code-watch", code: true, title: "Code : une PR suivie, l'agent a corrigé un contrôle en échec et répondu à une relecture", path: "/code/", prepare: async ({ page }) => {
    await page.waitForSelector(".code-picks", { timeout: 20_000 });
    await page.getByText("Trop de demandes sur l'API").first().click();
    await page.waitForSelector(".code-watch", { timeout: 20_000 });
  }, settleMs: 1200 },
  { id: "web/code-gitlab", code: true, title: "Code : une session sur un projet GitLab, sa merge request ouverte et suivie", path: "/code/", prepare: async ({ page }) => {
    await page.waitForSelector(".code-picks", { timeout: 20_000 });
    await page.getByText("Connexion des livreurs").first().click();
    await page.waitForSelector(".code-watch", { timeout: 20_000 });
  }, settleMs: 1200 },
  { id: "web/code-review", code: true, title: "Code : la relecture de la PR d'une collègue, le brouillon des commentaires avant l'envoi", path: "/code/", prepare: async ({ page }) => {
    await page.waitForSelector(".code-picks", { timeout: 20_000 });
    await page.getByText("Applique le code promo").first().click();
    await page.getByRole("button", { name: "Voir 2 commentaires" }).click();
    await page.waitForSelector(".review-note");
  }, settleMs: 1000 },
  { id: "web/code-issues", code: true, title: "Code : les issues confiées à Neo par une étiquette, et la session et la PR de chacune", path: "/code/", waitFor: ".code-issues", prepare: async ({ page }) => {
    await page.getByText("Confier des issues à Neo").click();
    await page.waitForSelector(".issue-list li");
  } },
  { id: "web/code-environment-light", code: true, theme: "light", title: "Code : l'environnement, seul élément gardé d'une session à l'autre (réseau, variables et secrets, script), thème clair", path: "/code/", waitFor: ".code-picks", prepare: async ({ page }) => {
    await page.getByRole("button", { name: /^Environnement/ }).click();
    await page.getByRole("button", { name: /Nouvel environnement/ }).click();
    await page.getByRole("textbox", { name: "Nom", exact: true }).fill("Boutique");
    await page.getByRole("radio", { name: "Liste d'hôtes" }).click();
    await page.getByLabel("Hôtes autorisés").fill("@npm\napi.exemple.fr");
    for (const [i, key, value, secret] of [[0, "NODE_ENV", "test"], [1, "CLE_PAIEMENT", "demo-secret-123", true]]) {
      await page.getByRole("button", { name: "Ajouter une variable" }).click();
      const row = page.locator(".var-row").nth(i);
      await row.locator(".var-key").fill(key);
      await row.locator(".var-value").fill(value);
      if (secret) await row.getByLabel("Secret").check();
    }
    await page.getByRole("textbox", { name: "Script de préparation" }).fill("npm ci");
  } },
  { id: "web/code-mobile", code: true, title: "Code sur téléphone : la session, sa branche et ses changements", path: "/code/", viewport: { width: 390, height: 844 }, mobile: true, scale: 2, prepare: ({ page }) => openCode(page), settleMs: 1200 },
  { id: "web/artifacts", title: "Artefacts : les livrables de l'agent en table, et une page HTML ouverte dans son cadre isolé, avec ses versions", path: "/artifacts/?id=art_5f1c2a9e0b7d4c31",
    before: fakeArtifacts(), waitFor: ".art-frame", settleMs: 900 },
  { id: "web/artifacts-live", title: "Artefacts : une page vivante, dont neo tient les chiffres à jour sans appeler de modèle", path: "/artifacts/?id=art_3e8d70b1a6f2c945",
    before: fakeArtifacts({ live: true }), waitFor: ".art-live", settleMs: 900 },
  { id: "web/artifacts-info", title: "Artefacts : le volet « Infos » donne la taille, le poids de l'historique, les dates, l'auteur et le rangement", path: "/artifacts/?id=art_9a03be4471c2d8e5",
    before: fakeArtifacts(), waitFor: ".art-doc h1", settleMs: 700, prepare: async ({ page }) => {
      await page.getByRole("button", { name: "Actions de l'artefact" }).click();
      await page.getByRole("menuitem", { name: "Infos" }).click();
      await page.locator(".art-info").waitFor();
    } },
  { id: "web/artifacts-mobile", title: "Artefacts sur téléphone : la barre d'outils passe à la ligne, « Modifier » et le menu d'actions (renommer, supprimer) restent atteignables", path: "/artifacts/?id=art_5f1c2a9e0b7d4c31", mobile: true, viewport: { width: 390, height: 844 }, scale: 2,
    before: fakeArtifacts(), waitFor: ".art-frame", settleMs: 900 },
  { id: "web/studio-diagram", needsEnv: DRAWIO_ENV, title: "Studio : un diagramme ouvert dans draw.io, embarqué dans le volet de l'artefact (enregistrement automatique, plein écran)", path: `/artifacts/?id=${DIAGRAM_ID}`,
    before: realDiagram(), waitFor: ".art-detail", settleMs: 600, prepare: async ({ page }) => {
      await page.getByRole("tab", { name: "Studio" }).click();
      await page.frameLocator("iframe.studio-frame").locator(".geDiagramContainer").waitFor({ timeout: 60_000 });
      await page.waitForTimeout(2500);
    } },
  { id: "web/studio-diagram-mobile", needsEnv: DRAWIO_ENV, title: "Studio sur téléphone : draw.io en barre d'outils compacte, plein écran possible", path: `/artifacts/?id=${DIAGRAM_ID}`, mobile: true, viewport: { width: 390, height: 844 }, scale: 2,
    before: realDiagram(), waitFor: ".art-detail", settleMs: 600, prepare: async ({ page }) => {
      await page.getByRole("tab", { name: "Studio" }).click();
      await page.frameLocator("iframe.studio-frame").locator(".geDiagramContainer").waitFor({ timeout: 60_000 });
      await page.waitForTimeout(2500);
    } },
  { id: "web/studio-markdown", title: "Studio : un document Markdown corrigé à la main, avec la barre de mise en forme et l'aperçu en direct (« Les deux »)", path: `/artifacts/?id=${MARKDOWN_ID}`,
    before: realMarkdown(), waitFor: ".art-detail", settleMs: 600, prepare: async ({ page }) => {
      await page.getByRole("tab", { name: "Studio" }).click();
      await page.getByRole("tab", { name: "Les deux" }).click();
      await page.locator("textarea.studio-text").waitFor();
    } },
  { id: "web/studio-markdown-mobile", title: "Studio sur téléphone : l'éditeur Markdown (champ natif, barre de mise en forme), bascule Écrire / Aperçu", path: `/artifacts/?id=${MARKDOWN_ID}`, mobile: true, viewport: { width: 390, height: 844 }, scale: 2,
    before: realMarkdown(), waitFor: ".art-detail", settleMs: 600, prepare: async ({ page }) => {
      await page.getByRole("tab", { name: "Studio" }).click();
      await page.locator("textarea.studio-text").waitFor();
    } },
  { id: "web/studio-mermaid", needsEnv: NPM_ENV, title: "Studio : un diagramme Mermaid, le source à gauche et le rendu en direct à droite (plein écran)", path: `/artifacts/?id=${MERMAID_ID}`,
    before: realMermaid(), waitFor: ".art-detail", settleMs: 600, prepare: async ({ page }) => {
      await page.getByRole("tab", { name: "Studio" }).click();
      await page.getByRole("button", { name: "Plein écran" }).click();
      await page.frameLocator("iframe.mermaid-frame").locator("#out svg").waitFor({ timeout: 30_000 });
      await page.waitForTimeout(800);
    } },
  { id: "web/studio-excalidraw-mobile", needsEnv: NPM_ENV, title: "Studio sur téléphone : Excalidraw, dessin à la main avec la barre d'outils tactile", path: `/artifacts/?id=${EXCALIDRAW_ID}`, mobile: true, viewport: { width: 390, height: 844 }, scale: 2,
    before: realExcalidraw(), waitFor: ".art-detail", settleMs: 600, prepare: async ({ page }) => {
      await page.getByRole("tab", { name: "Studio" }).click();
      await page.frameLocator("iframe.studio-frame").locator(".excalidraw canvas").first().waitFor({ timeout: 60_000 });
      await page.waitForTimeout(2500);
    } },
  { id: "web/studio-image-mobile", title: "Studio sur téléphone : retoucher une image ; un filtre remplace le précédent, « Original » annule tout, chaque enregistrement est une nouvelle version", path: `/artifacts/?id=${IMAGE_ID}`, mobile: true, viewport: { width: 390, height: 844 }, scale: 2,
    before: realImage(), waitFor: ".art-detail", settleMs: 600, prepare: async ({ page }) => {
      await page.getByRole("tab", { name: "Studio" }).click();
      await page.waitForFunction(() => { const c = document.querySelector("canvas.media-canvas"); return c && c.width > 0; });
      await page.getByRole("button", { name: "Filtres" }).click();
      await page.locator(".media-filters button", { hasText: "Vintage" }).click();
      await page.waitForTimeout(700);
    } },
  { id: "web/studio-video-mobile", title: "Studio sur téléphone : monter une vidéo (découpe, vitesse, son, filtres, taille, export) ; les réglages se voient sur le lecteur avant tout calcul", path: `/artifacts/?id=${VIDEO_ID}`, mobile: true, viewport: { width: 390, height: 844 }, scale: 2,
    before: realVideo(), waitFor: ".art-detail", settleMs: 600, prepare: async ({ page }) => {
      await page.getByRole("tab", { name: "Studio" }).click();
      await page.waitForSelector(".media-foot", { timeout: 20_000 });
      await page.getByLabel(/^Fin/).fill("8");
      await page.getByLabel(/^Début/).fill("2");
      await page.waitForTimeout(700);
    } },
  { id: "web/studio-image-ai-mobile", title: "Studio sur téléphone : retouche IA d'une image (consigne, zone entourée au doigt, modèle d'images du serveur)", path: `/artifacts/?id=${IMAGE_ID}`, mobile: true, viewport: { width: 390, height: 844 }, scale: 2,
    // La démo n'a pas de modèle d'images : on annonce `ai_image` pour que le panneau s'affiche (rien n'est envoyé).
    before: async (ctx) => {
      await realImage()(ctx);
      await ctx.context.route(/\/api\/studio$/, async (route) => {
        const r = await route.fetch();
        await route.fulfill({ response: r, json: { ...(await r.json()), ai_image: true } });
      });
    }, waitFor: ".art-detail", settleMs: 600, prepare: async ({ page }) => {
      await page.getByRole("tab", { name: "Studio" }).click();
      await page.waitForFunction(() => { const c = document.querySelector("canvas.media-canvas"); return c && c.width > 0; });
      await page.getByRole("toolbar", { name: "Outils de retouche" }).getByRole("button", { name: "Retouche IA" }).click();
      await page.getByLabel("Consigne de retouche").fill("Remplace le fond par un coucher de soleil");
      await page.getByLabel("Seulement une zone").check();
      const stage = await page.locator(".media-stage").boundingBox();
      await page.mouse.move(stage.x + stage.width * 0.2, stage.y + stage.height * 0.35);
      await page.mouse.down();
      await page.mouse.move(stage.x + stage.width * 0.8, stage.y + stage.height * 0.35, { steps: 10 });
      await page.mouse.move(stage.x + stage.width * 0.8, stage.y + stage.height * 0.6, { steps: 6 });
      await page.mouse.move(stage.x + stage.width * 0.2, stage.y + stage.height * 0.6, { steps: 10 });
      await page.mouse.move(stage.x + stage.width * 0.2, stage.y + stage.height * 0.37, { steps: 6 });
      await page.mouse.up();
      await page.waitForTimeout(500);
    } },
  { id: "web/artifacts-folders", title: "Artefacts : classés par dossiers et rattachés à des projets, avec filtres et étiquettes de rangement", path: "/artifacts/",
    before: fakeArtifacts(), waitFor: ".art-folders", settleMs: 700 },
  { id: "web/artifacts-select-mobile", title: "Artefacts sur téléphone : un appui long sur une ligne passe en sélection, la barre du bas déplace ou supprime les artefacts cochés", path: "/artifacts/", mobile: true, viewport: { width: 390, height: 844 }, scale: 2,
    before: fakeArtifacts(), waitFor: ".art-folders", settleMs: 600, prepare: async ({ page }) => {
      await page.waitForSelector("tbody tr .row-link");
      const row = page.locator("tbody tr").first();
      await row.scrollIntoViewIfNeeded();
      const box = await row.boundingBox();
      await page.mouse.move(box.x + 120, box.y + box.height / 2);
      await page.mouse.down();
      await page.waitForTimeout(700);
      await page.mouse.up();
      await page.waitForSelector(".art-bulk");
    } },
  { id: "web/artifacts-video", title: "Artefacts : une vidéo générée, lue dans son lecteur ; l'artefact renvoie au fichier de l'espace de travail", path: "/artifacts/?id=art_7b3a91d5c0e24f18",
    before: fakeArtifacts(), waitFor: ".art-media", settleMs: 1200 },
  { id: "web/artifacts-light", theme: "light", title: "Artefacts : la table et un document Markdown rendu, thème clair", path: "/artifacts/?id=art_9a03be4471c2d8e5",
    before: fakeArtifacts(), waitFor: ".art-doc h1", settleMs: 700 },
  { id: "web/chat-artifact", title: "Chat : l'artefact produit par l'agent s'ouvre dans un volet à droite (aperçu, code, versions, téléchargement)", path: "/",
    before: fakeArtifacts(), prepare: async (ctx) => {
      await openSession("Page d'accueil", "")(ctx).catch(() => undefined);
      await ctx.page.waitForSelector(".composer-bar", { timeout: 20_000 });
      // L'écouteur du chat peut ne pas être posé tout de suite : on renvoie l'événement jusqu'à l'ouverture.
      for (let i = 0; i < 20 && !(await ctx.page.locator(".art-panel .art-frame").count()); i++) {
        await ctx.page.evaluate(() => window.dispatchEvent(new CustomEvent("neo:open-artifact", { detail: "art_5f1c2a9e0b7d4c31" })));
        await ctx.page.waitForTimeout(1000);
      }
      await ctx.page.waitForSelector(".art-panel .art-frame", { timeout: 5_000 });
    }, settleMs: 900 },
  { id: "web/welcome", title: "Accueil d'une nouvelle personne (mode entreprise), rouvert depuis l'Aide : ce que fait neo, le mot de l'entreprise et les agents", path: "/aide/", waitFor: "text=Espace partagé",
    before: fakeEnterprise, prepare: async ({ page }) => {
      await page.getByRole("button", { name: /Revoir l'accueil|Show the welcome again/ }).click();
      await page.locator(".dlg.welcome li").first().waitFor();
    } },
  { id: "web/help", title: "Aide : comment ça s'organise (agent, projet, espace partagé, salon)", path: "/aide/", waitFor: "text=Espace partagé" },
  { id: "web/chat-options", title: "Chat : la pastille du modèle ouvre ses réglages (modèle, effort, vitesse, autonomie)", path: "/", waitFor: ".composer-bar", prepare: async ({ page }) => {
      await page.locator(".model-pill").first().click();
      await page.waitForSelector(".model-menu");
    } },
  { id: "web/chat-effort", title: "Chat : le sélecteur d'effort n'offre que les niveaux du modèle ; la barre s'anime d'autant plus vite que l'effort est élevé", path: "/", waitFor: ".gauge-pop", before: ({ context }) => fakeEfforts(context), prepare: async ({ page }) => {
      await page.locator(".model-pill").first().click();
      await page.locator(".model-menu .gauge-btn").click();
      await page.locator(".gauge-track").press("End");
      await page.locator(".gauge-track").press("ArrowLeft");
      await page.locator(".gauge-track").press("ArrowLeft");
    }, settleMs: 900 },
  { id: "web/chat-matrix", title: "Chat : le mode Matrix, sous l'effort, laisse l'agent décomposer le travail entre plusieurs sous-agents ; il pleut des signes derrière l'interrupteur", path: "/", waitFor: ".fan-toggle.on", before: ({ context }) => fakeFan(context), prepare: async ({ page }) => {
      await page.locator(".model-pill").first().click();
      await page.locator(".fan-toggle").click();
    }, settleMs: 2600 },
  { id: "web/chat-matrix-run", title: "Chat : une dispersion en cours, une phase par ligne et un signe par agent (allumé : terminé ; mouvant : au travail ; croix : manqué)", path: "/", waitFor: ".fan-panel", before: ({ context }) => fakeFan(context, FAN_RUN), prepare: openSession("Architecture du dépôt", "carte du dépôt"), settleMs: 900 },
  { id: "web/chat-plus", title: "Chat : le menu « + » joint une image ou un fichier, et porte le mode plan", path: "/", waitFor: ".composer-bar", prepare: async ({ page }) => {
      await page.locator(".plus-btn").first().click();
      await page.waitForSelector(".plus-menu");
    } },
  { id: "web/chat-slash", title: "Chat : taper « / » ouvre la liste des commandes (compresser, nouvelle conversation, plan…), des vôtres et des skills", path: "/", waitFor: ".composer-bar", prepare: async ({ page }) => {
      await page.locator(".composer-card textarea").first().click();
      await page.keyboard.type("/");
      await page.waitForSelector(".slash-menu");
    }, settleMs: 500 },
  { id: "web/chat-plan-mode", title: "Chat : « Mode plan » activé dans le menu « + » (lecture seule jusqu'à l'approbation du plan)", path: "/", waitFor: ".composer-bar", prepare: async ({ page }) => {
      await page.locator(".plus-btn").first().click();
      await page.getByRole("menuitemcheckbox", { name: /Mode plan/ }).click();
      await page.waitForSelector('.plus-item[aria-checked="true"]:has-text("Mode plan")');
    }, settleMs: 500 },
  { id: "web/chat-changed-files", title: "Chat : fichiers modifiés par l'agent, diff de chacun et « Rétablir » / « Garder »", path: "/",
    before: fakeRollback(
      [
        { hash: "c1", timestamp: "2026-12-10T10:00:00Z", message: "write_file: src/lock.rs" },
        { hash: "c2", timestamp: "2026-12-10T10:02:00Z", message: "patch_file: src/lock.rs" },
        { hash: "c3", timestamp: "2026-12-10T10:03:00Z", message: "patch_file: tests/lock.rs" },
      ],
      { c1: "--- a/src/lock.rs\n+++ b/src/lock.rs\n@@ -10,3 +10,4 @@\n-    fs::write(&lock, pid)?;\n+    let tmp = lock.with_extension(\"tmp\");\n+    fs::write(&tmp, pid)?;\n+    fs::rename(&tmp, &lock)?;" },
    ),
    prepare: async ({ page }) => {
      await openSession("Test instable (verrou)", "course")({ page }).catch(() => undefined);
      await page.getByRole("button", { name: "Actions de la conversation" }).click();
      await page.getByRole("menuitem", { name: /Fichiers modifiés/ }).click();
      await page.locator(".changes-list .tsum-file", { hasText: "src/lock.rs" }).click();
      await page.waitForSelector(".changes-list .diff");
    }, settleMs: 600 },
  { id: "web/chat-interrupted", title: "Chat : un tour coupé par un redémarrage, ce qu'on sait de ses appels et ce qu'on peut en faire", path: "/", waitFor: ".run-recovery", before: fakeInterrupted(), prepare: openSession("Test instable (verrou)", "course"), settleMs: 700 },
  { id: "web/chat-workflow", title: "Chat : un graphe de sous-agents coupé en route, l'état de chaque tâche et de quoi le reprendre", path: "/", waitFor: ".card.workflow", before: fakeWorkflow(), prepare: async ({ page }) => {
      await openSession("Test instable (verrou)", "course")({ page });
      await page.locator(".workflow-passages summary").click();
    }, settleMs: 700 },
  { id: "web/chat-subagents", title: "Chat : suivre un sous-agent dans le volet, ses outils avec leurs arguments et leur sortie", path: "/", waitFor: ".sub-bar", before: fakeSubagents(), prepare: async ({ page }) => {
      await openSession("Test instable (verrou)", "course")({ page });
      await page.locator(".sub-bar .btn").click();
      await page.locator(".sub-panel details.tool", { hasText: "threads=8" }).locator("summary").click();
      await page.locator(".sub-panel details.tool", { hasText: "src/lock.rs" }).first().locator("summary").click();
    }, settleMs: 700 },
  { id: "web/chat-approval-rule", title: "Chat : au bout de trois accords pour la même commande, la carte propose de ne plus demander", path: "/", waitFor: ".approval-rule", before: fakeApproval(), prepare: openSession("Test instable (verrou)", "course"), settleMs: 700 },
  { id: "web/chat-interview", title: "Chat : les questions que l'agent a préparées pour quelqu'un sans compte, avec le lien à lui envoyer", path: "/", waitFor: ".interview-card", before: fakeInterview(), prepare: openSession("Test instable (verrou)", "course"), settleMs: 700 },
  { id: "web/interview-mobile", title: "La page d'une interview, sur téléphone : répondre à l'agent sans compte", path: INTERVIEW_LINK, waitFor: ".interview", mobile: true, viewport: { width: 390, height: 844 }, scale: 2, before: fakeInterviewPage(),
    prepare: async ({ page }) => { await page.getByText("Commander", { exact: true }).click(); await page.getByText("Chaleureux", { exact: true }).click(); }, settleMs: 500 },
  { id: "web/office", title: "Le bureau : les agents dans leur siège à bord du vaisseau, branchés au travail, débranchés quand ils sont libres", path: "/office/", waitFor: ".desk.waiting", viewport: { width: 1280, height: 1000 }, before: fakeOffice(), settleMs: 900 },
  { id: "web/office-mobile", title: "Le bureau sur téléphone", path: "/office/", waitFor: ".desk.waiting", mobile: true, viewport: { width: 390, height: 844 }, scale: 2, before: fakeOffice(), settleMs: 900 },
  { id: "web/today", title: "Dashboard : tableau de bord en widgets", path: "/today/", settleMs: 1500 },
  { id: "web/today-light", theme: "light", title: "Dashboard, thème clair", path: "/today/", settleMs: 1500 },
  { id: "web/today-spending", title: "Dashboard : widget Dépenses (dollars du jour face au plafond, et par jour sur la semaine)", path: "/today/",
    before: fakeCost({
      period_days: 7,
      total_usd: 11.84,
      daily: [
        { day: daysAgo(6), usd: 0.9, input_tokens: 410000, output_tokens: 38000 },
        { day: daysAgo(5), usd: 0.0, input_tokens: 0, output_tokens: 0 },
        { day: daysAgo(4), usd: 1.35, input_tokens: 620000, output_tokens: 52000 },
        { day: daysAgo(3), usd: 2.8, input_tokens: 1300000, output_tokens: 118000 },
        { day: daysAgo(2), usd: 1.95, input_tokens: 880000, output_tokens: 74000 },
        { day: daysAgo(1), usd: 3.1, input_tokens: 1450000, output_tokens: 131000 },
        { day: daysAgo(0), usd: 1.74, input_tokens: 790000, output_tokens: 69000 },
      ],
      by_model: [
        { model: "gros-modele", usd: 9.2, input_tokens: 2900000, output_tokens: 310000 },
        { model: "petit-modele", usd: 2.64, input_tokens: 2500000, output_tokens: 172000 },
      ],
      by_profile: [{ profile: "default", usd: 11.84, input_tokens: 5400000, output_tokens: 482000 }],
      unpriced: [],
      today: { usd: 1.74, budget_usd: 5 },
    }),
    prepare: async ({ page }) => {
      await page.getByRole("button", { name: "Personnaliser" }).click();
      await page.getByRole("button", { name: "Ajouter un widget" }).click();
      await page.locator(".tw-card", { hasText: "Dépenses" }).getByRole("button", { name: "Ajouter" }).click();
      await page.getByRole("button", { name: "Terminer" }).click();
      await page.waitForSelector('.today-usage :text("Aujourd")');
      await page.locator(".today-usage", { hasText: "Aujourd'hui :" }).first().scrollIntoViewIfNeeded();
    }, settleMs: 800 },
  { id: "web/today-journal", title: "Dashboard : widget Journal (fins de tâches planifiées, Kanban bloqué ou terminé, tours en échec)", path: "/today/",
    prepare: async ({ page }) => {
      await page.getByRole("button", { name: "Personnaliser" }).click();
      await page.getByRole("button", { name: "Ajouter un widget" }).click();
      await page.locator(".tw-card", { hasText: "Journal" }).getByRole("button", { name: "Ajouter" }).click();
      await page.getByRole("button", { name: "Terminer" }).click();
      await page.waitForSelector(".today-lines .badge, .muted:has-text('Aucun événement')");
      await page.locator(".today-lines .badge").first().evaluate((el) => el.scrollIntoView({ block: "center" })).catch(() => undefined);
    }, settleMs: 800 },
  { id: "web/workspaces", title: "Projet relié à un espace partagé : qui a accès, et salons", path: "/projects/?id=ws:equipe", waitFor: "text=Qui a accès", prepare: async ({ page }) => {
    await page.getByRole("heading", { name: "Espace partagé « equipe »" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 600 },
  { id: "web/project-new", title: "Nouveau projet : un dossier de l'hôte, ou un dossier géré par Neo (partageable, rien à déclarer sur l'hôte)", path: "/projects/", waitFor: "text=neo-demo", prepare: async ({ page }) => {
    await page.getByRole("button", { name: "Nouveau projet" }).first().click();
    await page.getByLabel("Un dossier géré par Neo").check();
    await page.getByLabel("Nom", { exact: true }).fill("Veille techno");
    await page.waitForSelector("text=Nom du dossier");
  }, settleMs: 600 },
  { id: "web/projects", title: "Projets : dossiers de l'hôte et leurs conversations", path: "/projects/", waitFor: "text=neo-demo" },
  { id: "web/project-documents", code: true, title: "Projet : les documents déposés, que ses conversations cherchent", path: "/projects/", waitFor: ".project-docs", viewport: { width: 1280, height: 640 }, prepare: async ({ page }) => {
    await page.waitForSelector("text=bail-atelier.pdf");
  }, settleMs: 600 },
  { id: "web/chat-citations", code: true, title: "Conversation : une réponse tirée des documents du projet, chaque source en lien vers sa page", path: ({ data }) => `/?id=${data.documents.stored}`, waitFor: ".file-link", viewport: { width: 1280, height: 760 }, settleMs: 900 },
  { id: "web/projects-delete-menu", title: "Projets : menu d'une conversation (déplacer vers un autre projet, Supprimer)", path: "/projects/", waitFor: "text=neo-demo", prepare: async ({ page }) => {
    await page.locator(".rows li", { hasText: "msg" }).first().getByRole("button", { name: /^Actions pour/ }).click();
    await page.getByRole("menuitem", { name: "Supprimer" }).waitFor();
  }, settleMs: 600 },
  { id: "web/rooms", title: "Salons : plusieurs agents qui se répondent par @handle", path: "/rooms/", waitFor: "text=Équipe", settleMs: 1500 },
  { id: "web/kanban-task-chain", title: "Tâches : fiche d'une tâche, enchaînement et découpage en sous-tâches", path: "/kanban/", rail: "collapsed", waitFor: "text=Corriger le test instable", prepare: async ({ page }) => {
    await page.locator(".task-main", { hasText: "Corriger le test instable" }).first().click();
    await page.waitForSelector(".drawer :text('Enchaînement')", { timeout: 10_000 });
  } },
  { id: "web/kanban-list", title: "Tâches : vue Liste avec saisie rapide et actions groupées", path: "/kanban/", waitFor: "text=Corriger le test instable", prepare: async ({ page }) => {
    await page.getByRole("button", { name: "Liste", exact: true }).click();
    await page.waitForSelector(".list-table");
    await page.locator(".list-table input[type=checkbox]").nth(1).check();
    await page.waitForSelector(".bulk-bar");
  } },
  { id: "web/kanban-week", title: "Tâches : vue Semaine, les tâches sur leur jour d'échéance", path: "/kanban/", waitFor: ".cal-grid.week", prepare: async ({ page }) => {
    await page.getByRole("button", { name: "Semaine", exact: true }).click();
    await page.waitForSelector(".cal-grid.week .cal-task");
  } },
  { id: "web/oracle", title: "Oracle : la conversation avec l'assistant qui pilote Neo, et le travail confié à des sessions", path: "/oracle/", waitFor: ".oracle-fold", settleMs: 1500 },
  { id: "web/oracle-settings", title: "Oracle : les réglages, dont l'agent d'Oracle et l'agent de travail", path: "/oracle/", viewport: { width: 1280, height: 1100 }, waitFor: ".oracle-fold", prepare: async ({ page }) => {
      await page.getByRole("button", { name: "Réglages d'Oracle" }).click();
      await page.waitForSelector(".oracle-settings select option >> nth=1", { state: "attached" });
    }, settleMs: 1200 },
  { id: "web/oracle-mail", title: "Oracle : ajouter la boîte mail que le brief du matin lira, sans rien envoyer", path: "/oracle/", waitFor: ".oracle-fold", prepare: async ({ page }) => {
      await page.getByRole("button", { name: "Réglages d'Oracle" }).click();
      await page.getByRole("button", { name: "Boîte mail", exact: true }).click();
      await page.getByLabel("Adresse e-mail").fill("demo@example.com");
      await page.getByLabel("Mot de passe d'application").fill("abcd efgh ijkl mnop");
    }, settleMs: 600 },
  { id: "web/oracle-mobile", title: "Oracle sur téléphone : la conversation, et le tableau du travail ouvert sous elle (il ne la recouvre pas)", path: "/oracle/", mobile: true, viewport: { width: 390, height: 844 }, scale: 2, waitFor: ".oracle-fold", prepare: async ({ page }) => {
      await page.getByRole("button", { name: "Travail confié" }).click();
      await page.waitForSelector(".oracle-board");
    }, settleMs: 1200 },
  { id: "web/kanban-tools", title: "Tâches : panneau Outils du tableau (état, orchestration, export)", path: "/kanban/", before: ({ context }) => fakeKanbanExtras(context), viewport: { width: 1280, height: 1100 }, waitFor: "text=Corriger le test instable", prepare: async ({ page }) => {
    await page.getByRole("button", { name: "Outils", exact: true }).click();
    await page.waitForSelector("text=Bloquée depuis 3 jours");
    await page.waitForTimeout(600);
  } },
  { id: "web/kanban-tools-mobile", title: "Tâches sur téléphone : le panneau Outils du tableau", path: "/kanban/", before: ({ context }) => fakeKanbanExtras(context), mobile: true, viewport: { width: 390, height: 1500 }, scale: 1, waitFor: "text=Corriger le test instable", prepare: async ({ page }) => {
    await page.getByRole("button", { name: "Outils", exact: true }).click();
    await page.waitForSelector("text=Bloquée depuis 3 jours");
    await page.waitForTimeout(600);
  } },
  { id: "web/files-git", title: "Fichiers : panneau Git, branches, diff depuis la branche de base et worktrees", path: "/files/", before: ({ context }) => fakeGitSkills(context), viewport: { width: 1280, height: 1000 }, prepare: async ({ page }) => {
    await page.waitForSelector(".git-head");
    await page.getByText(/Depuis la branche de base/).click();
    await page.waitForSelector("text=docs/recherche.md");
    await page.waitForTimeout(500);
  } },
  { id: "web/settings-commands", title: "Réglages : une commande personnalisée (nom, description, arguments, consigne) en cours de modification", path: "/settings/", viewport: { width: 1280, height: 900 }, prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Skills" }).click();
    await page.getByText("/notes-version").first().click();
    await page.waitForSelector(".doc-editor");
    await page.evaluate(() => document.activeElement?.blur());
    await page.locator(".card-title", { hasText: "Commandes personnalisées" }).evaluate((el) => el.closest("section").scrollIntoView({ block: "start" }));
  }, settleMs: 700 },
  { id: "web/settings-skill-review", title: "Réglages : revue d'un skill écrit par l'agent, retenu par les contrôles (constats, décisions, historique)", path: "/settings/", before: ({ context }) => fakeSkillReview(context), viewport: { width: 1280, height: 900 }, prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Skills" }).click();
    await page.getByRole("button", { name: "Actions du skill installer-outils" }).click();
    await page.getByRole("menuitem", { name: "Revue et historique" }).click();
    await page.getByText("Historique", { exact: true }).click();
    await page.getByRole("region", { name: "Revue du skill installer-outils" }).evaluate((el) => el.scrollIntoView({ block: "center" }));
    await page.waitForTimeout(500);
  } },
  { id: "web/settings-skills-proposals", title: "Réglages : propositions du curateur et mises à jour du hub", path: "/settings/", before: ({ context }) => fakeGitSkills(context), viewport: { width: 1280, height: 1100 }, prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Skills" }).click();
    await page.waitForSelector("text=Ajouter une étape de lecture des tests");
    await page.getByRole("button", { name: /Chercher des mises à jour/ }).click();
    await page.waitForSelector("text=pdf-tools");
  } },
  { id: "web/kanban-task-tools", title: "Tâches : outils d'une tâche (estimation, journal de travail, pièces jointes)", path: "/kanban/", before: ({ context }) => fakeKanbanExtras(context), viewport: { width: 1280, height: 1100 }, rail: "collapsed", waitFor: "text=Corriger le test instable", prepare: async ({ page }) => {
    await page.waitForSelector("text=Relire la PR sur le verrou");
    await page.getByText("Relire la PR sur le verrou").first().click();
    await page.getByRole("button", { name: "Estimer" }).click();
    await page.waitForSelector("text=Trois fichiers");
    await page.getByRole("button", { name: "Journal de travail" }).click();
    await page.waitForSelector("text=cahier-des-charges");
    await page.waitForTimeout(500);
  } },
  { id: "web/kanban-task-tools-mobile", title: "Tâches sur téléphone : outils d'une tâche", path: "/kanban/", before: ({ context }) => fakeKanbanExtras(context), mobile: true, viewport: { width: 390, height: 844 }, scale: 2, waitFor: "text=Corriger le test instable", prepare: async ({ page }) => {
    await page.waitForSelector("text=Relire la PR sur le verrou");
    await page.getByText("Relire la PR sur le verrou").first().click();
    await page.getByRole("button", { name: "Estimer" }).click();
    await page.waitForSelector("text=Trois fichiers");
    await page.getByRole("button", { name: "Journal de travail" }).click();
    await page.waitForSelector("text=cahier-des-charges");
    await page.waitForTimeout(500);
  } },
  { id: "web/files-git-mobile", title: "Fichiers sur téléphone : panneau Git", path: "/files/", before: ({ context }) => fakeGitSkills(context), mobile: true, viewport: { width: 390, height: 844 }, scale: 2, prepare: async ({ page }) => {
    await page.waitForSelector(".git-head");
    await page.getByText(/Dossiers de travail liés/).click();
    await page.getByText(/Dossiers de travail liés/).scrollIntoViewIfNeeded();
    await page.waitForTimeout(500);
  } },
  { id: "web/settings-skills-mobile", title: "Réglages sur téléphone : skills, hub et propositions du curateur", path: "/settings/", before: ({ context }) => fakeGitSkills(context), mobile: true, viewport: { width: 390, height: 1500 }, scale: 1, prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Skills" }).click();
    await page.getByPlaceholder(/Rechercher un skill/).fill("pdf");
    await page.getByRole("button", { name: "Chercher", exact: true }).click();
    await page.waitForSelector("text=csv-clean");
    await page.getByRole("button", { name: /Chercher des mises à jour/ }).click();
    await page.waitForSelector("text=Ajouter une étape de lecture des tests");
    await page.waitForTimeout(500);
  } },
  { id: "web/api-keys", title: "Réglages › Intégrations : les clés d'API, celle qui vient d'être créée et le formulaire d'une autre", path: "/settings/", viewport: { width: 1280, height: 1000 }, before: ({ context }) => fakeApiKeys(context), prepare: ({ page }) => newApiKey(page), settleMs: 600 },
  { id: "web/chat-accounts", title: "Réglages › Intégrations : un compte Slack attend d'être confirmé, un compte Teams est lié", path: "/settings/", viewport: { width: 1280, height: 620 }, before: ({ context }) => fakeChatAccounts(context), prepare: ({ page }) => chatPanel(page), settleMs: 600 },
  { id: "web/chat-setup", title: "Réglages › Intégrations : relier Slack, étape par étape", path: "/settings/", viewport: { width: 1280, height: 1160 }, before: ({ context }) => fakeChatSetup(context, false), prepare: async ({ page }) => {
    await chatPanel(page);
    const panel = page.getByRole("region", { name: "Slack et Teams" });
    await panel.locator("ul.rows li button").first().click();
    await panel.locator("form").waitFor();
    await panel.evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 600 },
  { id: "web/semantic", title: "Réglages › Système : la recherche par le sens, avec un modèle local, et son index", path: "/settings/", viewport: { width: 1280, height: 520 }, before: ({ context }) => fakeSemantic(context), prepare: ({ page }) => semanticPanel(page), settleMs: 600 },
  { id: "web/settings-voices", title: "Réglages : voix clonées, à enregistrer au micro ou depuis un fichier, avec consentement", path: "/settings/", viewport: { width: 1280, height: 900 }, before: ({ context }) => context.route("**/api/voices", (route) => route.fulfill({ json: { available: true, models: ["fish-audio/s2.1-pro", "heygen/heygen-voice-1"], voices: [{ id: "voice_demo", name: "ma voix", model: "fish-audio/s2.1-pro", created_at: 1790000000 }] } })), prepare: async ({ page }) => {
    await more(page);
    await page.getByRole("region", { name: "Voix" }).evaluate((el) => { el.scrollIntoView({ block: "start" }); window.scrollBy(0, -12); });
    await page.waitForTimeout(400);
  } },
  { id: "web/settings-sharing", title: "Réglages › Partage : les dossiers de ~/neo-share, et les agents à qui chacun est ouvert", path: "/settings/", viewport: { width: 1280, height: 760 }, before: ({ context }) => fakeShares(context), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: /^(Partage|Sharing)$/ }).click();
    await page.waitForSelector("text=@share/site-vitrine, text=@share/showcase-site").catch(() => page.waitForSelector('code:has-text("@share/")'));
  } },
  { id: "web/settings-appearance", title: "Réglages › Apparence : langue, thème, densité, largeur du texte et raisonnement du modèle", path: "/settings/", viewport: { width: 1280, height: 760 }, prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Apparence" }).click();
    await page.waitForSelector("text=Raisonnement du modèle");
  } },
  { id: "web/settings-effort-animation", title: "Réglages › Apparence : six scènes pour la barre d'effort, animées à l'effort que l'on essaie, et leurs couleurs", path: "/settings/", viewport: { width: 1280, height: 800 }, prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Apparence" }).click();
    const panel = page.getByRole("region", { name: "Animation de l'effort" });
    await panel.getByRole("radio", { name: "Élevé", exact: true }).click();
    await panel.evaluate((el) => el.scrollIntoView({ block: "center" }));
  }, settleMs: 900 },
  { id: "web/settings-colors", title: "Réglages › Apparence : couleurs personnalisées, une palette pour le thème sombre et une pour le clair, avec aperçu en direct et contrôle du contraste", path: "/settings/", viewport: { width: 1280, height: 1000 }, prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Apparence" }).click();
    await page.getByRole("button", { name: "#5fa8ff" }).click();
    await page.getByRole("region", { name: "Couleurs" }).evaluate((el) => { el.scrollIntoView({ block: "start" }); window.scrollBy(0, -12); });
    await page.waitForTimeout(400);
  } },
  { id: "web/settings-provider-budgets", title: "Réglages : budgets des providers (solde restant quand le fournisseur le publie, dépenses locales, plafond du jour)", path: "/settings/", before: ({ context }) => fakeBalances(context), viewport: { width: 1280, height: 1000 }, prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Usage" }).click();
    await page.waitForSelector("text=limite de cette clé");
    await page.waitForTimeout(500);
  } },
  { id: "web/settings-provider-budgets-mobile", title: "Réglages sur téléphone : budgets des providers", path: "/settings/", before: ({ context }) => fakeBalances(context), mobile: true, viewport: { width: 390, height: 1700 }, scale: 1, prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Usage" }).click();
    await page.waitForSelector("text=limite de cette clé");
    await page.waitForTimeout(500);
  } },
  { id: "web/kanban", title: "Tâches : tableau Kanban", path: "/kanban/", viewport: { width: 1800, height: 560 }, rail: "collapsed", waitFor: "text=Corriger le test instable" },
  { id: "web/cron", title: "Récurrentes : tâches planifiées", path: "/cron/", waitFor: "text=Veille des dépendances", prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Tâches" }).click();
  }, settleMs: 600 },
  { id: "web/cron-inbox", title: "Récurrentes : les résultats des exécutions, les non lus signalés ; « Répondre » reprend la conversation", path: "/cron/", waitFor: "text=Veille des dépendances", prepare: async ({ page }) => {
    await page.getByRole("tab", { name: /^Résultats/ }).click();
    await page.waitForSelector(".inbox-item");
  }, settleMs: 600 },
  { id: "web/cron-webhook", title: "Récurrentes : l'adresse signée d'une tâche et les derniers appels reçus", path: "/cron/", waitFor: "text=Alerte de production", prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Tâches" }).click();
    await page.getByRole("button", { name: "Autres actions pour Alerte de production" }).click();
    await page.getByRole("menuitem", { name: "Adresse (webhook)" }).click();
    await page.waitForSelector("text=Derniers appels");
    await page.waitForSelector(".hook-calls li");
  }, settleMs: 600 },
  { id: "web/memory", title: "Mémoire : MEMORY.md, USER.md, âme d'un agent, et la consolidation proposée par la revue périodique (à appliquer ou écarter)", path: "/memory/", settleMs: 1000 },
  { id: "web/settings", title: "Réglages : modèles", path: "/settings/", settleMs: 1000 },
  { id: "web/settings-provider", title: "Réglages : ajouter un provider (OAuth ou passerelle), puis « Tester la connexion »", path: "/settings/", prepare: async ({ page }) => {
    await page.getByRole("button", { name: "Ajouter un fournisseur" }).click();
    await page.getByRole("textbox", { name: "Nom", exact: true }).fill("litellm");
    await page.getByRole("textbox", { name: "Adresse (base_url)" }).fill("https://litellm.example.com/v1");
    await page.locator("select").filter({ hasText: "Clé d'API" }).selectOption("oauth");
    await page.getByPlaceholder("https://idp.example.com/oauth2/default/v1/token").fill("https://idp.example.com/oauth2/default/v1/token");
    await page.locator("label", { hasText: "Client ID" }).locator("input").fill("neo");
    await page.getByPlaceholder("x-portkey-api-key: ${PORTKEY}").fill("x-team: plateforme");
    await page.locator(".card-title", { hasText: "Ajouter un fournisseur" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 800 },
  { id: "web/settings-routing", title: "Réglages : routage par usage (modèle des workers Kanban, du triage, du cron, des sous-agents…), écrit dans config.yaml", path: "/settings/", prepare: async ({ page }) => {
    await more(page);
    await page.locator(".card-title", { hasText: "Routage par usage" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 800 },
  { id: "web/settings-routing-catalog", title: "Réglages : routage par usage, par famille de modèle (texte, vision, génération d'images, génération de vidéos, audio) : ce que chaque usage attend, les modèles adaptés d'abord et le catalogue OpenRouter pour ceux qui ne sont pas de chat", path: "/settings/", before: fakeOpenRouter(), prepare: async ({ page }) => {
    await more(page);
    await page.getByRole("combobox", { name: /Catalogue : / }).first().waitFor();
    await page.getByRole("heading", { name: "Vision" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 800 },
  { id: "web/settings-routing-mobile", title: "Réglages sur téléphone : routage par usage, les listes de chaque usage sous son nom, sur toute la largeur de la carte", path: "/settings/", mobile: true, viewport: { width: 390, height: 844 }, scale: 2, before: fakeOpenRouter(), prepare: async ({ page }) => {
    await more(page);
    await page.getByRole("combobox", { name: /Catalogue : / }).first().waitFor();
    await page.getByRole("heading", { name: "Audio" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 800 },
  { id: "web/settings-mcp-tools", title: "Réglages : serveurs MCP, un interrupteur par outil (un outil éteint n'est offert à aucun agent)", path: "/settings/", before: fakeMcp(), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "MCP" }).click();
    await page.locator("details.tool-pick summary", { hasText: "Outils (3 sur 4 activés)" }).click();
    await page.locator(".rows li", { hasText: "drawio" }).first().evaluate((el) => { el.scrollIntoView({ block: "start" }); window.scrollBy(0, -12); });
  }, settleMs: 800 },
  { id: "web/settings-mcp-grants", title: "Réglages : les droits d'un serveur MCP, chacun avec la clé qui en décide, et la règle d'approbation de chaque outil", path: "/settings/", before: fakeMcp(), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "MCP" }).click();
    const row = page.locator(".rows li", { hasText: "carnet" }).first();
    await row.locator("details.tool-pick summary", { hasText: "Outils (2 sur 2 activés)" }).click();
    await row.locator("details.tool-pick summary", { hasText: "Droits effectifs" }).click();
    await row.evaluate((el) => { el.scrollIntoView({ block: "start" }); window.scrollBy(0, -12); });
  }, settleMs: 800 },
  { id: "web/settings-mcp-oauth", title: "Réglages : un serveur MCP qui demande une autorisation (OAuth) a son bouton « Autoriser » ; la page du fournisseur s'ouvre dans un onglet et l'écran attend le retour", path: "/settings/", before: fakeMcp(true), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "MCP" }).click();
    await page.locator(".rows li", { hasText: "notion" }).first().getByRole("button", { name: "Autoriser" }).click();
    await page.getByText("En attente de l'autorisation").waitFor();
    await page.locator(".rows li", { hasText: "notion" }).first().evaluate((el) => { el.scrollIntoView({ block: "center" }); });
  }, settleMs: 600 },
  { id: "web/settings-mcp-oauth-client", title: "Réglages : un serveur MCP à autorisation peut avoir son propre client OAuth (client pré-enregistré, ex. Gmail, ou flux sans navigateur) ; son secret se saisit dans un champ masqué et part au coffre chiffré", path: "/settings/", before: fakeMcp(true), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "MCP" }).click();
    const row = page.locator(".rows li", { hasText: "notion" }).first();
    await row.getByText("Client OAuth (optionnel)").click();
    await row.getByRole("button", { name: "Remplir pour Gmail" }).click();
    await row.getByLabel("Identifiant du client").fill("123456-abc.apps.googleusercontent.com");
    await row.getByLabel("Secret du client").fill("GOCSPX-exemple-fictif");
    await row.evaluate((el) => { el.scrollIntoView({ block: "start" }); window.scrollBy(0, -12); });
  }, settleMs: 500 },
  { id: "web/settings-mcp-oauth-address", title: "Réglages : tant que l'adresse publique de Neo n'est pas renseignée, un serveur MCP à autorisation ne peut pas se connecter ; l'écran la demande et propose l'adresse du navigateur", path: "/settings/", before: fakeMcp(true, Infinity, null), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "MCP" }).click();
    await page.locator(".rows li", { hasText: "notion" }).first().getByRole("button", { name: "Autoriser" }).click();
    await page.waitForSelector("text=Renseignez d'abord l");
    await page.locator(".oauth-settings").scrollIntoViewIfNeeded();
  }, settleMs: 500 },
  { id: "web/settings-mcp-oauth-address-mobile", title: "Réglages sur téléphone : l'adresse de retour OAuth", path: "/settings/", mobile: true, viewport: { width: 390, height: 844 }, scale: 2, before: fakeMcp(true, Infinity, null), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "MCP" }).click();
    await page.waitForSelector(".oauth-settings");
    await page.locator(".oauth-settings").scrollIntoViewIfNeeded();
  }, settleMs: 500 },
  { id: "web/settings-mcp-catalog", title: "Réglages : catalogue de connecteurs MCP (Gmail, Notion, GitHub…), avec leur icône et l'ajout en un clic", path: "/settings/", before: fakeMcp(), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "MCP" }).click();
    await page.locator(".card-title", { hasText: "Catalogue de connecteurs" }).evaluate((el) => { el.scrollIntoView({ block: "start" }); window.scrollBy(0, -12); });
  }, settleMs: 800 },
  { id: "web/settings-mcp-catalog-mobile", title: "Réglages sur téléphone : le catalogue MCP, onglets à égalité, recherche pleine largeur, une carte par ligne avec son action à droite", path: "/settings/", mobile: true, viewport: { width: 390, height: 844 }, scale: 2, before: fakeMcp(), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "MCP" }).click();
    await page.locator(".card-title", { hasText: "Catalogue de connecteurs" }).evaluate((el) => { el.scrollIntoView({ block: "start" }); window.scrollBy(0, -12); });
  }, settleMs: 800 },
  { id: "web/settings-mcp-registry", title: "Réglages : recherche dans le registre officiel des serveurs MCP (filtre par authentification, ajout en un clic)", path: "/settings/", before: async (ctx) => {
    await fakeMcp()(ctx);
    const e = (registry_name, title, description, host, auth_type, extra = {}) => ({ registry_name, local_name: registry_name.split("/").pop(), title, description, version: "1.2.0", host, auth_type, required_env: auth_type === "token" ? ["API_KEY"] : [], installable: true, reason: null, website_url: "https://example.org/docs", installed: false, ...extra });
    await ctx.context.route("**/api/mcp/registry?**", (route) => route.fulfill({ json: { next_cursor: "suite", entries: [
      e("io.github.notion/notion-mcp", "Notion", "Pages, bases de données et recherche dans l'espace de travail.", "mcp.notion.com", "open"),
      e("com.exemple/agenda", "Agenda partagé", "Consulter et réserver des créneaux dans un agenda d'équipe.", "agenda.exemple.com", "token"),
      e("fr.demo/meteo", "Météo France", "Prévisions à 7 jours et alertes par commune.", "mcp.meteo.exemple.fr", "open", { installed: true }),
      e("org.demo/locataire", "Hébergeur multi-clients", "L'adresse contient le nom du client.", "{client}.exemple.org", "unknown", { installable: false, reason: "the address has variables to fill in: add it by hand" }),
    ] } }));
  }, prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "MCP" }).click();
    await page.getByRole("tab", { name: "Registre officiel" }).click();
    await page.getByText("Agenda partagé").waitFor();
    await page.locator(".card-title", { hasText: "Catalogue de connecteurs" }).evaluate((el) => { el.scrollIntoView({ block: "start" }); window.scrollBy(0, -12); });
  }, settleMs: 800 },
  { id: "web/settings-agents-mcp", title: "Réglages : agents, avec pour chacun le nombre de serveurs MCP et d'outils qu'il peut utiliser (le choix se fait dans l'éditeur de l'agent)", path: "/settings/", before: fakeMcp(), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Agents" }).click();
    await page.getByText(/serveurs? MCP/).first().waitFor();
  }, settleMs: 1000 },
  { id: "web/settings-secrets", title: "Réglages : clés d'API et secrets (nom, état, champ de saisie et bouton alignés)", path: "/settings/", prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Configuration" }).click();
    await page.locator(".card-title", { hasText: "Clés d'API et secrets" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 800 },
  { id: "web/settings-config", title: "Réglages : éditeur de configuration par thème (libellés, aide, listes en pastilles, menus ; une clé à la fois, validée par le serveur)", path: "/settings/", prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Configuration" }).click();
    await page.locator(".card-title", { hasText: "Configuration du serveur" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 800 },
  { id: "web/settings-config-pending", title: "Réglages : un réglage écrit mais pas encore appliqué (bandeau « redémarrage en attente », valeur en cours d'exécution, filtre « En attente »)", path: "/settings/", prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Configuration" }).click();
    await page.evaluate(async () => {
      const t = await (await fetch("/auth/web/session", { method: "POST", headers: { "X-Neo-Web": "1" } })).json();
      await fetch("/api/server-config", { method: "PUT", headers: { Authorization: `Bearer ${t.access_token}`, "Content-Type": "application/json" }, body: JSON.stringify({ key: "budget.daily_usd", value: 5 }) });
    });
    await page.reload();
    await page.getByRole("tab", { name: "Configuration" }).click();
    await page.getByRole("button", { name: /^En attente/ }).click();
    await page.locator(".card-title", { hasText: "Configuration du serveur" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 800 },
  { id: "web/settings-config-search", title: "Réglages : recherche dans la configuration (nombres avec leur unité et durées lisibles)", path: "/settings/", prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Configuration" }).click();
    await page.getByLabel("Rechercher un réglage").fill("durée");
    await page.locator(".card-title", { hasText: "Configuration du serveur" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 800 },
  { id: "web/settings-routing-auto", title: "Réglages : formulaire du routage automatique par difficulté (routeur et choix du modèle de décision, un modèle par palier, effort, avancé)", path: "/settings/", before: fakeOpenRouter(), prepare: async ({ page }) => {
    await page.getByRole("tab", { name: "Configuration" }).click();
    await page.getByRole("button", { name: /Modèles et routage/ }).click();
    await page.locator("[data-key=\"routing.auto\"]").evaluate((el) => el.scrollIntoView({ block: "start" }));
    await page.getByText("Modèle de décision").first().waitFor();
    await page.locator(".cfg-auto").evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 800 },
  { id: "web/settings-agents", title: "Réglages : agents", path: "/settings/", prepare: tab("Agents"), settleMs: 1000 },
  { id: "web/agent-builder", title: "Éditeur d'agent : canevas de nœuds déplaçables (modèle, droits, sous-agents) et formulaire du nœud choisi", path: "/agents/?name=coder", viewport: { width: 1360, height: 820 }, waitFor: ".ab-node.hub", prepare: async ({ page }) => {
      // Les boîtes se déplacent : « Mémoire » glisse dans l'espace libre, les liens suivent.
      const m = await page.locator('[data-node="memory"]').boundingBox();
      await page.mouse.move(m.x + m.width / 2, m.y + m.height / 2);
      await page.mouse.down();
      await page.mouse.move(m.x + m.width / 2 + 40, m.y + m.height / 2 + 90, { steps: 8 });
      await page.mouse.up();
      await page.click('[data-node="tools"]');
    }, settleMs: 800 },
  { id: "web/agent-builder-http", title: "Éditeur d'agent : outil personnalisé sans code (appel HTTP nommé, paramètres, en-tête avec secret ${NOM})", path: "/agents/?name=coder", viewport: { width: 1360, height: 900 }, waitFor: ".ab-node.hub", prepare: async ({ page }) => { await page.click('[data-node="http"]'); await page.waitForSelector("text=Délai (s)"); }, settleMs: 800 },
  { id: "web/agent-builder-rights", title: "Éditeur d'agent : droits (approbations, réseau, paquets, dossiers) ; un élargissement est signalé et demande une confirmation consignée au journal d'audit", path: "/agents/?name=coder", viewport: { width: 1360, height: 1000 }, waitFor: ".ab-node.hub", prepare: async ({ page }) => { await page.click('[data-node="rights"]'); await page.selectOption('.ab-inspector select >> nth=0', "off"); await page.selectOption('.ab-inspector select >> nth=2', "approve"); await page.click("text=Voir les changements"); await page.waitForSelector(".ab-warn"); }, settleMs: 800 },
  { id: "web/agent-builder-test", title: "Éditeur d'agent : panneau de test (vraie conversation avec l'agent enregistré, appels d'outils visibles)", path: "/agents/?name=coder", viewport: { width: 1360, height: 820 }, waitFor: ".ab-test .msg.assistant", prepare: async ({ page }) => { await page.waitForSelector(".ab-node.hub"); await page.click("role=tab[name='Test']"); await page.fill(".ab-test textarea", "Bonjour, que sais-tu faire ?"); await page.click(".ab-test .btn.primary"); await page.waitForSelector(".ab-test .msg.assistant", { timeout: 20000 }); }, settleMs: 1200 },
  { id: "web/agent-builder-source", title: "Éditeur d'agent : vue source (SOUL.md, droits en YAML, sous-agents en Markdown), validation et différences avant d'enregistrer", path: "/agents/?name=coder", viewport: { width: 1360, height: 820 }, waitFor: ".ab-bar select", prepare: async ({ page }) => { await page.click("text=Source"); await page.click("text=agents/relecteur.md"); await page.fill("textarea", "---\ndescription: Relit un diff sans rien modifier\ntools: [file, search]\nmax_rounds: 12\n---\nTu es un relecteur exigeant. Cherche les bogues, pas le style.\n"); await page.click("text=Valider et comparer"); }, settleMs: 800 },
  { id: "web/settings-system", title: "Réglages : système, avec « Redémarrer le serveur » (relit config.yaml, par exemple après l'ajout d'un modèle)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Système")({ page });
      await page.getByRole("button", { name: "Redémarrer le serveur" }).waitFor();
    }, settleMs: 800 },
  { id: "web/settings-doctor-live", title: "Réglages : système, « Essayer mes comptes » dans le Docteur (chaque accès sert une fois, avec le coût total)", path: "/settings/", compare: true, prepare: async ({ page }) => {
      await tab("Système")({ page });
      await page.getByRole("button", { name: "Essayer mes comptes", exact: true }).click();
      await page.getByText(/marchent|Tout marche/).waitFor({ timeout: 20_000 });
      await page.locator(".card-title", { hasText: "Docteur" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
    }, settleMs: 600 },
  { id: "web/settings-month", title: "Réglages : usage, « Bilan du mois » (total, modèles, et où un modèle moins cher aurait pu suffire)", path: "/settings/?tab=analytics&month=2026-11", before: fakeMonth(), waitFor: "text=Bilan du mois", settleMs: 800 },
  { id: "web/settings-month-mobile", title: "Réglages : « Bilan du mois », sur téléphone", path: "/settings/?tab=analytics&month=2026-11", viewport: { width: 390, height: 844 }, mobile: true, scale: 2, before: fakeMonth(), waitFor: "text=Bilan du mois", prepare: async ({ page }) => {
      await page.getByText("Bilan du mois").first().evaluate((el) => { el.scrollIntoView({ block: "start" }); });
    }, settleMs: 800 },
  { id: "web/settings-organization", title: "Réglages : organisation, vue d'ensemble (mode de déploiement, utilisateurs)", path: "/settings/", prepare: tab("Organisation"), waitFor: "text=Mode de déploiement", settleMs: 1200 },
  { id: "web/settings-model-edit", title: "Réglages : modifier un modèle déclaré (nom affiché, contexte, prix, capacités) ; l'alias, clé des routages, ne change pas", path: "/settings/", before: fakeDeclaredModel(), prepare: async ({ page }) => {
      await tab("Modèles")({ page });
      const card = page.locator(".mdl-card", { hasText: "Claude Sonnet" });
      await card.getByRole("button", { name: "Modifier" }).click();
      await card.locator("form").evaluate((el) => el.scrollIntoView({ block: "center" }));
    }, settleMs: 900 },
  { id: "web/settings-models-routing", title: "Réglages : modèles, avec en bas l'écran dédié « Secours et routage automatique »", path: "/settings/", prepare: async ({ page }) => {
      await tab("Modèles")({ page });
      await more(page);
      await page.locator(".card-title", { hasText: "Secours et routage automatique" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
    }, settleMs: 900 },
  { id: "web/settings-ranking", title: "Réglages : modèles, carte « Classement par capacité » (les listes mettent en haut les plus capables d'après Artificial Analysis ; clé d'API à coller sur place, sinon table intégrée)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Modèles")({ page });
      await more(page);
      await page.locator(".card-title", { hasText: "Classement par capacité" }).evaluate((el) => el.scrollIntoView({ block: "center" }));
    }, settleMs: 900 },
  { id: "web/settings-system-server", title: "Réglages : système, avec en bas l'écran dédié « Serveur et maintenance » (adresse d'écoute, mises à jour, télémétrie, registres)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Système")({ page });
      await more(page);
      await page.locator(".card-title", { hasText: "Serveur et maintenance" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
    }, settleMs: 900 },
  { id: "web/settings-studio", title: "Réglages : système, écran dédié « Studio » (draw.io, Mermaid, Excalidraw et ffmpeg se téléchargent depuis leurs sources officielles, empreintes vérifiées)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Système")({ page });
      await page.locator(".card-title", { hasText: "Studio" }).first().evaluate((el) => el.scrollIntoView({ block: "start" }));
    }, settleMs: 900 },
  { id: "web/settings-skills-config", title: "Réglages : skills, avec en bas l'écran dédié aux réglages des skills (hub, création par l'agent, curateur)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Skills")({ page });
      await page.locator(".card-title", { hasText: "Réglages des skills" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
    }, settleMs: 900 },
  { id: "web/settings-plugins-config", title: "Réglages : plugins, avec en bas l'écran dédié aux réglages des plugins", path: "/settings/", prepare: async ({ page }) => {
      await tab("Plugins")({ page });
      await page.locator(".card-title", { hasText: "Réglages des plugins" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
    }, settleMs: 900 },
  { id: "web/settings-mcp-drawio", title: "Réglages : MCP, catalogue « Recommandés », catégorie Design : draw.io (mode distant ou local au choix), Excalidraw et Mermaid", path: "/settings/", prepare: async ({ page }) => {
    await tab("MCP")({ page });
    await page.getByLabel("Mode de draw.io").evaluate((el) => el.scrollIntoView({ block: "center" }));
  }, settleMs: 800 },
  { id: "web/settings-mcp-add", title: "Réglages : MCP, formulaire « Ajouter un serveur MCP » (champs espacés, sélecteur distant ou local)", path: "/settings/", prepare: async ({ page }) => {
    await tab("MCP")({ page });
    await page.locator(".card-title", { hasText: "Ajouter un serveur MCP" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
  }, settleMs: 800 },
  { id: "web/settings-mcp-limits", title: "Réglages : MCP, avec en bas l'écran dédié « Limites et sécurité des serveurs MCP »", path: "/settings/", prepare: async ({ page }) => {
      await tab("MCP")({ page });
      await page.locator(".card-title", { hasText: "Limites et sécurité" }).evaluate((el) => el.scrollIntoView({ block: "start" }));
    }, settleMs: 900 },
  { id: "web/settings-org-identity", title: "Réglages : organisation, écran dédié « Identité et SSO » (connexion et rôles ; groupes, SCIM et le reste sous « Avancé »)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Organisation")({ page });
      await page.getByRole("tab", { name: "Identité et SSO" }).click();
      await page.getByText("Utilisateurs autorisés").first().waitFor();
    }, settleMs: 800 },
  { id: "web/settings-org-budgets", title: "Réglages : organisation, écran dédié « Plafonds et budgets » (par tour, par jour, par utilisateur)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Organisation")({ page });
      await page.getByRole("tab", { name: "Plafonds et budgets" }).click();
      await page.locator(".cfg-set").first().waitFor();
    }, settleMs: 800 },
  { id: "web/settings-org-audit", title: "Réglages : organisation, écran dédié « Audit et conservation » (journal d'audit, conservation, copies de la base)", path: "/settings/", viewport: { width: 1280, height: 1100 }, prepare: async ({ page }) => {
      await tab("Organisation")({ page });
      await page.getByRole("tab", { name: "Audit et conservation" }).click();
      await page.getByText("Journal d'audit").first().waitFor();
    }, settleMs: 1200 },
  { id: "web/settings-harness-account", title: "Réglages : installation d'un harnais externe (npm), connexion à son compte (navigateur, SSO, jeton d'abonnement) et ressources allouées", path: "/settings/", prepare: async ({ page }) => {
      await tab("Système")({ page });
      const panel = page.locator(".panel", { hasText: "Harnais externes : compte" });
      await panel.waitFor();
      await panel.getByText("non connecté").waitFor();
      for (const sm of await panel.locator("summary").all()) await sm.click();
      await panel.scrollIntoViewIfNeeded();
    }, settleMs: 800 },
  { id: "web/settings-agent-avatar", title: "Réglages : le personnage en pixel art d'un agent (tenue, peau, coiffure, visage, accessoire)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Agents")({ page });
      await page.getByRole("button", { name: "Changer le personnage de coder" }).click();
      await page.getByRole("button", { name: "Enregistrer" }).waitFor();
    }, settleMs: 800 },
  { id: "web/settings-import", title: "Réglages : automatisations, reprise d'un autre agent et projets de départ", path: "/settings/", prepare: async ({ page }) => {
      await tab("Système")({ page });
      await more(page);
      await page.locator(".panel", { hasText: "Reprendre un autre agent" }).waitFor();
      await page.locator(".panel", { hasText: "Automatisations" }).scrollIntoViewIfNeeded();
    }, settleMs: 800 },
  { id: "web/settings-plugins", title: "Réglages : plugins et marketplace (Hermes Agent, Claude Code, vos sources)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Plugins")({ page });
      await page.waitForSelector('.panel :text("Marketplace")');
      await page.waitForSelector(".rows :text-matches('agenda-demo')", { timeout: 20_000 });
      await page.locator(".panel", { hasText: "Marketplace" }).scrollIntoViewIfNeeded();
    }, settleMs: 800 },
  { id: "web/settings-plugins-mobile", title: "Réglages : plugins et marketplace sur téléphone (rien ne déborde à droite)", path: "/settings/", mobile: true, viewport: { width: 390, height: 844 }, prepare: async ({ page }) => {
      await tab("Plugins")({ page });
      await page.waitForSelector('.panel :text("Marketplace")');
      await page.waitForSelector(".rows :text-matches('agenda-demo')", { timeout: 20_000 });
      await page.locator(".panel", { hasText: "Marketplace" }).scrollIntoViewIfNeeded();
    }, settleMs: 800 },
  { id: "web/settings-plugins-installed-mobile", title: "Réglages : plugins installés sur téléphone (nom, version et pastilles passent à la ligne, l'interrupteur reste en haut à droite)", path: "/settings/", mobile: true, viewport: { width: 390, height: 844 }, prepare: async ({ page }) => {
      await tab("Plugins")({ page });
      await page.waitForSelector(".rows .switch", { timeout: 20_000 });
    }, settleMs: 800 },
  { id: "web/mod-theme", title: "Mod d'interface : thème bleu nuit et ligne d'état (plugin « nuit-bleue »)", path: "/", prepare: async (ctx) => {
      await setPlugin("nuit-bleue", true)(ctx);
      await openSession("Architecture du dépôt", "carte du dépôt")(ctx);
      await ctx.page.waitForSelector(".mod-status", { timeout: 20_000 });
    }, after: setPlugin("nuit-bleue", false), settleMs: 800 },
  { id: "web/mod-preview", title: "Plugins : un mod installé s'essaie 30 s avant d'être activé (« Essayer 30 s », puis Garder ou Annuler)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Plugins")({ page });
      await page.getByRole("listitem").filter({ hasText: "nuit-bleue" }).getByRole("button", { name: "Essayer 30 s" }).click();
      await page.waitForSelector(".mod-preview", { timeout: 20_000 });
    }, settleMs: 800 },
  { id: "web/mod-panel", title: "Mod d'interface : panneau isolé à droite du chat (plugin « tableau-session », autorisé par l'humain)", path: "/", prepare: async (ctx) => {
      await setPlugin("tableau-session", true)(ctx);
      await ctx.page.evaluate(async () => {
        const t = await (await fetch("/auth/web/session", { method: "POST", headers: { "X-Neo-Web": "1" } })).json();
        const r = await fetch("/api/dashboard/agent-plugins/tableau-session/mod/panels/consent", { method: "POST", headers: { Authorization: `Bearer ${t.access_token}` } });
        if (!r.ok) throw new Error(`consentement : HTTP ${r.status}`);
        window.dispatchEvent(new Event("neo:mods"));
      });
      await openSession("Architecture du dépôt", "carte du dépôt")(ctx);
      await ctx.page.waitForSelector(".mod-dock-toggle", { timeout: 20_000 });
      await ctx.page.click(".mod-dock-toggle");
      await ctx.page.frameLocator(".mod-dock-frame").locator("dd").first().waitFor({ timeout: 20_000 });
    }, after: setPlugin("tableau-session", false), settleMs: 800 },
  { id: "web/mod-hooks", title: "Plugins : un mod propose un panneau et un hook, rien n'est actif sans un clic (« Autoriser l'exécution », « Ajouter ce hook »)", path: "/settings/", prepare: async ({ page }) => {
      await tab("Plugins")({ page });
      await page.waitForSelector(".mod-details", { timeout: 20_000 });
      await page.locator(".mod-details").first().scrollIntoViewIfNeeded();
    }, settleMs: 800 },
];

const PROMPT = "❯";

/** Les captures que la documentation en anglais ne montre pas : elles restent en français seulement. */
const FRENCH_ONLY = new Set([
  "chat-mobile-settings", "artifacts-mobile", "artifacts-light", "studio-diagram-mobile", "studio-markdown-mobile", "studio-excalidraw-mobile",
  "help", "office-mobile", "today-light", "oracle-mobile", "kanban-tools-mobile", "kanban-task-tools-mobile", "files-git-mobile",
  "settings-skills-mobile", "settings-provider-budgets-mobile", "settings-routing-mobile", "settings-mcp-oauth-address-mobile",
  "settings-mcp-catalog-mobile", "settings-month-mobile", "settings-plugins-mobile", "settings-plugins-installed-mobile",
].map((name) => `web/${name}`));

/** Les captures en anglais, `<nom>-en` : la même scène, l'interface et les données traduites (english.mjs). */
WEB_SHOTS.push(...WEB_SHOTS.filter((s) => !FRENCH_ONLY.has(s.id)).map((s) => ({ ...s, id: `${s.id}-en`, title: `En anglais. ${s.title}`, locale: "en-US", english: true })));

export const CLI_SHOTS = [
  {
    id: "cli/repl",
    title: "CLI : conversation dans le terminal (enseigne, ligne d'état, réponse, /sessions)",
    cols: 100, rows: 46,
    cmd: ["{bin}"],
    steps: [
      { expect: PROMPT, send: "Peux-tu résumer l'architecture du dépôt ?\r" },
      { expect: PROMPT, fresh: true, pause: 0.5, send: "/sessions 4\r" },
      { expect: PROMPT, fresh: true, pause: 0.5 },
    ],
  },
  {
    id: "cli/help",
    title: "CLI : /help, les commandes du REPL",
    cols: 100, rows: 60,
    cmd: ["{bin}"],
    steps: [{ expect: PROMPT, send: "/help\r" }, { expect: PROMPT, fresh: true, pause: 0.4 }],
  },
  {
    id: "cli/input",
    title: "CLI : un fichier joint avec @, une commande lancée avec !, dont l'agent voit la sortie",
    cols: 100, rows: 46,
    cmd: ["{bin}"],
    steps: [
      { expect: PROMPT, send: "!ls docs src\r" },
      { expect: "next message", pause: 0.4, send: "Résume le dépôt d'après @docs/arch\t" },
      { pause: 0.5, send: "\r" },
      { expect: "out tokens", pause: 0.6 },
    ],
  },
  {
    id: "cli/local",
    title: "CLI : neo --tools local, l'agent dans un dossier de la machine ; une carte pour chaque changement et chaque commande",
    cols: 100, rows: 40, open: true,
    cmd: ["{bin}", "--tools", "local"],
    steps: [
      { expect: PROMPT, send: "Change le message d'accueil du programme\r" },
      { expect: "(default) >", pause: 0.5, send: "o\r" },
      { expect: "(default) >", fresh: true, pause: 0.5 },
    ],
  },
  {
    id: "cli/remote",
    title: "CLI : neo --server, la même conversation tenue par un neo qui tourne ailleurs",
    cols: 100, rows: 46, remote: true,
    cmd: ["{bin}", "--server", "{server}"],
    steps: [
      { expect: PROMPT, send: "Peux-tu résumer l'architecture du dépôt ?\r" },
      { expect: "out tokens", pause: 0.6, send: "/status\r" },
      { expect: PROMPT, fresh: true, pause: 0.5 },
    ],
  },
  {
    id: "cli/computer-share",
    title: "CLI : neo computer share, l'ordinateur prêté à une conversation, geste par geste",
    cols: 100, rows: 17, lent: true, remote: true, needs: "/usr/bin/Xvfb",
    cmd: ["{bin}", "computer", "share", "--server", "{server}", "--name", "portable"],
    steps: [{ expect: "wait 1 s", pause: 0.8 }],
  },
  {
    id: "cli/status",
    title: "CLI : /status et /context, où en est la conversation et ce qui remplit sa fenêtre de contexte",
    cols: 100, rows: 60,
    cmd: ["{bin}"],
    steps: [
      { expect: PROMPT, send: "Peux-tu résumer l'architecture du dépôt ?\r" },
      { expect: PROMPT, fresh: true, pause: 0.6, send: "/status\r" },
      { expect: PROMPT, fresh: true, pause: 0.4, send: "/context\r" },
      { expect: PROMPT, fresh: true, pause: 0.4 },
    ],
  },
  {
    id: "cli/effort",
    title: "CLI : /effort, un panneau de LED allumé jusqu'au niveau choisi, d'autant plus vif que l'effort est élevé ; « m » bascule le mode Matrix",
    cols: 100, rows: 34, tools: true, open: true,
    cmd: ["{bin}", "-m", "raisonnement"],
    steps: [
      { expect: PROMPT, send: "/effort\r" },
      { expect: "Effort", fresh: true, pause: 0.4, send: "\x1b[C" },
      { pause: 1.2 },
    ],
  },
  {
    id: "cli/matrix",
    title: "CLI : une dispersion en cours (mode Matrix), une ligne par phase et un signe par agent",
    cols: 100, rows: 40, tools: true, open: true,
    cmd: ["{bin}"],
    steps: [
      { expect: PROMPT, send: "Audite les modules du dépôt en mode Matrix\r" },
      { expect: "Vérification", pause: 1.5 },
    ],
  },
  {
    id: "cli/code",
    title: "CLI : /code, le choix du dépôt ; taper filtre la liste, puis viennent la branche et l'environnement",
    cols: 100, rows: 34, code: true, open: true,
    cmd: ["{bin}"],
    steps: [
      { expect: PROMPT, send: "/code\r" },
      { expect: "type to filter", pause: 0.3, send: "\x1b[B" },
      { pause: 0.4 },
    ],
  },
  {
    id: "cli/code-session",
    title: "CLI : une session de code, de la branche choisie aux changements à pousser",
    cols: 100, rows: 60, code: true, open: true,
    cmd: ["{bin}"],
    steps: [
      { expect: PROMPT, send: "/code atelier/boutique main\r" },
      { expect: "3/3", pause: 0.5, send: "\r" },
      { expect: "is cloned", pause: 0.5, send: "Ajoute une limite d'essais sur la connexion\r" },
      { expect: "si vous le souhaitez", pause: 0.8, send: "/code\r" },
      { expect: "not pushed", pause: 0.5 },
    ],
  },
  {
    id: "cli/code-review",
    title: "CLI : la relecture d'une PR, le brouillon des commentaires avant l'envoi",
    cols: 100, rows: 50, code: true, open: true,
    cmd: ["{bin}"],
    steps: [
      { expect: PROMPT, send: "/code review atelier/boutique#15\r" },
      { expect: "avant de les envoyer", pause: 0.8, send: "/code comments\r" },
      { expect: "/code send sends them", pause: 0.5 },
    ],
  },
  {
    id: "cli/sessions",
    title: "CLI : neo sessions list",
    cols: 100, rows: 14,
    cmd: ["{bin}", "sessions", "list", "-n", "6"],
    steps: [],
  },
  {
    id: "cli/oracle",
    title: "CLI : neo oracle, réglages, notes et tableau du travail d'Oracle",
    cols: 100, rows: 18,
    cmd: ["{bin}", "oracle"],
    steps: [],
  },
  {
    id: "cli/mcp-serve",
    title: "CLI : neo mcp serve --help, ouvrir ce neo à un autre agent",
    cols: 142, rows: 14,
    cmd: ["{bin}", "mcp", "serve", "--help"],
    steps: [],
  },
  {
    id: "cli/doctor",
    title: "CLI : neo doctor",
    cols: 100, rows: 16,
    cmd: ["{bin}", "doctor"],
    steps: [],
  },
  {
    id: "cli/doctor-live",
    title: "CLI : neo doctor --live, chaque modèle déclaré répond pour de vrai, avec sa durée et le coût total",
    cols: 100, rows: 26, compare: true, grace: 40,
    cmd: ["{bin}", "doctor", "--live"],
    steps: [],
  },
  {
    id: "cli/eval",
    title: "CLI : neo eval -m, les mêmes cas sur trois modèles, puis qualité, durée et coût",
    cols: 100, rows: 20, compare: true, grace: 40,
    cmd: ["{bin}", "eval", "{home}/cas.yaml", "-m", "rapide,approfondi,local"],
    steps: [],
  },
  {
    id: "cli/eval-benchmark",
    title: "CLI : un banc d'essai (format 2), chaque essai dans un dossier à part, puis les mesures par configuration",
    cols: 104, rows: 22, compare: true, grace: 60,
    cmd: ["{bin}", "eval", "{home}/banc.yaml"],
    steps: [],
  },
];

/** Celles de la CLI, dont l'interface est déjà en anglais : les mêmes étapes, sur des données en anglais (`words`). */
CLI_SHOTS.push(...CLI_SHOTS.filter((s) => !["cli/doctor", "cli/mcp-serve"].includes(s.id)).map((s) => ({ ...s, id: `${s.id}-en`, title: `En anglais. ${s.title}`, cmd: words.to(s.cmd), steps: words.to(s.steps) })));
