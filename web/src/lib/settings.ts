import { monthName } from "./monthReport";
import { formatUsd } from "./spend";
import { decimal } from "./numbers";
import { colon, intlLocale, tr } from "@/lib/i18n";
// Réglages : REST de crates/server/src/rest/{settings,skills,skills_hub,mcp,plugins,profiles,analytics,toolsets}.rs
// et stats.rs. Les formes sont celles relevées sur un serveur réel.

import { apiJson, httpOrigin } from "./api";

const J = { "Content-Type": "application/json" };
const body = (o: unknown) => ({ headers: J, body: JSON.stringify(o) });

// ---- Modèles
export type ModelInfo = { model: string; provider: string; effective_context_length: number; capabilities: { supports_tools?: boolean; supports_vision?: boolean; supports_reasoning?: boolean } };
export type ModelDetail = {
  alias: string;
  /** Nom affiché choisi par la personne ; absent : l'alias (ou l'identifiant du modèle principal `default`). */
  label?: string | null;
  id: string;
  context_window: number;
  max_output_tokens?: number | null;
  supports_vision: boolean;
  supports_tools: boolean;
  supports_reasoning: boolean;
  reasoning_levels?: string[] | null;
  /** Ce que le modèle accepte (déclaré ou publié) ; `[]` : il ne raisonne pas ; `null` : inconnu. */
  effort_levels?: string[] | null;
  /** Le niveau pris sans choix : le médian. */
  effort_auto?: string | null;
  fast: boolean;
  price_input?: number | null;
  /** Un jeton d'entrée relu du cache du provider ; `null` : inconnu. */
  price_cache_read?: number | null;
  price_output?: number | null;
  input_modalities?: string[] | null;
  /** Ce que le nom du modèle dit de sa sortie : `chat`, `image`, `speech`, `transcription`, `embedding`, `video`, `rerank`, `decisions`. */
  output?: string;
  /** Indice de capacité 0..100 (Artificial Analysis, ou la table intégrée) ; absent : modèle non classé. */
  score?: number | null;
  matrix?: { id: string; supported: boolean; reason?: string | null }[] | null;
  /** Alias virtuel du routage automatique : le nom du modèle qui décide ; absent pour un vrai modèle. */
  auto_router?: string | null;
};
export type ProviderOpt = { slug: string; name: string; /** Le provider implicite (`llm:`), appelé `default` dans la configuration : `name` dit ce qu'il est vraiment. */ is_default?: boolean; is_current: boolean; models: string[]; model_details?: ModelDetail[]; authenticated: boolean; api_url?: string };
/** Une entrée du catalogue publié par un provider (`/api/model/catalog`) : tout champ absent est inconnu. */
export type CatalogUsage = "chat" | "multimodal" | "embedding" | "image" | "audio" | "decisions" | "video" | "rerank" | "other";
export type CatalogModel = {
  id: string;
  name?: string | null;
  usage: CatalogUsage;
  context_window?: number | null;
  context_source: "catalog" | "table" | "unknown";
  max_output_tokens?: number | null;
  price_input?: number | null;
  /** Un jeton d'entrée relu du cache du provider ; `null` : inconnu. */
  price_cache_read?: number | null;
  price_output?: number | null;
  input_modalities: string[];
  output_modalities: string[];
  supports_vision?: boolean | null;
  supports_tools?: boolean | null;
  supports_reasoning?: boolean | null;
  declared: boolean;
};
export type Catalog = { provider: string; kind: string; format: string; manual?: boolean; total: number; truncated: boolean; models: CatalogModel[] };
/** Les sorties que la liste de chat d'un provider cache : décisions (routeur), images, transcription, voix. */
export type SpecialOutput = "decisions" | "image" | "transcription" | "speech" | "video";
/** Une entrée d'un tel catalogue : `alias` quand le modèle est déjà déclaré. */
export type OutputModel = CatalogModel & { alias?: string | null };
export type DeclareBody = {
  provider: string;
  model: string;
  alias?: string;
  context_window?: number | null;
  max_output_tokens?: number | null;
  supports_vision?: boolean | null;
  supports_tools?: boolean | null;
  supports_reasoning?: boolean | null;
  reasoning_levels?: string[] | null;
  price_input?: number | null;
  /** Un jeton d'entrée relu du cache du provider ; `null` : inconnu. */
  price_cache_read?: number | null;
  price_output?: number | null;
  input_modalities?: string[] | null;
};
export type AuxTask = { task: string; label: string; model: string; provider: string; effective: { model: string; source: string } };
/** La dispersion en sous-agents, quand le serveur la propose : combien à la fois, combien en tout. */
export type FanLimits = { concurrency: number; max_agents: number };
export const modelInfo = () => apiJson<ModelInfo>("/api/model/info");
export const modelOptions = (profile?: string) =>
  apiJson<{ model: string; provider: string; providers: ProviderOpt[]; fan_out?: FanLimits | null; ranking?: { source: "artificial_analysis" | "table"; fetched_at: number }; model_data?: { fetched_at: number; models: number } | null }>(
    `/api/model/options${profile ? `?${new URLSearchParams({ profile })}` : ""}`,
  );
/** `all` : aussi les modèles qui ne sortent pas de texte (décisions, vidéo, rerank, voix…), que la liste de chat d'OpenRouter cache. */
export const modelCatalog = (provider: string) =>
  apiJson<Catalog>(`/api/model/catalog?${new URLSearchParams({ provider, all: "1" })}`).then((c) => ({
    ...c,
    models: c.models.map((m) => (m.name?.endsWith(" (latest)") ? { ...m, name: `${m.name.slice(0, -9)} (${tr("dernière version")})` } : m)),
  }));
/** Les modèles d'un provider dont la sortie est `output` (absents de sa liste de chat). */
export const outputCatalog = (provider: string, output: SpecialOutput) =>
  apiJson<{ provider: string; total: number; models: OutputModel[] }>(`/api/model/catalog?${new URLSearchParams({ provider, output })}`);
export const declareModel = (b: DeclareBody) =>
  apiJson<{ ok: boolean; alias: string; provider: string; model: string; restart_required: boolean }>("/api/model/declare", { method: "POST", ...body(b) });
