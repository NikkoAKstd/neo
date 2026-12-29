// Le menu du site, dans les deux langues. Une nouvelle page de docs/ s'ajoute ici : sans elle, la construction
// du site échoue en la nommant.
import { readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// [chemin sous docs/, titre anglais, titre français]
const GROUPS = [
  ["Install", "Installer", [
    ["installation/", "Choose a mode", "Choisir un mode"],
    ["installation/vps-linux", "Linux server", "Serveur Linux"],
    ["installation/kubernetes-tailscale", "Kubernetes and Tailscale", "Kubernetes et Tailscale"],
    ["installation/kubernetes-sso", "Kubernetes and SSO", "Kubernetes et SSO"],
    ["installation/kubernetes-options", "Kubernetes options", "Options de Kubernetes"],
    ["installation/kubernetes-tools-pods", "Kubernetes: tools in other pods", "Kubernetes : outils dans d'autres pods"],
    ["installation/docker-sandboxes", "Docker Sandboxes", "Docker Sandboxes"],
    ["installation/local", "Your own machine", "Votre machine"],
  ]],
  ["Use", "Utiliser", [
    ["web", "Web interface", "Interface web"],
    ["cli", "Command line", "Ligne de commande"],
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
    ["config", "Configuration", "Configuration"],
    ["administration/", "Linux server administration", "Administrer un serveur Linux"],
    ["administration/isolated-tools", "Isolated tools", "Outils isolés"],
    ["administration/host-folders", "Host folders", "Dossiers de l'hôte"],
    ["administration/network-and-packages", "Network and packages", "Réseau et paquets"],
    ["administration/compact-output", "Shortened command output", "Sorties de commandes raccourcies"],
    ["administration/mcp-servers", "MCP servers", "Serveurs MCP"],
    ["administration/mcp-permissions", "Rights of MCP servers", "Droits des serveurs MCP"],
    ["administration/provider-failures", "When a provider fails", "Quand un fournisseur échoue"],
    ["administration/credential-commands", "Commands with credentials", "Commandes à identifiants"],
    ["administration/verify-isolation", "Check the isolation", "Vérifier l'isolation"],
    ["enterprise", "Enterprise mode", "Mode entreprise"],
    ["high-availability", "High availability", "Haute disponibilité"],
    ["migration", "Updates and backups", "Mises à jour et sauvegardes"],
    ["recovery", "Disaster recovery", "Reprise après incident"],
    ["troubleshooting", "Troubleshooting", "Dépannage"],
  ]],
  ["Contribute", "Contribuer", [
    ["contributing/", "Where to start", "Par où commencer"],
    ["contributing/architecture", "Architecture", "Architecture"],
    ["contributing/ci-cd", "Checks and releases", "Vérifications et releases"],
    ["contributing/real-conditions", "Trials in real conditions", "Essais en conditions réelles"],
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

const menu = (lang) => {
  const prefix = lang ? "/fr/" : "/";
  const sidebar = GROUPS.map((g, i) => ({
    text: g[lang],
    collapsed: i === 3,
    items: g[2].map((p) => ({ text: p[1 + lang], link: prefix + p[0] })),
  }));
  if (lang) sidebar[3].items.push(...FRENCH_ONLY.map(([link, text]) => ({ text, link: prefix + link })));
  return {
    nav: GROUPS.map((g) => ({ text: g[lang], link: prefix + g[2][0][0], activeMatch: `^${prefix}(?:${g[2].map((p) => `${p[0].replace(/\/$/, "/$")}`).join("|")})` })),
    sidebar: { [prefix]: sidebar },
  };
};
export const en = menu(0);
export const fr = menu(1);

/** Une page anglaise absente du menu serait introuvable : la construction s'arrête. */
const DOCS = join(dirname(fileURLToPath(import.meta.url)), "../../docs");
const listed = new Set(GROUPS.flatMap((g) => g[2].map(([p]) => p)));
const missing = readdirSync(DOCS, { recursive: true })
  .map((f) => String(f).replaceAll("\\", "/"))
  .filter((f) => f.endsWith(".md") && !/^(?:fr\/|README\.md$)/.test(f))
  .map((f) => f.replace(/README\.md$/, "").replace(/\.md$/, ""))
  .filter((p) => !listed.has(p));
if (missing.length) throw new Error(`Pages absentes du menu (site/.vitepress/nav.mjs) : ${missing.join(", ")}`);
