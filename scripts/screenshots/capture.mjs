#!/usr/bin/env node
// Régénère les captures d'écran de la WebUI et de la CLI dans docs/assets/screenshots/.
//
//   node capture.mjs                 tout (web + cli), binaires de target/debug
//   node capture.mjs --only web      seulement la WebUI   (--only cli : seulement la CLI)
//   node capture.mjs --only web/today   une seule capture (id du manifeste) ; plusieurs : --only web/a,web/b
//   node capture.mjs --lang en       seulement les captures en anglais, <nom>-en (--lang fr : les autres)
//   node capture.mjs --release       binaires de target/release
//   node capture.mjs --layout        en plus, signale les défauts de mise en page de chaque écran (audit-layout.mjs)
//   node capture.mjs --check         vérifie le manifeste et les liens Markdown (sans rien lancer)
//
// Rien d'externe : un neo-server jetable (dossier de données temporaire), un faux modèle local (mock-llm.mjs),
// des données de démonstration (seed.mjs), Chromium piloté par Playwright. Voir README.md.

import { spawn } from "node:child_process";
import { chown, copyFile, mkdtemp, mkdir, rm, writeFile, readFile, readdir, stat } from "node:fs/promises";
import { existsSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { startRelay } from "./shell-relay.mjs";
import { startMockGithub } from "./mock-github.mjs";
import { startMockGitlab } from "./mock-gitlab.mjs";
import { startMockLlm } from "./mock-llm.mjs";
import { connect } from "./client.mjs";
import { seed, seedCode, prepareHome } from "./seed.mjs";
import { WEB_SHOTS, CLI_SHOTS, VIEWPORT, SCALE } from "./shots.mjs";
import { renderTerminal } from "./render-cli.mjs";
import { inEnglish, translateDemo, words } from "./english.mjs";
import { layout } from "./audit-layout.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, "../..");
const OUT = path.join(ROOT, "docs/assets/screenshots");
const LOGIN = "demo@example.com";
/** L'utilisateur « nobody » des systèmes Unix. */
const NOBODY = 65534;

const args = process.argv.slice(2);
const flag = (n) => args.includes(`--${n}`);
const opt = (n) => (args.includes(`--${n}`) ? args[args.indexOf(`--${n}`) + 1] : undefined);
const only = opt("only");
const profileDir = flag("release") ? "release" : "debug";
const BIN = (n) => path.join(ROOT, "target", profileDir, n);

const lang = opt("lang");
const isEnglish = (id) => id.endsWith("-en");
const wanted = (id) => (!lang || (lang === "en") === isEnglish(id)) && (!only || only.split(",").some((o) => o === id || `${o}-en` === id || id.startsWith(`${o}/`)));

// ---------------------------------------------------------------- vérification (--check)

/** Les pages en anglais : le README, et `docs/` sauf `docs/fr/`. */
const isEnglishPage = (file) => file === "README.md" || (file.startsWith(`docs${path.sep}`) && !file.startsWith(path.join("docs", "fr") + path.sep));

/** Les images du manifeste existent, et chaque image référencée par un Markdown du dépôt existe. */
async function check() {
  const problems = [];
  const manifestPath = path.join(OUT, "manifest.json");
  if (!existsSync(manifestPath)) problems.push("docs/assets/screenshots/manifest.json est absent : lancez `node capture.mjs`.");
  else {
    const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
    const declared = new Set(Object.keys(manifest.shots));
    const expected = [...WEB_SHOTS, ...CLI_SHOTS].map((s) => s.id);
    for (const id of expected) if (!declared.has(id)) problems.push(`capture « ${id} » absente du manifeste : relancez la capture.`);
    for (const id of declared) if (!expected.includes(id)) problems.push(`« ${id} » est dans le manifeste mais plus dans shots.mjs.`);
    for (const [id, s] of Object.entries(manifest.shots)) if (!existsSync(path.join(OUT, s.file))) problems.push(`fichier manquant pour « ${id} » : ${s.file}`);
  }
  const md = [];
  const walk = async (dir) => {
    for (const e of await readdir(dir, { withFileTypes: true })) {
      if (["node_modules", "target", ".git", "out", ".next", "upstream"].includes(e.name)) continue;
      const p = path.join(dir, e.name);
      if (e.isDirectory()) await walk(p);
      else if (e.name.endsWith(".md")) md.push(p);
    }
  };
  await walk(ROOT);
  for (const f of md) {
    // Le code (bloc ou en ligne) montre des exemples de chemins : ce ne sont pas des liens.
    const text = (await readFile(f, "utf8")).replace(/```[\s\S]*?```/g, "").replace(/`[^`\n]*`/g, "");
    for (const m of text.matchAll(/(?:!\[[^\]]*\]\(|(?:src|srcset)=")((?:\.\.?\/)*(?:docs\/)?assets\/screenshots\/[^)"\s]+)/g)) {
      const target = path.resolve(path.dirname(f), m[1]);
      if (!existsSync(target)) problems.push(`${path.relative(ROOT, f)} : image introuvable ${m[1]}`);
      const english = target.replace(/\.png$/, "-en.png");
      if (isEnglishPage(path.relative(ROOT, f)) && !target.endsWith("-en.png") && existsSync(english)) problems.push(`${path.relative(ROOT, f)} : une page en anglais montre ${path.basename(target)}, prenez ${path.basename(english)}`);
    }
  }
  if (problems.length) {
    console.error(problems.map((p) => `✗ ${p}`).join("\n"));
    process.exit(1);
  }
  console.log("✓ captures d'écran : manifeste, fichiers et liens Markdown cohérents");
}

// ---------------------------------------------------------------- pile de démonstration

async function waitFor(fn, what, ms = 30_000) {
  const end = Date.now() + ms;
  let last;
  while (Date.now() < end) {
    try {
      if (await fn()) return;
    } catch (e) {
      last = e;
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`${what} : délai dépassé${last ? ` (${last.message})` : ""}`);
}

async function freePort() {
  const { createServer } = await import("node:net");
  return new Promise((resolve) => {
    const s = createServer().listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => resolve(port));
    });
  });
}

/** Configuration du serveur de démonstration : un faux modèle local, deux modèles nommés, les salons, aucun outil. */
function configYaml(llmPort, serverPort, roots, claudeCmd) {
  return `auth:
  allowed_logins: ["${LOGIN}"]
server:
  listen: 127.0.0.1:${serverPort}
llm:
  base_url: http://127.0.0.1:${llmPort}/v1
  model: demo-model
  api_key_env: DEMO_API_KEY
default_model: rapide
models:
  rapide:
    provider: default
    model: demo-model
    context_window: 128000
  raisonnement:
    provider: default
    model: demo-model
    context_window: 200000
    supports_reasoning: true
providers:
  claude-code:
    kind: engine-claude-code
    command: ${claudeCmd}
memory:
  consolidation: { enabled: true, interval_days: 7, min_entries: 3 }
tools:
  enabled: false
  roots:
    - { name: projets, path: ${roots}, mode: rw }
kanban:
  dispatch: false
plugins:
  install:
    enabled: true
`;
}

/** `opts.patchConfig(yaml)` : change le config.yaml de démonstration avant le démarrage (tests de bout en bout). */
export async function startStack(opts = {}) {
  // Chemin fixe : `neo doctor` l'affiche (« data folder … »), il ne doit pas changer d'une génération à l'autre.
  const home = opts.home ?? path.join(os.tmpdir(), "neo-demo");
  await rm(home, { recursive: true, force: true });
  await mkdir(home, { recursive: true });
  const mock = await startMockLlm(0, { english: opts.english, words: opts.words });
  const port = await freePort();
  const say = opts.words?.to ?? ((x) => x);
  const roots = await prepareHome(home, say);
  // Faux `claude` : rien d'externe, jamais connecté (l'écran de connexion des harnais s'affiche sans compte réel).
  const claudeCmd = path.join(home, "fake-claude");
  await writeFile(claudeCmd, '#!/bin/sh\nif [ "$1 $2" = "auth status" ]; then echo \'{"loggedIn":false}\'; exit 1; fi\nexit 1\n', { mode: 0o755 });
  await writeFile(path.join(home, "config.yaml"), say((opts.patchConfig ?? ((y) => y))(configYaml(mock.port, port, roots, claudeCmd))));
  const webDir = path.join(ROOT, "web/out");
  if (!existsSync(path.join(webDir, "index.html"))) throw new Error("web/out est absent : lancez `cd web && npm ci && npm run build`.");
  // Le jeton GitHub de la machine ne sert jamais ici : le mode Code parle à un faux GitHub, ou à rien.
  const { GITHUB_TOKEN: _a, GH_TOKEN: _b, ...clean } = process.env;
  const env = { ...clean, ...opts.env, NEO_HOME: home, NEO_WEB_DIR: webDir, DEMO_API_KEY: "demo", RUST_LOG: "warn", HOME: home };
  const server = spawn(BIN("neo-server"), [], { env, stdio: ["ignore", "pipe", "pipe"] });
  let log = "";
  server.stdout.on("data", (d) => (log += d));
  server.stderr.on("data", (d) => (log += d));
  server.on("exit", (c) => c && console.error(`neo-server s'est arrêté (code ${c})\n${log}`));
  const origin = `http://127.0.0.1:${port}`;
  await waitFor(async () => (await fetch(`${origin}/`)).ok, "démarrage du serveur");
  return {
    home, origin, env, mock, words: opts.words,
    async stop() {
      server.kill("SIGTERM");
      await mock.close();
      await rm(home, { recursive: true, force: true });
    },
  };
}

// ---------------------------------------------------------------- captures

/** Les captures qui n'ont pas abouti : les autres continuent, et la commande finit en échec. */
const failed = [];

async function webShots(shots, demo, codeDemo, screenDemo, compareDemo) {
  const { chromium } = await import("playwright");
  const browser = await chromium.launch({ args: ["--no-sandbox"], executablePath: process.env.CHROMIUM_PATH || undefined });
  const done = {};
  for (const shot of shots) {
    // Une capture qui a besoin d'un élément absent de cette machine (draw.io) est sautée : son entrée reste.
    if (shot.needsEnv && !process.env[shot.needsEnv]) {
      console.log(`- ${shot.id} sautée : ${shot.needsEnv} n'est pas défini (voir scripts/screenshots/README.md)`);
      continue;
    }
    if (shot.needs && !existsSync(shot.needs)) {
      console.log(`- ${shot.id} sautée : ${shot.needs} est absent (voir scripts/screenshots/README.md)`);
      continue;
    }
    const { stack, data } = shot.code ? await codeDemo() : shot.screen ? await screenDemo() : shot.compare ? await compareDemo() : demo;
    const vp = shot.viewport ?? VIEWPORT;
    const context = await browser.newContext({
      viewport: vp,
      deviceScaleFactor: shot.scale ?? SCALE,
      extraHTTPHeaders: { "Tailscale-User-Login": LOGIN },
      colorScheme: shot.theme === "light" ? "light" : "dark",
      locale: shot.locale ?? "fr-FR",
      timezoneId: "Europe/Paris",
      isMobile: !!shot.mobile,
      hasTouch: !!shot.mobile,
    });
    await context.addInitScript(({ theme, rail }) => {
      try {
        localStorage.setItem("neo.theme", theme);
        localStorage.setItem("neo.rail.collapsed", rail ? "1" : "0");
      } catch {}
    }, { theme: shot.theme ?? "dark", rail: shot.rail === "collapsed" });
    if (shot.before) await shot.before({ context, data, stack });
    const page = shot.english ? await inEnglish(await context.newPage()) : await context.newPage();
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    // Une page pré-rendue dans une autre langue que celle du visiteur : React la refait (erreur d'hydratation).
    page.on("console", (m) => { if (m.type() === "error" && /hydrat/i.test(m.text())) errors.push(m.text()); });
    await page.goto(`${stack.origin}${typeof shot.path === "function" ? shot.path({ data }) : shot.path}`, { waitUntil: "load" });
    await page.waitForSelector("body[data-ready], .chat-layout, .page, main, .app", { timeout: 20_000 }).catch(() => undefined);
    try {
      if (shot.prepare) await shot.prepare({ page, data, stack });
      if (shot.waitFor) await page.waitForSelector(shot.waitFor, { timeout: 20_000 });
    } catch (e) {
      // Ce que la page disait au moment de l'échec : « délai dépassé » seul n'apprend rien.
      const said = await page.evaluate(() => [...document.querySelectorAll("main .error, main .note, .toast, [role=alert], main .ab-test-log")].map((el) => el.innerText.trim()).filter(Boolean).join(" | ")).catch(() => "");
      console.error(`✗ ${shot.id} : ${said || "aucun message dans la page"}\n  ${e.message.split("\n").slice(0, 4).join("\n  ")}`);
      failed.push(shot.id);
      if (shot.after) await shot.after({ page, data, stack }).catch(() => undefined);
      await context.close();
      continue;
    }
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(shot.settleMs ?? 500);
    // L'écran vide s'ouvre sur une averse d'une seconde (web/public/mascot/idle.svg) : on attend le visage.
    if (await page.locator('img.mascot[src*="idle"]').count()) await page.waitForTimeout(1600);
    if (shot.english) for (const text of await translateDemo(page)) console.warn(`  ! encore en français dans ${shot.id} : ${text}`);
    const file = `web/${shot.id.split("/")[1]}.png`;
    await mkdir(path.dirname(path.join(OUT, file)), { recursive: true });
    await page.screenshot({ path: path.join(OUT, file), fullPage: false, animations: "disabled" });
    if (flag("layout")) for (const [kind, list] of Object.entries(await page.evaluate(layout))) for (const x of list) console.warn(`  ◫ ${kind} : ${x}`);
    if (shot.after) await shot.after({ page, data, stack });
    if (errors.length) console.warn(`  ! erreurs de page pour ${shot.id} : ${errors[0]}`);
    done[shot.id] = { file, title: shot.title, kind: "web", theme: shot.theme ?? "dark", viewport: `${vp.width}x${vp.height}` };
    console.log(`✓ ${shot.id}`);
    await context.close();
  }
  await browser.close();
  return done;
}

/** Démarre un vrai démon d'outils dans `run`. Il refuse `root` : il tourne alors sous un compte sans droits. */
async function startDaemon(run) {
  const socket = path.join(run, "tools.sock");
  await mkdir(path.join(run, "ws"), { recursive: true });
  const root = process.getuid?.() === 0;
  if (root) for (const d of [run, path.join(run, "ws")]) await chown(d, NOBODY, NOBODY);
  const daemon = spawn(BIN("neo-toolrunner"), ["--socket", socket, "--workspaces", path.join(run, "ws")], { stdio: "ignore", env: {}, ...(root ? { uid: NOBODY, gid: NOBODY } : {}) });
  daemon.on("error", () => undefined);
  await waitFor(async () => existsSync(socket), "démarrage du démon d'outils (cargo build -p neo-tools)");
  return { socket, stop: () => daemon.kill() };
}

/** Un serveur à part pour le mode Code : un faux GitHub, un faux GitLab, un vrai démon d'outils, et de vraies sessions. */
export async function codeStack(opts = {}) {
  const base = path.join(opts.dir ?? os.tmpdir(), "neo-demo-code");
  await rm(base, { recursive: true, force: true });
  await mkdir(base, { recursive: true });
  const [hub, lab] = await Promise.all([startMockGithub(path.join(base, "github"), opts.words?.to), startMockGitlab(path.join(base, "gitlab"), opts.words?.to)]);
  const run = path.join(base, "demon");
  const daemon = await startDaemon(run);
  const socket = path.join(base, "relais.sock");
  const relay = await startRelay({ socket, daemon: daemon.socket, workspaces: path.join(run, "ws"), uid: process.getuid?.() === 0 ? NOBODY : undefined });
  const stack = await startStack({
    home: path.join(base, "donnees"),
    words: opts.words,
    env: { GITHUB_TOKEN: hub.token, GITLAB_TOKEN: lab.token, NEO_VAULT_KEY: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=" },
    patchConfig: (y) => `${y.replace("tools:\n  enabled: false", `tools:\n  enabled: true\n  socket: ${socket}`)}code:\n  api_url: ${hub.url}\n  web_url: ${hub.url}\n  gitlab: { web_url: "${lab.url}" }\napprovals:\n  mode: "off"\n`,
  });
  return {
    ...stack,
    async stop() {
      await stack.stop();
      relay.close();
      daemon.stop();
      await Promise.all([hub.close(), lab.close()]);
      await rm(base, { recursive: true, force: true });
    },
  };
}

/**
 * Un serveur à part, dont l'agent a un écran : un vrai Xvfb et un vrai LibreOffice, servis par l'exemple `screen_demo`
 * (le démon d'outils sans cgroup, que peu de machines de développement délèguent).
 */
export async function screenStack(opts = {}) {
  const base = path.join(os.tmpdir(), "neo-demo-ecran");
  await rm(base, { recursive: true, force: true });
  const [socket, ws, homes, apps] = ["outils.sock", "ws", "bureaux", "programmes"].map((n) => path.join(base, n));
  for (const d of [ws, homes, apps]) await mkdir(d, { recursive: true });
  await copyFile("/usr/share/applications/libreoffice-calc.desktop", path.join(apps, "libreoffice-calc.desktop"));
  const root = process.getuid?.() === 0;
  if (root) for (const d of [base, ws, homes, apps]) await chown(d, NOBODY, NOBODY);
  const daemon = spawn(BIN("examples/screen_demo"), [socket, ws, homes, apps], { stdio: "ignore", env: { PATH: "/usr/bin:/bin" }, ...(root ? { uid: NOBODY, gid: NOBODY } : {}) });
  daemon.on("error", () => undefined);
  await waitFor(async () => existsSync(socket), "démarrage de l'écran de démonstration (cargo build -p neo-tools --example screen_demo)");
  const stack = await startStack({
    home: path.join(base, "donnees"),
    ...opts,
    patchConfig: (y) => `${y.replace("tools:\n  enabled: false", `tools:\n  enabled: true\n  socket: ${socket}`)}computer:\n  desktop: { enabled: true }\n  share: { enabled: true }\n`,
  });
  return {
    ...stack,
    homes,
    async stop() {
      // Sans cgroup, l'affichage survit au démon : le fermer ferme aussi ses programmes.
      const display = await demoDisplay(homes);
      await stack.stop();
      daemon.kill();
      if (display) try { process.kill(display.pid); } catch { /* déjà fermé */ }
      await rm(base, { recursive: true, force: true });
    },
  };
}

/** Les cas de test de la capture de `neo eval`. */
const CASES = `cases:
  - name: capitale
    message: "Quelle est la capitale de l'Australie ?"
    expect: { contains: [Canberra] }
  - name: résumé
    message: "Résume en une phrase : le camion est en panne, la livraison passe de mardi à jeudi."
    expect: { contains: [jeudi], max_tool_calls: 0 }
  - name: extraction
    message: "Réponds au format JSON : trois claviers commandés."
    expect: { contains: ['"quantite": 3'] }
`;

/** Les mêmes, en banc d'essai versionné, avec deux façons de répondre à comparer. */
const BENCHMARK = `format: 2
benchmark: support
version: 1
configs:
  - { name: rapide, model: rapide }
  - { name: approfondi, model: approfondi }
  - { name: local, model: local }
${CASES}`;

/** Un serveur à part, avec trois modèles à comparer (`COMPARED` dans `mock-llm.mjs`) : les autres captures n'en montrent que deux. */
export async function compareStack(opts = {}) {
  const model = (name, input, output) => `  ${name}:\n    provider: default\n    model: demo-${name}\n    context_window: 200000\n    price_input: ${input}\n    price_output: ${output}\n`;
  const stack = await startStack({
    ...opts,
    home: path.join(os.tmpdir(), "neo-demo-comparaison"),
    patchConfig: (y) => y.replace("  model: demo-model\n  api_key_env", "  model: demo-rapide\n  api_key_env").replace(/^models:\n[\s\S]*?^providers:/m, `models:\n${model("rapide", 0.3, 1.5)}${model("approfondi", 4, 20)}${model("local", 0.05, 0.1)}providers:`),
  });
  const say = opts.words?.to ?? ((x) => x);
  await writeFile(path.join(stack.home, "cas.yaml"), say(CASES));
  await writeFile(path.join(stack.home, "banc.yaml"), say(BENCHMARK));
  return stack;
}

/** Un dossier de données à part, avec un vrai démon d'outils : le mode Matrix en a besoin. */
async function toolsHome(stack) {
  const home = path.join(stack.home, "avec-outils");
  await rm(home, { recursive: true, force: true });
  await mkdir(home, { recursive: true });
  const { socket, stop } = await startDaemon(path.join(home, "demon"));
  const yaml = await readFile(path.join(stack.home, "config.yaml"), "utf8");
  await writeFile(path.join(home, "config.yaml"), yaml.replace("tools:\n  enabled: false", `delegation:\n  fan_out: { confirm_above: 60 }\ntools:\n  enabled: true\n  socket: ${socket}`));
  return { env: { NEO_HOME: home }, stop };
}

/** L'Xvfb du bureau de démonstration ouvert sous `homes`. */
async function demoDisplay(homes) {
  for (const pid of (await readdir("/proc")).filter((n) => /^\d+$/.test(n))) {
    const args = (await readFile(`/proc/${pid}/cmdline`, "utf8").catch(() => "")).split("\0");
    if (args[0].endsWith("Xvfb") && args.some((a) => a.startsWith(homes))) return { pid: Number(pid), args };
  }
  return undefined;
}

/**
 * « L'ordinateur de la personne » : le bureau où l'agent vient d'ouvrir un tableau, prêté par la vraie commande. La
 * conversation qui s'en sert part quand le partage est annoncé.
 */
async function lentComputer(stack) {
  const client = await connect(stack.origin, LOGIN, { approve: true, say: stack.words?.to });
  await client.conversation(["Ajoute une ligne de total à ventes.csv, dans le tableur."]);
  const display = await demoDisplay(stack.homes);
  if (!display) throw new Error("l'affichage du bureau de démonstration est introuvable");
  const { args } = display;
  return {
    env: { DISPLAY: args.find((a) => /^:\d+$/.test(a)), XAUTHORITY: args[args.indexOf("-auth") + 1], XDG_SESSION_TYPE: "x11", WAYLAND_DISPLAY: undefined },
    use: () => client.conversation(["Sur mon ordinateur, dans le tableur, ajoute le mois de décembre."]),
    stop: () => client.close(),
  };
}

/** Ce que fait `tailscale serve` devant le serveur : il dit qui parle. `neo --server` se connecte par là. */
async function identityProxy(target) {
  const { createServer, request } = await import("node:http");
  const { hostname, port } = new URL(target);
  const forward = (req) => request({ hostname, port, path: req.url, method: req.method, headers: { ...req.headers, "tailscale-user-login": LOGIN } });
  const proxy = createServer((req, res) => {
    const up = forward(req).on("response", (r) => r.pipe(res.writeHead(r.statusCode, r.headers))).on("error", () => res.destroy());
    req.pipe(up);
  });
  proxy.on("upgrade", (req, socket) => {
    forward(req)
      .on("upgrade", (r, peer) => {
        socket.write(`HTTP/1.1 101 Switching Protocols\r\n${Object.entries(r.headers).map(([k, v]) => `${k}: ${v}\r\n`).join("")}\r\n`);
        socket.pipe(peer).pipe(socket);
        for (const s of [socket, peer]) s.on("error", () => { socket.destroy(); peer.destroy(); });
      })
      .on("error", () => socket.destroy())
      .end();
  });
  await new Promise((r) => proxy.listen(0, "127.0.0.1", r));
  return { url: `http://localhost:${proxy.address().port}`, stop: () => (proxy.closeAllConnections(), proxy.close()) };
}

async function cliShots(shots, demo, codeDemo, screenDemo, compareDemo) {
  const done = {};
  for (const shot of shots) {
    if (shot.needs && !existsSync(shot.needs)) {
      console.log(`- ${shot.id} sautée : ${shot.needs} est absent (voir scripts/screenshots/README.md)`);
      continue;
    }
    const { stack } = shot.code ? await codeDemo() : shot.compare ? await compareDemo() : shot.lent ? await screenDemo() : demo;
    const own = shot.tools ? await toolsHome(stack) : shot.lent ? await lentComputer(stack) : undefined;
    const remote = shot.remote ? await identityProxy(stack.origin) : undefined;
    const file = `cli/${shot.id.split("/")[1]}.png`;
    await mkdir(path.join(OUT, "cli"), { recursive: true });
    // Le temps que le partage soit annoncé.
    const used = own?.use && new Promise((r) => setTimeout(r, 4000)).then(own.use);
    await renderTerminal({
      shot, stack, env: own?.env, server: remote?.url, bin: BIN("neo"), out: path.join(OUT, file), root: ROOT, here: HERE, scale: SCALE,
    });
    await used;
    own?.stop();
    remote?.stop();
    done[shot.id] = { file, title: shot.title, kind: "cli", theme: "dark", viewport: `${shot.cols}x${shot.rows} caractères` };
    console.log(`✓ ${shot.id}`);
  }
  return done;
}

async function main() {
  if (flag("check")) return check();
  for (const b of ["neo-server", "neo"]) if (!existsSync(BIN(b))) throw new Error(`${BIN(b)} est absent : cargo build${profileDir === "release" ? " --release" : ""} -p neo-server -p neo-cli`);
  const shots = {};
  // Une série après l'autre, chacune sur ses serveurs neufs : ce qu'une capture laisse ne se voit pas dans une autre série.
  // En anglais, la WebUI garde des données en français, traduites dans la page ; celles de la CLI le sont à la source.
  for (const [english, web, cli] of [[false, WEB_SHOTS, CLI_SHOTS], [true, WEB_SHOTS, []], [true, [], CLI_SHOTS]]) {
    const some = (list) => list.filter((s) => wanted(s.id) && isEnglish(s.id) === english);
    if (some([...web, ...cli]).length) Object.assign(shots, await series(some(web), some(cli), { english, words: english && cli.length ? words : undefined }));
  }
  // Le manifeste garde les entrées des captures non relancées (--only).
  const manifestPath = path.join(OUT, "manifest.json");
  const prev = existsSync(manifestPath) ? JSON.parse(await readFile(manifestPath, "utf8")).shots : {};
  const ids = [...WEB_SHOTS, ...CLI_SHOTS].map((s) => s.id);
  const merged = Object.fromEntries(ids.filter((id) => shots[id] || prev[id]).map((id) => [id, shots[id] ?? prev[id]]));
  await writeFile(manifestPath, JSON.stringify({ generated_by: "scripts/screenshots/capture.mjs", shots: merged }, null, 2) + "\n");
  if (failed.length) {
    console.error(`${failed.length} capture(s) en échec : ${failed.join(" ")}`);
    process.exitCode = 1;
  }
}

/** Une série de captures, avec les serveurs de démonstration qu'il leur faut. */
async function series(web, cli, opts) {
  const say = opts.words?.to;
  const stack = await startStack(opts);
  // Le mode Code a son serveur à lui, démarré à la première capture qui le demande.
  let code;
  const codeDemo = () => (code ??= (async () => {
    const own = await codeStack({ words: opts.words });
    const client = await connect(own.origin, LOGIN, { say });
    try { return { stack: own, data: await seedCode(client) }; } catch (e) { await own.stop(); throw e; } finally { client.close(); }
  })());
  let screen;
  const screenDemo = () => (screen ??= screenStack(opts).then((own) => ({ stack: own, data: {} })));
  let compare;
  const compareDemo = () => (compare ??= compareStack(opts).then((own) => ({ stack: own, data: {} })));
  try {
    const client = await connect(stack.origin, LOGIN, { say });
    const demo = { stack, data: await seed(client, stack) };
    client.close();
    return { ...(await webShots(web, demo, codeDemo, screenDemo, compareDemo)), ...(await cliShots(cli, demo, codeDemo, screenDemo, compareDemo)) };
  } finally {
    await stack.stop();
    await code?.then((d) => d.stack.stop(), () => undefined);
    await screen?.then((d) => d.stack.stop(), () => undefined);
    await compare?.then((d) => d.stack.stop(), () => undefined);
  }
}

// `audit.mjs` importe `startStack` : `main` ne démarre que si ce fichier est lancé directement.
if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