export type UpdateBody = Omit<DeclareBody, "provider" | "model" | "alias"> & { alias: string; label?: string | null };
export const updateModel = (b: UpdateBody) =>
  apiJson<{ ok: boolean; alias: string; restart_required: boolean }>("/api/model/update", { method: "POST", ...body(b) });
export const deleteModel = (alias: string) => apiJson<{ ok: boolean; restart_required: boolean }>("/api/model/delete", { method: "POST", ...body({ alias }) });
export const auxiliary = () => apiJson<{ main: { model: string; provider: string }; tasks: AuxTask[]; routing?: Record<string, string> }>("/api/model/auxiliary");
/** Relit `config.yaml` et applique ses providers et modèles sans redémarrer (un fichier invalide ne change rien). */
export const reloadModels = () => apiJson<{ ok: boolean }>("/api/server/reload-models", { method: "POST", ...body({}) });
export const setModel = (b: { model: string; provider: string; scope: "main" | "auxiliary"; task?: string }) =>
  apiJson("/api/model/set", { method: "POST", ...body(b) });

// ---- Commandes personnalisées
export type CustomCommand = { name: string; description: string; hint: string; text: string };
export const customCommands = () => apiJson<{ commands: CustomCommand[]; refused: Array<{ name: string; reason: string }> }>("/api/commands");
export const saveCommand = (name: string, text: string) => apiJson<CustomCommand>(`/api/commands/${encodeURIComponent(name)}`, { method: "PUT", ...body({ text }) });
export const deleteCommand = (name: string) => apiJson(`/api/commands/${encodeURIComponent(name)}`, { method: "DELETE" });

// ---- Skills
export type Skill = { name: string; description: string; category?: string | null; enabled: boolean; usage?: unknown; provenance?: string | null };
export type HubHit = { identifier?: string; name?: string; description?: string; source?: string; trust_level?: string };
export type SkillCheck = { id: string; blocking: boolean; file: string; line: number; message: string };
/** La version courante d'un skill écrit par l'agent. */
export type SkillRecord = { name: string; state: string; version: number; hash: string; creator: string; model: string | null; checks: SkillCheck[]; updated_at: number };
export type SkillEvent = {
  version: number;
  hash: string;
  from: string | null;
  to: string;
  actor: string;
  reason: string;
  at: number;
  details?: { evaluation?: { passed: boolean; results?: { cases?: Array<{ case: string; passed: boolean; failures: string[] }> } } };
};
export const skillLifecycle = () => apiJson<SkillRecord[]>("/api/skills/lifecycle");
export const skillLifecycleDetail = (name: string) => apiJson<{ record: SkillRecord; history: SkillEvent[]; fixtures: { cases?: number; error?: string } | null }>(`/api/skills/lifecycle/detail?${new URLSearchParams({ name })}`);
export const skillLifecycleAction = (action: "decide" | "evaluate" | "rollback", input: { name: string; hash: string; to?: string }) => apiJson<SkillRecord>(`/api/skills/lifecycle/${action}`, { method: "POST", ...body(input) });
export const listSkills = () => apiJson<Skill[]>("/api/skills");
export const toggleSkill = (name: string, enabled: boolean) => apiJson("/api/skills/toggle", { method: "PUT", ...body({ name, enabled }) });
export const skillContent = async (name: string) => (await apiJson<{ content: string }>(`/api/skills/content?${new URLSearchParams({ name })}`)).content;
export const hubSearch = (q: string) => apiJson<{ results: HubHit[]; timed_out?: boolean }>(`/api/skills/hub/search?${new URLSearchParams({ q, limit: "15" })}`);
export const hubInstall = (identifier: string) => apiJson<{ name: string }>("/api/skills/hub/install", { method: "POST", ...body({ identifier }) });
export const deleteSkill = (name: string) => apiJson<{ backup: string }>("/api/skills/delete", { method: "POST", ...body({ name }) });
export const hubUninstall = (name: string) => apiJson("/api/skills/hub/uninstall", { method: "POST", ...body({ name }) });
export const actionStatus = (name: string) => apiJson<{ running: boolean; exit_code: number | null; lines: string[] }>(`/api/actions/${encodeURIComponent(name)}/status?lines=20`);
export const curator = () => apiJson<{ enabled: boolean; last_run: unknown; pending: number }>("/api/skills/curator");
export type SkillProposal = { id: string; created_at: number | string; kind: string; skill: string; other_skills?: string[]; title: string; rationale: string; status: "pending" | "applied" | "rejected" | "expired" | "failed"; decided_at?: number | string | null; restorable: boolean; note?: string | null; diff?: string };
export const skillProposals = async (status: string) => (await apiJson<{ proposals: SkillProposal[] }>(`/api/skills/proposals?${new URLSearchParams(status ? { status } : {})}`)).proposals;
export const skillProposalAction = (id: string, action: "approve" | "reject" | "restore") => apiJson(`/api/skills/proposals/${encodeURIComponent(id)}/${action}`, { method: "POST", ...body({}) });
export type HubScan = { verdict: string; summary: string; policy: string; policy_reason: string; findings: Array<{ severity: string; category: string; file: string; line: number | null; description: string }> };
export const hubScan = (identifier: string) => apiJson<HubScan>(`/api/skills/hub/scan?${new URLSearchParams({ identifier })}`);
export const hubUpdates = async () => (await apiJson<{ updates: Array<{ name: string; identifier: string; source: string }> }>("/api/skills/hub/updates")).updates;
/** Met à jour en fond les skills du hub dont l'index annonce mieux ; rend le nom de l'action à suivre (`actionStatus`). */
export const hubUpdate = () => apiJson<{ name: string; ok: boolean }>("/api/skills/hub/update", { method: "POST", ...body({}) });
export const hubSources = () => apiJson<{ sources: Array<{ id: string; label: string }>; index_available: boolean; featured: HubHit[]; installed: Record<string, unknown> }>("/api/skills/hub/sources");
export const curatorRun = () => apiJson("/api/skills/curator/run", { method: "POST", ...body({}) });

