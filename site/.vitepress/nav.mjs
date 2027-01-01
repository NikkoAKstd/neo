// Le menu du site, dans les deux langues. Une nouvelle page de docs/ s'ajoute ici : sans elle, la construction
// du site échoue en la nommant.
import { readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// [chemin sous docs/, titre anglais, titre français, pages rangées dessous (facultatif)]
const GROUPS = [
  ["Install", "Installer", [
    ["installation/", "Choose a mode", "Choisir un mode"],
    ["installation/vps-linux", "Linux server", "Serveur Linux"],
    ["installation/docker-compose", "docker compose and passkeys", "docker compose et clés d'accès"],
    ["installation/kubernetes-tailscale", "Kubernetes and Tailscale", "Kubernetes et Tailscale"],
    ["installation/kubernetes-sso", "Kubernetes and SSO", "Kubernetes et SSO"],
    ["installation/kubernetes-private", "Private network", "Réseau privé"],
    ["installation/kubernetes-identity", "Pod identity", "Identité du pod"],
    ["installation/kubernetes-options", "Kubernetes options", "Options de Kubernetes"],
    ["installation/kubernetes-tools", "Kubernetes: enabling the tools", "Kubernetes : activer les outils"],
    ["installation/kubernetes-tools-pods", "Kubernetes: tools in other pods", "Kubernetes : outils dans d'autres pods"],
    ["installation/kubernetes-mcp", "Kubernetes: stdio MCP servers", "Kubernetes : serveurs MCP stdio"],
    ["installation/docker-sandboxes", "Docker Sandboxes", "Docker Sandboxes"],
    ["installation/local", "Your own machine", "Votre machine"],
  ]],
  ["Use", "Utiliser", [
    ["web", "Web interface", "Interface web", [
      ["web/chat", "Chat", "Chat"],
      ["web/sub-agents", "Matrix mode and sub-agents", "Mode Matrix et sous-agents"],
      ["web/artifacts", "Artifacts", "Artefacts"],
      ["web/studio", "Studio", "Studio"],
      ["web/voice", "Voice conversation", "Conversation vocale"],
      ["web/compare", "Comparing models", "Comparer des modèles"],
      ["web/sharing", "Sharing and asking", "Partager et questionner"],
      ["web/projects", "Projects, rooms, tasks", "Projets, salons, tâches"],
      ["web/dashboard", "Dashboard", "Dashboard"],
      ["web/code", "Code mode", "Mode Code"],
      ["web/agent-editor", "Agent editor", "Éditeur d'agent"],
      ["web/settings", "Settings, memory, files", "Réglages, mémoire, fichiers"],
      ["web/mcp", "MCP servers", "Serveurs MCP"],
      ["web/phone", "On a phone", "Sur téléphone"],
      ["web/extending", "Plugins, mods, development", "Plugins, mods, développement"],
    ]],
    ["cli", "Command line", "Ligne de commande", [
      ["cli/commands", "Subcommands", "Sous-commandes"],
      ["cli/repl", "In the REPL", "Dans le REPL"],
      ["cli/customize", "Your commands and agents", "Vos commandes et agents"],
      ["cli/code", "Working on code", "Travailler sur du code"],
      ["cli/eval", "Test cases", "Cas de test"],
      ["cli/scripting", "In scripts and editors", "Dans les scripts et éditeurs"],
      ["cli/remote", "Remote server", "Serveur distant"],
    ]],
    ["editors", "Editors", "Éditeurs"],
    ["oracle", "Oracle", "Oracle"],
    ["workflows", "Workflows", "Workflows"],
    ["benchmarks", "Benchmarks", "Bancs d'essai"],
    ["code-intelligence", "Code intelligence", "Intelligence de code"],
    ["runs", "Interrupted turns", "Tours interrompus"],
    ["tracing", "Tracing", "Traçage"],
    ["documents", "Your documents", "Vos documents"],
    ["computer-use", "A screen for the agent", "Un écran pour l'agent"],
    ["skills", "Skills, MCP and memory", "Skills, MCP et mémoire"],
    ["mcp-serve", "Access for another agent", "Accès pour un autre agent"],
    ["webhooks", "Inbound webhooks", "Webhooks entrants"],
    ["api", "API for other programs", "API pour d'autres programmes"],
    ["chat", "Slack and Teams", "Slack et Teams"],
  ]],
  ["Configure and run", "Configurer et administrer", [
    ["config", "Configuration", "Configuration", [
      ["config/server", "Server settings", "Réglages du serveur"],
      ["config/operations", "Operating the server", "Exploiter le serveur"],
      ["config/providers", "Providers", "Providers"],
      ["config/models", "Models and effort", "Modèles et effort"],
      ["config/routing", "Model per use", "Modèle selon l'usage"],
      ["config/spending", "Limiting the spending", "Limiter la dépense"],
      ["config/tools", "Tools and approvals", "Outils et accords"],
      ["config/web-and-screen", "Web, browser, screen", "Web, navigateur, écran"],
      ["config/agents", "Sub-agents, memory, skills", "Sous-agents, mémoire, skills"],
      ["config/mcp", "MCP and HTTP tools", "MCP et outils HTTP"],
      ["config/code", "Code mode", "Mode Code"],
      ["config/automation", "Automation, API, chat", "Automatisation, API, messageries"],
    ]],
    ["administration/", "Linux server administration", "Administrer un serveur Linux"],
    ["administration/isolated-tools", "Isolated tools", "Outils isolés"],
    ["administration/host-folders", "Host folders", "Dossiers de l'hôte"],
    ["administration/network-and-packages", "Network and packages", "Réseau et paquets"],
    ["administration/compact-output", "Shortened command output", "Sorties de commandes raccourcies"],
    ["administration/mcp-servers", "MCP servers", "Serveurs MCP"],
    ["administration/mcp-permissions", "Rights of MCP servers", "Droits des serveurs MCP"],
    ["administration/restarts", "Restarts and updates", "Redémarrages et mises à jour"],
    ["administration/provider-failures", "When a provider fails", "Quand un fournisseur échoue"],
    ["administration/credential-commands", "Commands with credentials", "Commandes à identifiants"],
    ["administration/verify-isolation", "Check the isolation", "Vérifier l'isolation"],
    ["enterprise", "Enterprise mode", "Mode entreprise"],
    ["high-availability", "High availability", "Haute disponibilité"],
    ["network", "Network", "Réseau"],
    ["company-proxy", "Behind a company proxy", "Derrière un proxy d'entreprise"],
    ["company-vault", "Secrets from the company vault", "Secrets du coffre de l'entreprise"],
    ["capacity", "Capacity", "Capacité"],
    ["migration", "Updates and backups", "Mises à jour et sauvegardes"],
    ["recovery", "Disaster recovery", "Reprise après incident"],
    ["troubleshooting", "Troubleshooting", "Dépannage"],
  ]],
  ["Contribute", "Contribuer", [
    ["contributing/", "Where to start", "Par où commencer"],
    ["contributing/architecture", "Architecture", "Architecture"],
    ["contributing/ci-cd", "Checks and releases", "Vérifications et releases"],
    ["contributing/real-conditions", "Trials in real conditions", "Essais en conditions réelles"],
    ["contributing/connector-tests", "Tests with Slack and Teams", "Tests avec Slack et Teams"],
    ["contributing/supply-chain", "Verifying a release", "Vérifier une version"],
    ["contributing/tenant-isolation", "Isolation between accounts", "Isolation entre comptes"],
    ["contributing/security-tests", "Security tests", "Tests de sécurité"],
    ["contributing/documentation", "Writing documentation", "Écrire la documentation"],
  ]],
];

// En français seulement, comme dans docs/.
const FRENCH_ONLY = [
  ["contributing/notes/", "Notes de conception"],
  ["contributing/adr/", "Décisions d'architecture"],
  ["contributing/contract/", "Contrats"],
  ["contributing/security/", "Modèles de menace"],
];

/** Les pages d'un groupe et celles rangées dessous, à plat. */
const flat = (pages) => pages.flatMap(([path, , , under = []]) => [path, ...under.map(([p]) => p)]);

const menu = (lang) => {
  const prefix = lang ? "/fr/" : "/";
  const item = (p) => ({ text: p[1 + lang], link: prefix + p[0], ...(p[3] && { collapsed: true, items: p[3].map(item) }) });
  const sidebar = GROUPS.map((g, i) => ({
    text: g[lang],
    collapsed: i === 3,
    items: g[2].map(item),
  }));
  if (lang) sidebar[3].items.push(...FRENCH_ONLY.map(([link, text]) => ({ text, link: prefix + link })));
  return {
    nav: GROUPS.map((g) => ({ text: g[lang], link: prefix + g[2][0][0], activeMatch: `^${prefix}(?:${flat(g[2]).map((p) => p.replace(/\/$/, "/$")).join("|")})` })),
    sidebar: { [prefix]: sidebar },
  };
};
export const en = menu(0);
export const fr = menu(1);

/** Une page anglaise absente du menu serait introuvable : la construction s'arrête. */
const DOCS = join(dirname(fileURLToPath(import.meta.url)), "../../docs");
const listed = new Set(GROUPS.flatMap((g) => flat(g[2])));
const missing = readdirSync(DOCS, { recursive: true })
  .map((f) => String(f).replaceAll("\\", "/"))
  .filter((f) => f.endsWith(".md") && !/^(?:fr\/|README\.md$)/.test(f))
  .map((f) => f.replace(/README\.md$/, "").replace(/\.md$/, ""))
  .filter((p) => !listed.has(p));
if (missing.length) throw new Error(`Pages absentes du menu (site/.vitepress/nav.mjs) : ${missing.join(", ")}`);