// ---- MCP
export type McpNew = { name: string; url?: string; headers?: Record<string, string>; command?: string; args?: string[]; env?: Record<string, string>; timeout_s?: number; confirm_command?: boolean };
export const mcpAdd = (m: McpNew) => apiJson<{ ok: boolean; reload_error: string | null }>("/api/mcp/servers", { method: "POST", ...body(m) });
export const mcpRemove = (name: string) => apiJson(`/api/mcp/servers/${encodeURIComponent(name)}`, { method: "DELETE" });
export type McpServer = { name: string; transport: string; url?: string | null; command?: string | null; enabled: boolean; connected: boolean; health: string; status?: string; needs_auth?: boolean; last_error?: string | null; auth?: string | null; accounts?: "personal" | "shared" | null; offered_tools?: number; left_out?: string | null; on_demand?: boolean; grants?: McpGrants };
/** Ce qui est accordé à un serveur et à ses outils, et ce qui en décide (crates/server/src/extensions/mcp.rs, `grants`). Des noms de secrets, jamais leur valeur. */
export type McpGrants = {
  source: string;
  runs: "local" | "remote";
  network: boolean;
  /** Un serveur local : les dossiers en plus du sien ; `files_read` nul ou absent = ce que lit le compte du service. */
  files_read?: string[] | null;
  files_write?: string[];
  /** Ce qui sépare un serveur local des autres, tel que mesuré à son lancement ; nul : distant, ou jamais lancé. */
  isolation?: "full" | "partial" | "shared" | null;
  approval: "ask" | "allow";
  credentials: string[];
  oauth: boolean;
  elicitation: boolean;
  sampling: boolean;
  limits: { timeout_s: number; output_bytes: number; memory_mb?: number; processes?: number };
  tools: Array<{ name: string; grant: "off" | "ask_each_time" | "ask" | "allow"; from: string }>;
  limited_agents: Array<{ agent: string; tools: string[] }>;
};
export const mcpServers = async () => (await apiJson<{ servers: McpServer[] }>("/api/mcp/servers")).servers;
export const mcpTest = (name: string) => apiJson<{ ok: boolean; error?: string; tools: Array<{ name: string; description: string }> }>(`/api/mcp/servers/${encodeURIComponent(name)}/test`, { method: "POST", ...body({}) });
export type McpToolRow = { name: string; description: string; enabled: boolean };
export type McpToolCatalog = {
  servers: Array<{ name: string; tools: McpToolRow[]; include: string[]; exclude: string[]; ask?: string[]; allow?: string[] }>;
  agents: Array<{ name: string; tools: string[] | null }>;
};
/** Les outils de chaque serveur (dernier test) et, par agent, la liste d'outils que l'administrateur lui laisse. */
export const mcpTools = () => apiJson<McpToolCatalog>("/api/mcp/tools");
/** Les outils éteints pour tous les agents (`tools.exclude` du serveur). */
export const mcpSetExclude = (server: string, exclude: string[]) => apiJson(`/api/mcp/servers/${encodeURIComponent(server)}/tools`, { method: "PUT", ...body({ exclude }) });
/** Les outils qui demandent un accord à chaque appel, et ceux qui n'en demandent jamais (`tools.ask`, `tools.allow`). */
export const mcpSetApproval = (server: string, ask: string[], allow: string[]) => apiJson(`/api/mcp/servers/${encodeURIComponent(server)}/tools`, { method: "PUT", ...body({ ask, allow }) });
export type McpCatalogEntry = { name: string; title: string; description: string; category: string; icon: string; url: string; auth_type: "none" | "oauth" | "token"; local?: boolean; required_env: string[]; docs_url: string; installed: boolean };
export const mcpCatalog = async () => (await apiJson<{ entries: McpCatalogEntry[] }>("/api/mcp/catalog")).entries;
export const mcpInstall = (name: string, local = false) => apiJson<{ ok: boolean; reload_error: string | null; needs_auth: boolean; needs_env?: string[] }>("/api/mcp/catalog/install", { method: "POST", ...body(local ? { name, local: true } : { name }) });
export type McpRegistryEntry = { registry_name: string; local_name: string; title: string; description: string; version: string; host: string; auth_type: "open" | "token" | "unknown"; required_env: string[]; installable: boolean; reason: string | null; website_url: string | null; installed: boolean };
export const mcpRegistry = (q: string, cursor?: string | null) => {
  const p = new URLSearchParams({ limit: "20" });
  if (q.trim()) p.set("q", q.trim());
  if (cursor) p.set("cursor", cursor);
  return apiJson<{ entries: McpRegistryEntry[]; next_cursor: string | null }>(`/api/mcp/registry?${p}`);
};
export const mcpRegistryInstall = (name: string, oauth: boolean) => apiJson<{ ok: boolean; name: string; reload_error: string | null; needs_auth: boolean; needs_env: string[] }>("/api/mcp/registry/install", { method: "POST", ...body({ name, oauth }) });
/** `approved` sans `flow_id` : flux sans navigateur (`client_credentials`), le jeton est déjà obtenu. */
export type McpAuthStart = { flow_id?: string; server: string; status: string; auth_url?: string; expires_in?: number };
/** Lance l'autorisation OAuth d'un serveur `auth: oauth` : rend l'adresse à ouvrir dans le navigateur. */
export const mcpAuthStart = (name: string) => apiJson<McpAuthStart>(`/api/mcp/servers/${encodeURIComponent(name)}/auth`, { method: "POST", ...body({}) });
export type McpOAuthSettings = { available: boolean; redirect_base: string | null; callback_url: string | null };
export const mcpOAuthSettings = () => apiJson<McpOAuthSettings>("/api/mcp/oauth/settings");
export const mcpSetOAuthBase = (redirect_base: string | null) => apiJson<McpOAuthSettings>("/api/mcp/oauth/settings", { method: "PUT", ...body({ redirect_base }) });
export type McpOAuthClient = { grant: "authorization_code" | "client_credentials"; client_id: string; client_secret_env: string | null; secret_set: boolean; scope: string | null; offline: boolean; token_url: string | null; send_resource: boolean };
export const mcpOAuthClient = (name: string) => apiJson<{ server: string; oauth: boolean; client: McpOAuthClient | null }>(`/api/mcp/servers/${encodeURIComponent(name)}/oauth`);
export const mcpSetOAuthClient = (name: string, client: Omit<McpOAuthClient, "secret_set"> | null) => apiJson<{ server: string; client: McpOAuthClient | null }>(`/api/mcp/servers/${encodeURIComponent(name)}/oauth`, { method: "PUT", ...body({ client }) });
export type McpFlow = { flow_id: string; server: string; status: "authorization_required" | "exchanging" | "approved" | "error"; error?: string };
export const mcpAuthFlow = (id: string) => apiJson<McpFlow>(`/api/mcp/oauth/flows/${encodeURIComponent(id)}`);
export const mcpAuthCancel = (id: string) => apiJson(`/api/mcp/oauth/flows/${encodeURIComponent(id)}`, { method: "DELETE" });
/** Déconnexion : les jetons sont révoqués puis effacés. */
export const mcpAuthSignOut = (name: string) => apiJson(`/api/mcp/servers/${encodeURIComponent(name)}/auth`, { method: "DELETE" });
export const mcpEnable = (name: string, enabled: boolean) => apiJson(`/api/mcp/servers/${encodeURIComponent(name)}/enabled`, { method: "PUT", ...body({ enabled }) });

// ---- Plugins
export type Plugin = { name: string; version?: string | null; description?: string; author?: string | null; runtime_status?: string; status_reason?: string | null; can_remove?: boolean; can_force_remove?: boolean; provides?: { mod?: string[] } };
export const plugins = async () => (await apiJson<{ plugins: Plugin[] }>("/api/dashboard/plugins/hub")).plugins;
export const pluginEnable = (name: string, on: boolean) => apiJson(`/api/dashboard/agent-plugins/${encodeURIComponent(name)}/${on ? "enable" : "disable"}`, { method: "POST", ...body({}) });
export const pluginMod = (name: string) => apiJson<import("./mods").ModView>(`/api/dashboard/agent-plugins/${encodeURIComponent(name)}/mod`);
export const modPanelConsent = (name: string, on: boolean) => apiJson(`/api/dashboard/agent-plugins/${encodeURIComponent(name)}/mod/panels/consent`, { method: on ? "POST" : "DELETE" });
export const modPanelPage = (name: string, id: string) => apiJson<{ title: string; data: string[]; html: string }>(`/api/dashboard/agent-plugins/${encodeURIComponent(name)}/mod/panels/${encodeURIComponent(id)}`);
export const modHook = (name: string, index: number, add: boolean) => apiJson<{ ok: boolean; approved: boolean; restart_required: boolean }>(`/api/dashboard/agent-plugins/${encodeURIComponent(name)}/mod/hooks/${index}`, { method: add ? "POST" : "DELETE" });
/** `force` : suppression dure (dossier, enregistrements, verrou, activation, config), même d'un plugin que la désinstallation refuse. */
export const pluginRemove = (name: string, force = false) => apiJson(`/api/dashboard/agent-plugins/${encodeURIComponent(name)}${force ? "?force=true" : ""}`, { method: "DELETE" });

// ---- Marketplaces de plugins (crates/server/src/rest/marketplaces.rs)
export type Marketplace = { id: string; label: string; format: "hermes" | "claude"; builtin: boolean; verified: boolean; origin: string };
export type MarketTier = "official" | "verified" | "community" | "unverified";
export type MarketEntry = {
  name: string;
  description: string;
  category: string;
  version: string;
  tier: MarketTier;
  author: string;
  homepage: string;
  installable: boolean;
  unsupported_reason: string | null;
  pinned: boolean;
  installed: boolean;
};
export type MarketPage = { total: number; offset: number; categories: string[]; tiers: Partial<Record<MarketTier, number>>; entries: MarketEntry[] };
export const marketplaces = () => apiJson<{ install_enabled: boolean; marketplaces: Marketplace[] }>("/api/dashboard/marketplaces");
export const marketplaceAdd = (o: { label: string; format: string; repo?: string; url?: string }) => apiJson<Marketplace>("/api/dashboard/marketplaces", { method: "POST", ...body(o) });
export const marketplaceRemove = (id: string) => apiJson(`/api/dashboard/marketplaces/${encodeURIComponent(id)}`, { method: "DELETE" });
export const marketplacePlugins = (id: string, o: { q?: string; tier?: string; category?: string; offset?: number; refresh?: boolean }) => {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(o)) if (v !== undefined && v !== "" && v !== false) p.set(k, String(v));
  return apiJson<MarketPage>(`/api/dashboard/marketplaces/${encodeURIComponent(id)}/plugins?${p}`);
};
export type CautionFinding = { severity: string; file: string; line: number; description: string };
/** Les constats d'une analyse « à surveiller » (409), à montrer avant d'accepter ; `null` pour toute autre erreur. */
export function cautionFindings(e: unknown): CautionFinding[] | null {
  const scan = (e as { status?: number; body?: { scan?: { verdict?: string; findings?: CautionFinding[] } } } | null);
  if (!scan || scan.status !== 409 || scan.body?.scan?.verdict !== "caution") return null;
  return Array.isArray(scan.body.scan.findings) ? scan.body.scan.findings : [];
}
export const marketplaceInstall = (id: string, name: string, confirmUnverified: boolean, acceptCaution = false) =>
  apiJson<{ ok: boolean; name: string; revision: string; pinned: boolean; warnings: string[] }>(`/api/dashboard/marketplaces/${encodeURIComponent(id)}/install`, { method: "POST", ...body({ name, confirm_unverified: confirmUnverified, accept_caution: acceptCaution }) });

// ---- Profils
export type Profile = { name: string; display_name?: string; description?: string; examples?: string[]; is_default: boolean; preferred?: boolean; model?: string; provider?: string; skill_count?: number };
export const profiles = async () => (await apiJson<{ profiles: Profile[] }>("/api/profiles")).profiles;
export const createProfile = (name: string) => apiJson("/api/profiles", { method: "POST", ...body({ name }) });
export const deleteProfile = (name: string) => apiJson(`/api/profiles/${encodeURIComponent(name)}`, { method: "DELETE" });

// ---- Config et clés
export type EnvVar = { is_set: boolean; description?: string; category?: string; provider_label?: string; redacted_value?: string; source?: string; restart_required?: boolean };
export const configDoc = () => apiJson<Record<string, unknown>>("/api/config");
export const putConfig = (config: Record<string, unknown>) => apiJson("/api/config", { method: "PUT", ...body({ config }) });
export const envVars = () => apiJson<Record<string, EnvVar>>("/api/env");
export const setEnv = (key: string, value: string) => apiJson<{ shadowed_by_env?: boolean }>("/api/env", { method: "PUT", ...body({ key, value, confirm }) });
/** Lit le classement d'Artificial Analysis tout de suite : dit si la clé marche. */
/** Télécharge les fiches de models.dev : niveaux d'effort, prix, contexte, vision. */
export const refreshModelData = () => apiJson<{ ok: boolean; models?: number; detail?: string }>("/api/model/data/refresh", { method: "POST" });
export const refreshRanking = () => apiJson<{ ok: boolean; models?: number; detail?: string }>("/api/model/ranking/refresh", { method: "POST" });
export const clearEnv = (key: string) => apiJson("/api/env", { method: "DELETE", ...body({ key }) });

// ---- Analytics
export type Usage = {
  period_days: number;
  totals: { total_input: number; total_output: number; total_cache_read?: number; total_api_calls: number; total_sessions: number; total_estimated_cost: number; total_actual_cost: number };
  daily: Array<{ day: string; input_tokens: number; output_tokens: number; sessions: number }>;
  by_model: Array<{ model: string; input_tokens: number; output_tokens: number; sessions: number; api_calls: number; estimated_cost: number }>;
};
/** Part de l'entrée relue du cache du fournisseur, en % ; `null` : rien relu, ou un serveur qui ne le dit pas. */
export function cachedShare(input: number, cached?: number): number | null {
  return cached && input > 0 ? Math.min(100, Math.round((cached * 100) / input)) : null;
}
export const usage = (days: number) => apiJson<Usage>(`/api/analytics/usage?days=${days}`);

// ---- Système
export type Stats = { connections: number; db_bytes: number; rss_bytes: number; running_turns: number; open_fds: number; mcp_live: number; sessions_in_registry: number };
export type Toolset = { name: string; label: string; description: string; enabled: boolean; available: boolean; tools: string[] };
export const stats = () => apiJson<Stats>("/api/system/stats");
/** Résumé de santé du serveur pour le pied de la barre : vert / ambre / rouge + une phrase pour l'infobulle. */
export function healthSummary(doc: { failed: number; warned: number }, st?: Pick<Stats, "rss_bytes" | "running_turns"> | null): { level: "ok" | "warn" | "bad"; text: string } {
  const level = doc.failed > 0 ? "bad" : doc.warned > 0 ? "warn" : "ok";
  const parts = [doc.failed > 0 ? tr("{0} contrôle{1} en échec", doc.failed, doc.failed > 1 ? "s" : "") : doc.warned > 0 ? `${doc.warned} avertissement${doc.warned > 1 ? "s" : ""}` : tr("Docteur : tout va bien")];
  if (st) parts.push(tr("mémoire {0}", mib(st.rss_bytes)), tr("{0} tour{1} en cours", st.running_turns, st.running_turns > 1 ? "s" : ""));
  return { level, text: parts.join(" · ") };
}
export const status = () => apiJson<Record<string, unknown>>("/api/status");
export const toolsets = () => apiJson<Toolset[]>("/api/tools/toolsets");

export const mib = (n: number) => `${decimal(n / 1048576, n > 1048576 * 10 ? 0 : 1)} ${tr("Mio")}`;
export const compact = (n: number) => new Intl.NumberFormat(intlLocale(), { notation: "compact", maximumFractionDigits: 1 }).format(n);

// ---- Providers (ajout depuis l'app)
export type ProviderRow = { name: string; is_default?: boolean; kind: string; base_url: string; auth: string; api_key_env: string; api_key_envs?: string[]; client_secret_env?: string | null; headers: string[]; query: string[]; credentials_set: boolean; builtin: boolean; command?: string; args?: string[]; env?: string[] };
export type ProviderSpec = {
  kind: string;
  base_url: string;
  command?: string;
  args?: string[];
  env?: Record<string, string>;
  api_key_env?: string;
  api_key_envs?: string[];
  headers?: Record<string, string>;
  query?: Record<string, string>;
  oauth?: { grant: string; token_url?: string; client_id?: string; client_secret_env?: string; scope?: string; audience?: string; assertion_file?: string };
};
export const listProviders = () => apiJson<{ providers: ProviderRow[] }>("/api/provider/list");
export const saveProvider = (name: string, provider: ProviderSpec) => apiJson<{ ok: boolean; restart_required: boolean }>("/api/provider/save", { method: "POST", ...body({ name, provider }) });
/** `token_removed` / `uninstalled` : pour un harnais externe, son jeton a quitté le coffre / son installation locale
 *  (`engines/<type>/`) a été retirée avec le dernier harnais de ce type. */
export const deleteProvider = (name: string) =>
  apiJson<{ ok: boolean; token_removed?: boolean; uninstalled?: boolean }>("/api/provider/delete", { method: "POST", ...body({ name }) });
export const testProvider = (name: string) => apiJson<{ ok: boolean; detail: string }>("/api/provider/test", { method: "POST", ...body({ name }) });

// ---- Configuration du serveur (config.yaml, administrateur)
/** `value` : ce que dit `config.yaml` ; `running` : ce que le serveur a chargé au démarrage ; `pending` : un redémarrage est requis pour que `value` s'applique. */
export type ServerSetting = { value: unknown; default: unknown; running?: unknown; hot: boolean; pending?: boolean };
export const serverConfig = () => apiJson<{ settings: Record<string, ServerSetting> }>("/api/server-config");
export const putServerConfig = (key: string, value: unknown, confirm?: boolean) =>
  apiJson<{ ok: boolean; wrote: boolean; restart_required: boolean }>("/api/server-config", { method: "PUT", ...body({ key, value }) });
export const unsetServerConfig = (key: string, confirm?: boolean) =>
  apiJson<{ ok: boolean; wrote: boolean; restart_required: boolean }>("/api/server-config", { method: "PUT", ...body({ key, unset: true, confirm }) });

// ---- Journal de notifications
export type FeedEntry = { id: number; ts: number; event: string; status: string; title: string; data: Record<string, unknown>; seen: boolean };
export const listFeed = (limit = 50, before?: number, event?: string) =>
  apiJson<{ entries: FeedEntry[]; unseen: number }>(`/api/feed?limit=${limit}${before ? `&before=${before}` : ""}${event ? `&event=${encodeURIComponent(event)}` : ""}`);
/** Événement émis quand le journal a été marqué comme lu : la pastille du menu se met à jour sans attendre. */
export const FEED_SEEN_EVENT = "neo:feed-seen";
export const markFeedSeen = () =>
  apiJson<{ ok: boolean }>("/api/feed/seen", { method: "POST" }).then((r) => {
    if (typeof window !== "undefined") window.dispatchEvent(new Event(FEED_SEEN_EVENT));
    return r;
  });
/** Un événement qui demande un coup d'œil : échec, blocage. */
export const feedIsProblem = (e: FeedEntry) => e.event === "turn.failed" || e.event === "kanban.task_blocked" || ["failed", "error", "timeout"].includes(e.status);

/** Le titre d'une ligne, refait à partir de l'événement : le serveur l'écrit en anglais. Sinon, tel quel. */
export function feedTitle(e: FeedEntry): string {
  const month = str(e.data.month);
  if (e.event !== "spend.month" || !/^\d{4}-\d{2}$/.test(month)) return eventTitle(e) ?? e.title;
  const [usd, save] = [Number(e.data.usd) || 0, Number(e.data.could_save_usd) || 0];
  const said = tr("Dépenses de {0} : {1}", monthName(month), formatUsd(usd));
  return save >= 0.01 ? `${said} (${tr("{0} à gagner", formatUsd(save))})` : said;
}

/** `null` : un événement sans libellé fixe (ligne écrite par un programme). */
function eventTitle(e: FeedEntry): string | null {
  if (e.event === "update.failed") return tr("Mise à jour automatique en échec");
  if (e.event === "update.installed") return e.data.restart === true ? tr("Mise à jour installée, redémarrage") : e.data.restart === false ? tr("Mise à jour installée") : null;
  if (e.event === "update.available") return str(e.data.version) ? tr("Nouvelle version : {0}", str(e.data.version)) : null;
  const labels: Record<string, () => string> = {
    "cron.run_finished": () => tr("Tâche planifiée terminée"),
    "kanban.task_done": () => tr("Tâche Kanban terminée"),
    "kanban.task_blocked": () => tr("Tâche Kanban bloquée"),
    "subagent.finished": () => tr("Sous-agent terminé"),
    "turn.failed": () => tr("Tour en échec"),
    "skill.created": () => tr("Skill créé"),
    "automation.skipped": () => tr("Automatisation non lancée"),
    "limit.near": () => tr("Limite du serveur bientôt atteinte"),
    "account.work_left": () => tr("Compte désactivé avec du travail en attente"),
  };
  const label = labels[e.event]?.();
  if (!label) return null;
  // Ce qu'elle désigne n'est que dans le titre : le serveur y écrit le nom d'une tâche, les données son identifiant.
  const what = /^[^:]*?\s?:\s(.+)$/s.exec(e.title)?.[1];
  return what ? `${label}${colon()}${what}` : label;
}

/** Une action proposée sur une ligne du Journal. `run` reçoit la conversation et le routeur de l'interface. */
export type FeedAction = {
  label: string;
  done?: string;
  href?: string;
  run: (conv: { resume: (id: string, title?: string) => Promise<unknown> }, router: { push: (to: string) => void }) => Promise<unknown>;
};
const str = (v: unknown) => (typeof v === "string" ? v : "");
/** Ce qu'on peut faire d'une ligne : relancer une tâche planifiée en échec, ouvrir la conversation, le tableau ou un lien. */
export function feedActions(e: FeedEntry): FeedAction[] {
  const out: FeedAction[] = [];
  const job = str(e.data.job_id);
  const session = str(e.data.session_id);
  const link = str(e.data.link);
  if (e.event.startsWith("cron.") && job && feedIsProblem(e))
    out.push({ label: tr("Relancer"), done: tr("relancée"), run: () => apiJson(`/api/cron/jobs/${encodeURIComponent(job)}/trigger`, { method: "POST" }) });
  if (session)
    // Sans titre : la conversation garde le sien (le libellé du journal n'est pas son nom).
    out.push({ label: tr("Ouvrir"), run: (conv, router) => { router.push("/"); return conv.resume(session); } });
  if (e.event === "spend.month" && /^\d{4}-\d{2}$/.test(str(e.data.month)))
    out.push({ label: tr("Voir le bilan"), run: async (_c, router) => router.push(`/settings/?tab=analytics&month=${str(e.data.month)}`) });
  if (e.event.startsWith("kanban."))
    out.push({ label: tr("Voir le tableau"), run: async (_c, router) => router.push("/kanban/") });
  if (/^https?:\/\//.test(link)) out.push({ label: tr("Ouvrir le lien"), href: link, run: async () => undefined });
  return out;
}

// ---- Sauvegarde vers un dépôt Git privé
export type BackupLast = { at?: number | null; outcome: string; message: string; files: number; withheld: string[]; commit?: string | null };
export type BackupInfo = { configured: boolean; enabled: boolean; host?: string | null; branch: string; interval_h: number; has_token: boolean; last: BackupLast; whitelist: string[]; full: FullBackup };
export type FullBackup = {
  enabled: boolean;
  storage: string | null;
  interval_h: number;
  encrypted: boolean;
  last_good: { name: string; at_ms: number; size: number; encrypted: boolean; with_secrets: boolean; postgres: boolean; skipped: string[] } | null;
  verified_ms: number | null;
  error: string | null;
  too_old: boolean;
};
export const fullBackupRun = () => apiJson<{ ok: boolean; full: FullBackup }>("/api/backup/full/run", { method: "POST" });
export const backupInfo = () => apiJson<BackupInfo>("/api/backup");
export const backupRun = () => apiJson<{ ok: boolean; last: BackupLast }>("/api/backup/run", { method: "POST" });
export const backupRestore = () => apiJson<{ ok: boolean; files: number; previous_kept_in?: string; restart_required: boolean }>("/api/backup/restore", { method: "POST" });

// ---- Docteur
export type DoctorCheck = { id: string; level: "ok" | "warn" | "fail"; text: string; fix?: [string, string] | null };
export const doctorChecks = () => apiJson<{ checks: DoctorCheck[]; failed: number; warned: number }>("/api/doctor");
/** Ce que chaque provider dit des modèles déclarés chez lui (sa liste seulement : aucun modèle n'est appelé). */
export const modelChecks = () => apiJson<{ checks: DoctorCheck[]; failed: number; warned: number }>("/api/doctor?models=1");
/** Les hôtes dont neo a besoin, essayés d'où ils sont joints (nom, connexion, certificat : rien de plus). */
export const networkChecks = () => apiJson<{ checks: DoctorCheck[]; failed: number; warned: number }>("/api/doctor?network=1");
export const doctorFix = (fix: string) => apiJson<{ ok: boolean; detail: string }>("/api/doctor/fix", { method: "POST", ...body({ fix }) });

// ---- Mises à jour
export type UpdateInfo = { status: { current: string; latest?: string | null; available: boolean; checked_at?: number | null; error?: string | null }; check: boolean; auto_install: boolean; interval_h: number; running?: boolean; failed?: string | null; manual?: "docker" | "docker-compose" | "docker-sandbox" | "homebrew" | "no-root" | null };
export const updateInfo = () => apiJson<UpdateInfo>("/api/update");
export const updateCheck = () => apiJson<UpdateInfo>("/api/update/check", { method: "POST" });
export const updateInstall = () => apiJson<{ ok: boolean; restarting: boolean }>("/api/update/install", { method: "POST" });

// ---- Studio (éditeurs embarqués : draw.io, Mermaid, Excalidraw)
export type StudioEditorInfo = { wanted: string; installed: string | null; state: "idle" | "installing" | "failed"; error: string | null };
export type StudioMcpInfo = StudioEditorInfo & { node: boolean; declared: string | null };
export type StudioInfo = { media_max_bytes?: number; drawio_mcp?: StudioMcpInfo; drawio: StudioEditorInfo; mermaid: StudioEditorInfo; excalidraw: StudioEditorInfo; ffmpeg: StudioEditorInfo };
export const studioInfo = () => apiJson<StudioInfo>("/api/studio");
export const npmMcpInstall = (b: { name: string; package: string; version?: string; exclude?: string[] }) => apiJson<{ ok: boolean; name: string; reload_error: string | null }>("/api/mcp/npm-install", { method: "POST", ...body(b) });
export const npmMcpLatest = (name: string) => apiJson<{ current: string | null; latest: string; update_available: boolean }>(`/api/mcp/servers/${encodeURIComponent(name)}/npm-latest`);
export const npmMcpUpdate = (name: string, version?: string) => apiJson<{ ok: boolean; from: string; to: string; reload_error: string | null }>(`/api/mcp/servers/${encodeURIComponent(name)}/npm-update`, { method: "POST", ...body(version ? { version } : {}) });
export const studioInstall = (editor: "drawio" | "mermaid" | "excalidraw" | "ffmpeg" | "drawio-mcp") => apiJson<{ ok: boolean; state: string }>(`/api/studio/${editor}/install`, { method: "POST" });

export type ImportItem = { path: string; kind: string; target: string; size: number; status: "new" | "exists" | "secret" | "invalid" };
export type ImportPlan = { items: ImportItem[]; counts: Record<string, number>; written?: number; failed?: string[] };
const zipBody = (file: File): RequestInit => ({ method: "POST", body: file, headers: { "Content-Type": "application/zip" } });
export const importPreview = (file: File) => apiJson<ImportPlan>("/api/import/preview", zipBody(file));
export const importApply = (file: File) => apiJson<ImportPlan>("/api/import/apply", zipBody(file));

export type Starter = { id: string; name: string; icon: string; color: string; folder: boolean; created: boolean };
export const listStarters = () => apiJson<{ starters: Starter[] }>("/api/projects/starters");
export const createStarters = (ids: string[]) =>
  apiJson<{ ok: boolean; created: unknown[] }>("/api/projects/starters", { method: "POST", ...body({ ids }) });

export type AutomationRule = { name: string; on: string; status: string | null; when: Record<string, string>; run_job: string; cooldown_s: number };
export type AutomationsInfo = { rules: AutomationRule[]; events: string[]; jobs: { id: string; name: string }[] };
export const getAutomations = () => apiJson<AutomationsInfo>("/api/automations");

/** Ce qu'une personne a accepté « sans plus demander », depuis une carte d'approbation. */
export type ApprovalRule = { id: string; profile: string; place: string; command: string; created_at: number; used: number; used_at: number | null };
export const getApprovalRules = () => apiJson<{ rules: ApprovalRule[] }>("/api/approvals/rules");
export const removeApprovalRule = (id: string) => apiJson(`/api/approvals/rules/${encodeURIComponent(id)}`, { method: "DELETE" });

/** Une clé de l'API compatible OpenAI (`/v1`). Les dates sont en secondes. */
export type ApiKey = { id: string; name: string; agents: string[]; wait_cards: boolean; memory: boolean; created_at: number; expires_at: number | null; last_used_at: number | null };
export type NewApiKey = { name: string; agents: string[]; expires_in_days?: number; wait_cards: boolean; memory: boolean };
export const apiKeys = () => apiJson<{ enabled: boolean; keys: ApiKey[] }>("/api/api-keys");
/** `key` n'est que dans cette réponse. */
export const createApiKey = (body: NewApiKey) => apiJson<{ key: string; row: ApiKey }>("/api/api-keys", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
export const deleteApiKey = (id: string) => apiJson(`/api/api-keys/${encodeURIComponent(id)}`, { method: "DELETE" });

/** Ce qu'un administrateur garde hors de la recherche par le sens. */
export type SemanticScope = { local_only: boolean; exclude: string[]; exclude_workspaces: string[]; exclude_marked: string[] };
/** Ce que ferait le fichier de configuration au prochain démarrage : rien n'est encore envoyé. */
export type SemanticOutlook = {
  enabled: boolean; provider: string; model: string; host: string | null; local: boolean | null; problem: string | null; scope: SemanticScope;
};
/** L'index de la recherche par le sens. `host` : la machine qui reçoit le texte des documents. `looked_at` : secondes. */
export type SemanticStatus = {
  enabled: boolean; next?: SemanticOutlook; provider: string; left_out: number; looked_at: number | null; scope: SemanticScope;
  model: string; host: string | null; local: boolean | null; paused: boolean; working: boolean;
  documents: number; passages: number; bytes: number; waiting: number; budget_reached: boolean;
  tokens_today: number; max_tokens_per_day: number; problem: string | null;
};
export const semanticStatus = () => apiJson<SemanticStatus>("/api/semantic");
export const pauseSemantic = (paused: boolean) => apiJson<SemanticStatus>("/api/semantic", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ paused }) });
export const eraseSemantic = () => apiJson<SemanticStatus>("/api/semantic", { method: "DELETE" });
/** La même chose, pour les documents d'un projet. Sans `documents` : le dossier n'a pas pu être lu. */
export type SemanticFolder = {
  enabled: boolean; model?: string; host?: string | null; local?: boolean | null; paused?: boolean;
  documents?: number; indexed?: number; left_out?: number;
};
export const projectSemantic = (id: string) => apiJson<SemanticFolder>(`/api/projects/${encodeURIComponent(id)}/semantic`);

/** Un compte Slack ou Teams. `created_at` : lié ; `expires_at` : attend d'être confirmé. En secondes. */
export type ChatAccount = { id: string; platform: string; name: string; account: string; created_at?: number; expires_at?: number };
export type ChatAccounts = { platforms: { name: string; open: boolean; connected: boolean }[]; accounts: ChatAccount[]; waiting: ChatAccount[] };
export const chatAccounts = () => apiJson<ChatAccounts>("/api/chat/accounts");
/** Un code à envoyer depuis le compte à lier. */
export const chatCode = () => apiJson<{ code: string; expires_in: number }>("/api/chat/accounts", { method: "POST" });
export const confirmChatAccount = (id: string) => apiJson(`/api/chat/accounts/${encodeURIComponent(id)}`, { method: "POST" });
export const removeChatAccount = (id: string) => apiJson(`/api/chat/accounts/${encodeURIComponent(id)}`, { method: "DELETE" });

export type Connection = { name: string; connected: boolean; token?: boolean };
export const connections = async () => (await apiJson<{ connections: Connection[] }>("/api/connections")).connections;
export const connectAccount = (name: string) => apiJson<{ url?: string }>(`/api/connections/${encodeURIComponent(name)}`, { method: "POST" });
export const saveToken = (name: string, token: string) => apiJson<{ ok: boolean; problem?: string | null }>(`/api/connections/${encodeURIComponent(name)}`, { method: "PUT", body: JSON.stringify({ token }) });
export const disconnectAccount = (name: string) => apiJson(`/api/connections/${encodeURIComponent(name)}`, { method: "DELETE" });
export const getRole = () => apiJson<{ role: "admin" | "operator" | "reader" }>("/api/role");

export type EngineLimits = { memory_mb: number; nice: number; timeout_secs: number };
export type EngineAuth = {
  provider: string;
  installed?: boolean;
  install_source?: "npm" | "github";
  install_package?: string | null;
  limits?: EngineLimits;
  kind: string;
  state: "connected" | "disconnected" | "unknown";
  method: string | null;
  can_login: boolean;
  verifiable: boolean;
  sso: boolean;
  accepts_token: boolean;
  has_token: boolean;
  login_running: boolean;
};
export type EngineLogin = { url: string; device_code: string | null; accepts_code: boolean };
const eb = (o: object) => ({ headers: { "Content-Type": "application/json" }, body: JSON.stringify(o) });
export const engineAuth = () => apiJson<{ engines: EngineAuth[] }>("/api/engine/auth");
export const engineLogin = (provider: string, mode: string) => apiJson<EngineLogin>("/api/engine/login", { method: "POST", ...eb({ provider, mode }) });
export const engineLoginCode = (provider: string, code: string) => apiJson<EngineAuth>("/api/engine/login/code", { method: "POST", ...eb({ provider, code }) });
export const engineLoginCancel = (provider: string) => apiJson<{ ok: boolean }>("/api/engine/login/cancel", { method: "POST", ...eb({ provider }) });
export const engineInstall = (provider: string) => apiJson<EngineAuth>("/api/engine/install", { method: "POST", ...eb({ provider }) });
export const engineSetLimits = (provider: string, l: EngineLimits) => apiJson<EngineAuth>("/api/engine/limits", { method: "PUT", ...eb({ provider, ...l }) });
export const engineLogout = (provider: string) => apiJson<EngineAuth>("/api/engine/logout", { method: "POST", ...eb({ provider }) });
export const engineSetToken = (provider: string, token: string) => apiJson<EngineAuth>("/api/engine/token", { method: "PUT", ...eb({ provider, token }) });
export const engineDeleteToken = (provider: string) => apiJson<EngineAuth>("/api/engine/token", { method: "DELETE", ...eb({ provider }) });

// ---- Budgets chez les providers
export type ProviderBalance = { currency: string; remaining: number; total: number | null; used: number | null; note: string | null };
export type ProviderBudgetRow = { name: string; aliases?: string[]; kind: string; base_url: string; status: "ok" | "unsupported" | "na" | "error"; balances: ProviderBalance[]; error: string | null; spent_today_usd: number; spent_30d_usd: number; estimated_today_usd: number; estimated_30d_usd: number };
export const providerBalances = () => apiJson<{ providers: ProviderBudgetRow[]; days: number; budget: { daily_usd: number | null; spent_today_usd: number } }>("/api/provider/balance");

/** The account of the sign-in page of `docker compose` (neo-gate), or null when neo is reached another way. */
export async function gateAccount(): Promise<{ admin: boolean } | null> {
  try {
    const res = await fetch(`${httpOrigin()}/_gate/api/state`, { cache: "no-store" });
    if (!res.ok || !(res.headers.get("content-type") ?? "").includes("json")) return null;
    const s = (await res.json()) as { gate?: string; me?: { admin: boolean } | null };
    return s.gate === "passkeys" ? (s.me ?? null) : null;
  } catch {
    return null;
  }
}

export type ModelKey = { provider: string; required: boolean; set: boolean };
export const modelKeys = async () => (await apiJson<{ providers: ModelKey[] }>("/api/model-keys")).providers;
export const saveModelKey = (provider: string, key: string) => apiJson(`/api/model-keys/${encodeURIComponent(provider)}`, { method: "PUT", body: JSON.stringify({ key }) });
export const removeModelKey = (provider: string) => apiJson(`/api/model-keys/${encodeURIComponent(provider)}`, { method: "DELETE" });
