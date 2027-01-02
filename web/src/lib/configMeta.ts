// Fiches des réglages de `config.yaml` pour l'éditeur de Réglages → Configuration : un libellé fonctionnel
// (jamais la clé YAML en vedette), une aide, le type de champ, l'unité. Le serveur ne renvoie que la clé, la
// valeur, le défaut et la classe de rechargement ; tout le reste vient d'ici. Une clé sans fiche reste éditable
// (libellé tiré de son nom, champ déduit de sa valeur) : `crates/store/tests/config_meta_coverage.rs` fait
// échouer la CI quand un réglage du schéma n'a pas sa fiche.
//
// Chaque texte est une paire [français, anglais] : le dictionnaire `i18n.en.ts` n'est pas gonflé de 600 phrases.

import type { IconName } from "@/components/Icon";
import { locale } from "./i18n";

export type T = readonly [string, string];
export type Kind = "bool" | "int" | "float" | "text" | "enum" | "list" | "multi" | "json";
export type Unit = "s" | "min" | "h" | "j" | "o" | "ko" | "mo" | "car";

export type Meta = {
  label: T;
  help?: T;
  kind?: Kind;
  /** `enum` et `multi` : valeur écrite et libellé. */
  options?: readonly (readonly [string, T])[];
  unit?: Unit;
  min?: number;
  max?: number;
  /** Texte de fond d'un champ vide. */
  ph?: T;
  /** Libellé d'un nombre à 0 (« illimité »). */
  zero?: T;
};

export type Section = { id: string; label: T; help: T; icon: IconName };

export const SECTIONS: readonly Section[] = [
  { id: "access", icon: "shield", label: ["Accès et sécurité", "Access and security"], help: ["Qui peut se connecter, ce qui demande une approbation et comment les sorties externes sont traitées.", "Who can sign in, what needs approval, and how outside content is treated."] },
  { id: "models", icon: "sliders", label: ["Modèles et routage", "Models and routing"], help: ["Modèle par défaut, secours en cas d'échec et modèle choisi pour chaque usage.", "Default model, fallback on failure, and the model used for each purpose."] },
  { id: "budget", icon: "bolt", label: ["Budgets et coûts", "Budgets and costs"], help: ["Plafonds de jetons et de dollars, par tour et par jour.", "Token and dollar ceilings, per turn and per day."] },
  { id: "tools", icon: "tool", label: ["Outils et exécution", "Tools and execution"], help: ["Outils proposés à l'agent (fichiers, shell, processus), réseau, sous-agents et moteurs externes.", "Tools given to the agent (files, shell, processes), network, sub-agents and external engines."] },
  { id: "web", icon: "globe", label: ["Web et médias", "Web and media"], help: ["Recherche et lecture du web, génération d'images et vision.", "Web search and reading, image generation and vision."] },
  { id: "memory", icon: "brain", label: ["Mémoire et contexte", "Memory and context"], help: ["Mémoire persistante de l'agent et compression d'une longue conversation.", "The agent's persistent memory and compression of long conversations."] },
  { id: "skills", icon: "file", label: ["Skills", "Skills"], help: ["Compétences réutilisables : hub, création par l'agent, curateur.", "Reusable skills: hub, creation by the agent, curator."] },
  { id: "mcp", icon: "code", label: ["Serveurs MCP", "MCP servers"], help: ["Limites, délais et sécurité des serveurs MCP (les serveurs eux-mêmes se déclarent dans l'onglet MCP).", "Limits, timeouts and safety of MCP servers (servers themselves are declared in the MCP tab)."] },
  { id: "plugins", icon: "artifact", label: ["Plugins", "Plugins"], help: ["Activation et installation des plugins.", "Plugin activation and installation."] },
  { id: "automation", icon: "clock", label: ["Automatisation et salons", "Automation and rooms"], help: ["Tâches récurrentes, tableau Kanban, règles sur événement, webhooks et salons multi-agents.", "Recurring jobs, Kanban board, event rules, webhooks and multi-agent rooms."] },
  { id: "hooks", icon: "git", label: ["Hooks", "Hooks"], help: ["Commandes lancées à des moments précis d'un tour.", "Commands run at set points of a turn."] },
  { id: "org", icon: "user", label: ["Organisation", "Organization"], help: ["Mode de déploiement, rôles, plafonds par utilisateur, journal d'audit et conservation des données.", "Deployment mode, roles, per-user limits, audit log and data retention."] },
  { id: "system", icon: "gear", label: ["Serveur et maintenance", "Server and maintenance"], help: ["Adresse d'écoute, affichage, mises à jour, sauvegardes, télémétrie et registres d'entreprise.", "Listen address, display, updates, backups, telemetry and enterprise registries."] },
];

/** Section d'un réglage : exceptions d'abord, puis le premier segment de la clé. */
const OF_KEY: Record<string, string> = {
  default_model: "models",
  "server.listen": "system",
  "profiles.agent_create": "tools",
  "enterprise.user_daily_tokens": "org",
  "enterprise.user_monthly_tokens": "org",
  "enterprise.user_monthly_usd": "org",
  "enterprise.group_limits": "org",
  "enterprise.agent_access": "org",
  "enterprise.code_access": "org",
  "enterprise.share_access": "org",
  "enterprise.api_key_access": "org",
  "enterprise.chat_access": "org",
  "enterprise.computer_access": "org",
  "enterprise.workflow_access": "org",
  "enterprise.room_access": "org",
  "enterprise.cron_access": "org",
  "enterprise.kanban_access": "org",
  "enterprise.oracle_access": "org",
  "enterprise.shared_token_access": "org",
  "enterprise.group_agents": "org",
  "enterprise.group_turns": "org",
  "enterprise.company_message": "org",
  "tools.mcp_code_mode": "mcp",
};
const OF_PREFIX: Record<string, string> = {
  auth: "access", security: "access", approvals: "access",
  llm: "models", fallback: "models", routing: "models",
  budget: "budget",
  semantic: "tools", tools: "tools", engines: "tools", code: "tools", delegation: "tools",
  web: "web", media: "web", computer: "web",
  memory: "memory", compression: "memory",
  skills: "skills",
  mcp: "mcp",
  plugins: "plugins",
  cron: "automation", kanban: "automation", automations: "automation", automations_per_hour: "automation", webhooks: "automation", api: "automation", chat: "automation", rooms: "automation",
  hooks: "hooks",
  deployment: "org", enterprise: "org", data_levels: "org", audit: "org", retention: "org",
  interface: "system", update: "system", backup: "system", db_backup: "system", database: "system", telemetry: "system", metrics: "system", registries: "system", vault: "system", server: "system", profiles: "system",
};
/**
 * Réglages de modèle qui se choisissent par sélecteur dans l'écran Modèles (modèle des nouvelles conversations,
 * modèle de chaque usage) : l'éditeur de configuration ne les répète pas, en saisie de texte.
 */
export const isChosenInModels = (key: string): boolean =>
  key === "default_model" || key === "default_provider" || key.startsWith("model_ranking.") || (key.startsWith("routing.") && key !== "routing.auto" && !key.startsWith("routing.auto."));

export function sectionOf(key: string): string {
  return OF_KEY[key] ?? OF_PREFIX[key.split(".")[0] ?? ""] ?? "system";
}

const en = (...p: [string, T][]) => p as readonly (readonly [string, T])[];
const e = (label: T, help?: T, o: Omit<Meta, "label" | "help"> = {}): Meta => ({ label, help, ...o });

export const META: Record<string, Meta> = {
  // ------------------------------------------------------------------ accès et sécurité
  "auth.allowed_logins": e(["Utilisateurs autorisés", "Allowed users"], ["Logins admis à se connecter (adresses e-mail avec un SSO, comptes Tailscale sinon). Une entrée « *@exemple.com » admet tout un domaine. Une erreur ici peut vous fermer la porte.", "Logins allowed to sign in (email addresses with SSO, Tailscale accounts otherwise). An entry like “*@example.com” admits a whole domain. A mistake here can lock you out."], { kind: "list", ph: ["ajouter un login…", "add a login…"] }),
  "auth.operators": e(["Opérateurs", "Operators"], ["Logins qui conversent et lancent des tâches, sans toucher à la configuration, aux secrets, aux providers, aux serveurs MCP ni aux plugins.", "Logins that chat and run tasks, without access to configuration, secrets, providers, MCP servers or plugins."], { kind: "list", ph: ["ajouter un login…", "add a login…"] }),
  "auth.readers": e(["Lecteurs (lecture seule)", "Readers (read-only)"], ["Logins qui voient sessions, tableaux, mémoire et réglages, sans rien modifier.", "Logins that can see sessions, boards, memory and settings, but change nothing."], { kind: "list", ph: ["ajouter un login…", "add a login…"] }),
  "approvals.mode": e(["Mode d'approbation des outils", "Tool approval mode"], ["Qui valide les actions sensibles d'un agent : vous à chaque fois, un modèle qui tranche les cas simples, ou personne.", "Who validates an agent's sensitive actions: you each time, a model that settles simple cases, or nobody."], { kind: "enum", options: en(["manual", ["Manuel : une carte à chaque action", "Manual: a card for each action"]], ["smart", ["Intelligent : un modèle tranche les cas simples", "Smart: a model settles simple cases"]], ["off", ["Désactivé : tout est autorisé", "Off: everything is allowed"]]) }),
  "approvals.cron_mode": e(["Approbations des tâches planifiées", "Scheduled-job approvals"], ["Que faire d'une action sensible demandée par une tâche récurrente, quand personne n'est là pour répondre.", "What to do with a sensitive action requested by a recurring job when nobody is there to answer."], { kind: "enum", options: en(["card", ["Carte (attendre une réponse)", "Card (wait for an answer)"]], ["smart", ["Un modèle tranche", "A model decides"]], ["deny", ["Refuser", "Deny"]]) }),
  "approvals.suggest_rules": e(["Proposer de ne plus demander", "Suggest to stop asking"], ["Quand quelqu'un accepte toujours la même commande, neo lui propose d'en faire une règle. Désactivé, les règles déjà acceptées ne s'appliquent plus.", "When someone keeps accepting the same command, neo suggests making it a rule. When off, the rules already accepted no longer apply."], { kind: "bool" }),
  "approvals.allow": e(["Actions toujours autorisées", "Always-allowed actions"], ["Actions pré-approuvées, au format « outil:action » (par exemple shell_exec:ls).", "Pre-approved actions, written as “tool:action” (for example shell_exec:ls)."], { kind: "list", ph: ["outil:action", "tool:action"] }),
  "approvals.deny": e(["Actions toujours refusées", "Always-denied actions"], ["Actions refusées sans demander, au format « outil:action ».", "Actions refused without asking, written as “tool:action”."], { kind: "list", ph: ["outil:action", "tool:action"] }),
  "interface.reasoning": e(["Raisonnement du modèle", "Model reasoning"], ["Ce que l'interface web montre de la réflexion du modèle avant sa réponse. Chaque personne peut choisir autrement dans Apparence.", "What the web interface shows of the model's thinking before its answer. Each person can choose otherwise in Appearance."], { kind: "enum", options: en(["hidden", ["Masqué (temps seulement)", "Hidden (time only)"]], ["collapsed", ["Replié (une ligne)", "Collapsed (one line)"]], ["shown", ["Affiché", "Shown"]]) }),
  "interface.ratings": e(["Noter les réponses", "Rating of answers"], ["Les boutons « bonne » et « mauvaise réponse » sous les réponses.", "The “good” and “bad answer” buttons under the answers."]),
  "interface.share_days": e(["Durée maximale d'un lien partagé", "Longest life of a shared link"], ["Une conversation peut se partager par un lien de lecture, qui expire. 0 désactive ces liens, y compris ceux déjà envoyés.", "A conversation can be shared through a read-only link, which expires. 0 turns these links off, those already sent included."], { kind: "int", unit: "j", zero: ["Désactivé", "Off"] }),
  "security.redact_tool_output": e(["Masquer les secrets dans les sorties d'outils", "Redact secrets in tool output"], ["Remplace les clés et jetons reconnus dans ce que renvoie un outil avant de le montrer au modèle.", "Replaces recognised keys and tokens in what a tool returns before the model sees it."]),
  "security.taint": e(["Contenu venu de l'extérieur", "Content from outside"], ["Après une réponse du web ou d'un serveur MCP, que faire des appels d'outils suivants : les laisser passer, avertir dans la carte d'approbation, ou tout valider.", "After a web or MCP reply, what to do with the next tool calls: let them through, warn on the approval card, or require validation."], { kind: "enum", options: en(["off", ["Ignorer", "Ignore"]], ["warn", ["Avertir", "Warn"]], ["strict", ["Valider chaque appel", "Validate every call"]]) }),
  "security.taint_tools": e(["Outils réputés non fiables", "Outputs treated as untrusted"], ["Noms d'outils dont la réponse compte comme venue de l'extérieur, en plus du web et de MCP.", "Names of tools whose reply counts as coming from outside, in addition to web and MCP."], { kind: "list", ph: ["nom d'outil", "tool name"] }),

  // ------------------------------------------------------------------ modèles et routage
  default_provider: e(["Fournisseur par défaut", "Default provider"], ["Le fournisseur des modèles qui n'en précisent pas (onglet Modèles).", "The provider of models that do not name one (Models tab)."]),
  default_model: e(["Modèle par défaut", "Default model"], ["Nom du modèle déclaré (onglet Modèles) que prend une nouvelle conversation.", "Name of the declared model (Models tab) used by a new conversation."], { ph: ["(premier modèle déclaré)", "(first declared model)"] }),
  "llm.base_url": e(["Adresse de l'API", "API address"], ["Adresse du fournisseur de modèles du provider par défaut (par exemple https://openrouter.ai/api/v1).", "Address of the default provider's model API (for example https://openrouter.ai/api/v1)."]),
  "llm.api_key_env": e(["Variable de la clé d'API", "API key variable"], ["Nom (jamais la valeur) de la variable de .env qui contient la clé du provider par défaut.", "Name (never the value) of the .env variable holding the default provider's key."]),
  "llm.model": e(["Identifiant du modèle", "Model identifier"], ["Identifiant du modèle du provider par défaut (par exemple openai/gpt-4o-mini).", "Model identifier at the default provider (for example openai/gpt-4o-mini)."]),
  "fallback.on": e(["Déclencheurs du modèle de secours", "Fallback triggers"], ["Les échecs qui font passer au modèle de secours d'un modèle déclaré.", "The failures that switch to a model's fallback."], { kind: "multi", options: en(["rate_limit", ["Limite de débit", "Rate limit"]], ["server_error", ["Erreur du serveur", "Server error"]], ["timeout", ["Délai dépassé", "Timeout"]], ["network", ["Réseau", "Network"]], ["auth", ["Authentification", "Authentication"]], ["context_exceeded", ["Contexte dépassé", "Context exceeded"]]) }),
  "fallback.cooldown_secs": e(["Durée pendant laquelle on évite un modèle en échec", "How long a failing model is avoided"], ["Un modèle qui vient d'échouer est évité ce temps. 0 : pas d'évitement.", "A model that just failed is avoided for this long. 0: no avoidance."], { kind: "int", unit: "s", min: 0, max: 600, zero: ["Pas d'évitement", "No avoidance"] }),
  "fallback.max_switches": e(["Bascules au plus par appel", "Maximum switches per call"], ["Combien de modèles de secours essayer pour un même appel. 0 : jamais de bascule.", "How many fallback models to try for a single call. 0: never switch."], { kind: "int", min: 0, max: 4, zero: ["Jamais", "Never"] }),
  "fallback.rate_limit_retries": e(["Nouveaux essais après « trop de requêtes »", "Tries after “too many requests”"], ["Combien de fois un tour attend puis réessaie quand le fournisseur refuse pour cause de débit (429).", "How many times a turn waits and tries again when the provider refuses for rate (429)."], { kind: "int", min: 0, max: 10, zero: ["Aucun", "None"] }),
  "fallback.rate_limit_max_wait_secs": e(["Attente la plus longue avant un essai", "Longest wait before a try"], ["Si le fournisseur demande d'attendre plus longtemps, le tour s'arrête avec l'erreur.", "If the provider asks to wait longer, the turn stops with the error."], { kind: "int", unit: "s", min: 1, max: 600 }),
  "fallback.transient_retries": e(["Nouveaux essais après une panne passagère", "Tries after a passing failure"], ["Erreur du fournisseur, réseau coupé ou réponse interrompue avant son premier mot : combien de fois réessayer, en attendant de plus en plus. Rien n'est rejoué : aucun outil n'a encore été appelé.", "Provider error, network cut or answer interrupted before its first word: how many times to try again, waiting longer each time. Nothing is replayed: no tool has been called yet."], { kind: "int", min: 0, max: 5, zero: ["Aucun", "None"] }),
  "fallback.order": e(["Ordre des modèles de secours", "Order of the fallback models"], undefined, { kind: "enum", options: en(["listed", ["Celui de la liste", "As listed"]], ["cheapest", ["Le moins cher d'abord", "Cheapest first"]]) }),
  "routing.auto": e(["Routage automatique par difficulté", "Automatic routing by difficulty"], ["Un modèle routeur (Jev via OpenRouter) classe chaque tour en simple, intermédiaire ou complexe ; le tour tourne sur le modèle de ce palier. Se choisit comme un modèle, sous le nom `auto` : seuls les agents, profils et conversations qui le nomment sont routés. L'effort de raisonnement peut aussi être réglé, par palier ou par le routeur.", "A router model (Jev via OpenRouter) rates each turn simple, intermediate or complex; the turn runs on that tier's model. Chosen like a model, as `auto`: only the agents, profiles and conversations that name it are routed. The reasoning effort can also be set, per tier or by the router."], { kind: "json" }),
  "routing.default": e(["Conversations", "Conversations"], ["Modèle des conversations qui n'en choisissent pas.", "Model for conversations that don't pick one."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.approval": e(["Approbation intelligente", "Smart approval"], ["Modèle qui tranche les approbations en mode intelligent.", "Model that settles approvals in smart mode."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.compression": e(["Compression du contexte", "Context compression"], ["Modèle qui résume une longue conversation.", "Model that summarises a long conversation."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.cron": e(["Tâches planifiées", "Scheduled jobs"], ["Modèle des tâches récurrentes.", "Model for recurring jobs."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.delegation": e(["Sous-agents", "Sub-agents"], ["Modèle des sous-agents lancés par un agent.", "Model for sub-agents started by an agent."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.image": e(["Génération d'images", "Image generation"], ["Modèle qui génère des images.", "Model that generates images."], { ph: ["(aucun)", "(none)"] }),
  "routing.kanban": e(["Workers du tableau Kanban", "Kanban workers"], ["Modèle des workers qui exécutent les tâches du tableau.", "Model for the workers that run board tasks."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.mcp": e(["Échantillonnage MCP", "MCP sampling"], ["Modèle qui répond quand un serveur MCP demande une génération.", "Model that answers when an MCP server asks for a completion."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.orchestrator": e(["Orchestrateur", "Orchestrator"], ["Modèle de l'agent qui coordonne les autres.", "Model of the agent that coordinates the others."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.plan": e(["Mode plan", "Plan mode"], ["Modèle qui rédige un plan avant d'agir.", "Model that drafts a plan before acting."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.session_search": e(["Recherche dans les sessions", "Session search"], ["Modèle qui résume les résultats d'une recherche dans l'historique.", "Model that summarises history search results."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.skills": e(["Revue des skills", "Skills review"], ["Modèle qui crée et relit les skills (curateur, mémorisation automatique).", "Model that creates and reviews skills (curator, automatic memory)."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.speech": e(["Synthèse vocale", "Speech synthesis"], ["Modèle qui lit un texte à voix haute.", "Model that reads text aloud."], { ph: ["(aucun)", "(none)"] }),
  "routing.title": e(["Titres de conversation", "Conversation titles"], ["Modèle qui nomme une conversation.", "Model that names a conversation."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.vision": e(["Vision", "Vision"], ["Modèle qui décrit une image jointe.", "Model that describes an attached image."], { ph: ["(modèle par défaut)", "(default model)"] }),
  "routing.video": e(["Génération de vidéos", "Video generation"], ["Modèle qui génère des vidéos (API asynchrone /videos).", "Model that generates videos (asynchronous /videos API)."], { ph: ["(aucun)", "(none)"] }),
  "routing.voice": e(["Transcription de la voix", "Voice transcription"], ["Modèle qui transcrit la voix en texte.", "Model that turns speech into text."], { ph: ["(aucun)", "(none)"] }),
  "routing.web_extract": e(["Lecture de pages web", "Web page reading"], ["Modèle qui résume une page web lue par l'agent.", "Model that summarises a web page read by the agent."], { ph: ["(modèle par défaut)", "(default model)"] }),

  // ------------------------------------------------------------------ budgets
  "budget.daily_tokens": e(["Jetons par jour", "Tokens per day"], ["Plafond de jetons pour tout le serveur et par jour UTC ; au-delà, le tour suivant est refusé.", "Token ceiling for the whole server per UTC day; beyond it the next turn is refused."], { kind: "int", ph: ["Aucun plafond", "No ceiling"] }),
  "budget.daily_usd": e(["Dollars par jour", "Dollars per day"], ["Plafond de dépense par jour UTC, d'après le coût facturé par le fournisseur quand il le rapporte, sinon d'après le prix déclaré du modèle.", "Spending ceiling per UTC day, based on the cost the provider reports as billed, otherwise on the model's declared price."], { kind: "float", ph: ["Aucun plafond", "No ceiling"] }),
  "budget.turn_rounds": e(["Tours d'outils par tour", "Tool rounds per turn"], ["Nombre d'allers-retours avec les outils permis dans un seul tour.", "How many tool round-trips a single turn may make."], { kind: "int", ph: ["Aucun plafond", "No ceiling"] }),
  "budget.turn_tokens": e(["Jetons par tour", "Tokens per turn"], ["Plafond de jetons d'un seul tour ; atteint, l'agent conclut en clair.", "Token ceiling of a single turn; once reached the agent wraps up in plain text."], { kind: "int", ph: ["Aucun plafond", "No ceiling"] }),
  "budget.turn_usd": e(["Dollars par tour", "Dollars per turn"], ["Plafond de dépense d'un seul tour.", "Spending ceiling of a single turn."], { kind: "float", ph: ["Aucun plafond", "No ceiling"] }),
  "budget.profiles": e(["Plafonds par agent", "Per-agent ceilings"], ["Plafonds propres à un agent, qui remplacent les plafonds ci-dessus. Objet JSON : {\"nom\": {\"daily_usd\": 5}}.", "Ceilings specific to an agent, overriding those above. JSON object: {\"name\": {\"daily_usd\": 5}}."], { kind: "json" }),

  // ------------------------------------------------------------------ outils et exécution
  "tools.enabled": e(["Activer les outils", "Enable tools"], ["Offre à l'agent les fichiers, le shell, le web et le code. Demande le démon d'outils (neo-tools.service).", "Offers the agent files, shell, web and code. Needs the tools daemon (neo-tools.service)."]),
  "tools.socket": e(["Socket du démon d'outils", "Tools daemon socket"], undefined, { ph: ["/run/neo/tools.sock", "/run/neo/tools.sock"] }),
  "tools.max_rounds": e(["Tours d'outils par tour", "Tool rounds per turn"], ["Nombre maximal d'allers-retours avec les outils dans un tour.", "Maximum number of tool round-trips in a turn."], { kind: "int", min: 1 }),
  "tools.max_turn_s": e(["Durée maximale d'un tour", "Maximum turn duration"], ["Au-delà, le tour est annulé (garde-fou, pas une contrainte de travail).", "Beyond it the turn is cancelled (a safety net, not a working limit)."], { kind: "int", unit: "s", min: 60 }),
  "tools.max_waiting_per_person": e(["Messages en attente par personne", "Messages waiting per person"], ["Au plus pour une personne ; au-delà son message est refusé. 0 (défaut) : pas de limite propre.", "At most for one person; beyond, their message is refused. 0 (default): no limit of their own."]),
  "tools.max_turns_share": e(["Part des emplacements par personne", "Share of the slots per person"], ["En pourcentage : au plus cette part des tours en même temps pour une personne. 0 (défaut) : pas de limite.", "In percent: at most this part of the turns at once for one person. 0 (default): no limit."]),
  "tools.max_turns_per_person": e(["Tours en même temps par personne", "Turns at the same time per person"], ["Au plus pour une personne ; ses suivants attendent, les autres passent. 0 (défaut) : pas de limite.", "At most for one person; their next ones wait, the others pass. 0 (default): no limit."], { kind: "int", min: 0, max: 64 }),
  "tools.max_concurrent_turns": e(["Tours en même temps", "Turns at the same time"], ["Conversations, tâches planifiées, Kanban et salons qui avancent à la fois sur le serveur. Les autres attendent. 2 par défaut.", "Conversations, scheduled jobs, Kanban and rooms moving at once on the server. The others wait. 2 by default."], { kind: "int", min: 1, max: 64 }),
  "tools.max_waiting_turns": e(["Messages en attente", "Waiting messages"], ["Messages qui peuvent attendre une place. Au-delà, un nouveau message est refusé aussitôt. 100 par défaut.", "Messages that may wait for a slot. Beyond, a new message is refused at once. 100 by default."], { kind: "int", min: 1, max: 1000 }),
  "tools.approval_timeout_s": e(["Délai pour répondre à une approbation", "Time to answer an approval"], ["Passé ce délai, la carte d'approbation est refusée.", "After this delay the approval card is refused."], { kind: "int", unit: "s" }),
  "tools.shell.timeout_s": e(["Durée maximale d'une commande shell", "Shell command time limit"], ["Une commande plus longue est interrompue.", "A longer command is interrupted."], { kind: "int", unit: "s", min: 1 }),
  "tools.shell.compact_output": e(["Sorties de commandes raccourcies", "Shortened command output"], ["Le modèle lit l'essentiel des tests, des compilations et de git ; la sortie complète reste disponible.", "The model reads the essentials of tests, builds and git; the full output stays available."]),
  "tools.limits.memory_mb": e(["Mémoire d'une commande", "Memory of a command"], ["Au-delà, la commande est arrêtée. 0 : la moitié de la mémoire du service des outils, 256 Mio au moins.", "Beyond it the command is stopped. 0: half of the memory of the tools service, 256 MiB at least."], { kind: "int", unit: "mo", min: 0, zero: ["Automatique", "Automatic"] }),
  "tools.limits.processes": e(["Processus d'une commande", "Processes of a command"], ["Processus et fils d'exécution en même temps. 0 : selon la mémoire, 64 au moins.", "Processes and threads at the same time. 0: depending on the memory, 64 at least."], { kind: "int", min: 0, zero: ["Automatique", "Automatic"] }),
  "tools.limits.cpu_percent": e(["Processeur d'une commande", "Processor of a command"], ["En pourcentage d'un cœur : 200 pour deux cœurs. 0 : la moitié des cœurs, un au moins.", "In percent of one core: 200 for two cores. 0: half of the cores, one at least."], { kind: "int", min: 0, zero: ["Automatique", "Automatic"] }),
  "tools.allow.always": e(["Actions d'outils toujours autorisées", "Always-allowed tool actions"], ["Clés « outil:action » validées d'avance (par exemple read_file:*).", "“tool:action” keys approved in advance (for example read_file:*)."], { kind: "list", ph: ["outil:action", "tool:action"] }),
  "tools.code_intel.enabled": e(["Intelligence de code", "Code intelligence"], ["Offre l'outil qui trouve où un nom est défini ou utilisé dans le code, et les erreurs de syntaxe. En lecture seule.", "Offers the tool that finds where a name is defined or used in the code, and syntax errors. Read-only."]),
  "tools.code_intel.language_server": e(["Serveur de langage (éditeur)", "Language server (editor)"], ["Dans un éditeur (neo acp, outils sur la machine), demande d'abord à rust-analyzer. Il peut exécuter du code du dépôt : à réserver aux dépôts de confiance.", "In an editor (neo acp, tools on the machine), asks rust-analyzer first. It may run code of the repository: for trusted repositories only."]),
  "tools.code_intel.language_server_unsandboxed": e(["Serveur de langage sans isolation", "Language server without isolation"], ["Lance rust-analyzer avec vos droits. Sinon il est confiné (Linux) : dossier en lecture seule, sans réseau.", "Runs rust-analyzer as you. Otherwise it is confined (Linux): the folder read only, no network."]),
  "tools.checkpoints.enabled": e(["Instantanés avant écriture", "Snapshots before writes"], ["Garde un instantané des fichiers avant qu'ils soient modifiés et offre l'outil de retour en arrière.", "Keeps a snapshot of files before they are changed and offers the rollback tool."]),
  "tools.checkpoints.max_bytes": e(["Taille maximale d'un point de contrôle", "Maximum checkpoint size"], undefined, { kind: "int", unit: "o" }),
  "tools.checkpoints.max_per_session": e(["Points de contrôle par session", "Checkpoints per session"], undefined, { kind: "int" }),
  "code.enabled": e(["Mode Code", "Code mode"], ["Sessions liées à un dépôt GitHub ou GitLab, dans un dossier détruit à la fin. Le serveur clone, pousse et ouvre les PR.", "Sessions tied to a GitHub or GitLab repository, in a folder destroyed at the end. The server clones, pushes and opens the PRs."]),
  "code.token_env": e(["Secret du jeton GitHub", "GitHub token secret"], ["Nom (jamais la valeur) du secret partagé qui contient le jeton. Vide : GITHUB_TOKEN, puis GH_TOKEN.", "Name (never the value) of the shared secret holding the token. Empty: GITHUB_TOKEN, then GH_TOKEN."], { ph: ["GITHUB_TOKEN", "GITHUB_TOKEN"] }),
  "code.client_id": e(["Application OAuth GitHub", "GitHub OAuth app"], ["Identifiant client d'une application OAuth GitHub, « device flow » activé. Chacun se connecte alors avec son propre compte.", "Client ID of a GitHub OAuth app with the device flow enabled. Everyone then signs in with their own account."], { ph: ["Ov23li…", "Ov23li…"] }),
  "code.clone_depth": e(["Commits d'historique clonés", "Commits of history cloned"], ["0 : tout l'historique (plus lent sur un gros dépôt).", "0: the whole history (slower on a large repository)."], { kind: "int", min: 0, max: 100000, zero: ["Tout l'historique", "Whole history"] }),
  "code.git_timeout_s": e(["Délai d'un échange avec GitHub ou GitLab", "Time allowed for a GitHub or GitLab exchange"], undefined, { kind: "int", unit: "s", min: 10, max: 1800 }),
  "code.keep_days": e(["Dossier d'une session inactive", "Folder of an idle session"], ["Détruit après ce délai si tout est poussé, et recréé quand la session reprend.", "Destroyed after this delay when everything is pushed, and made again when the session resumes."], { kind: "int", unit: "j", min: 1, max: 365 }),
  "code.branch_prefix": e(["Préfixe des branches créées", "Prefix of the branches created"], ["Quand la branche choisie est la branche par défaut ou protégée, le travail se fait sur une nouvelle branche.", "When the chosen branch is the default one or protected, the work happens on a new branch."], { ph: ["neo/", "neo/"] }),
  "code.issues.enabled": e(["Issues confiées à l'agent", "Issues handed to the agent"], ["Une étiquette posée sur une issue ouvre une session de code, qui propose une PR. Les dépôts se choisissent dans l'écran Code.", "A label put on an issue opens a code session, which proposes a PR. The repositories are chosen on the Code screen."]),
  "code.issues.interval_s": e(["Pause entre deux passages sur les issues", "Pause between two looks at the issues"], undefined, { kind: "int", unit: "s", min: 30, max: 3600 }),
  "code.issues.max_per_day": e(["Sessions par jour pour des issues", "Sessions a day for issues"], ["Tous dépôts confondus. Au-delà, les issues suivantes attendent.", "All repositories together. Past that, the next issues wait."], { kind: "int", min: 1, max: 500 }),
  "code.watch.enabled": e(["Suivi des PR", "PR follow-up"], ["Propose de suivre la PR d'une session de code : contrôles en échec, conflits, commentaires.", "Offers to follow the PR of a code session: failed checks, conflicts, comments."]),
  "code.watch.interval_s": e(["Pause entre deux passages", "Pause between two looks"], undefined, { kind: "int", unit: "s", min: 30, max: 3600 }),
  "code.watch.max_rounds": e(["Tours de suite sans vous", "Turns in a row without you"], ["Au-delà, le suivi se met en pause et vous attend.", "Past that, the follow-up pauses and waits for you."], { kind: "int", min: 1, max: 50 }),
  "code.watch.authors": e(["Comptes écoutés en plus", "Other accounts listened to"], ["Seules les personnes qui peuvent écrire dans le dépôt sont écoutées. Ajoutez ici les robots de relecture.", "Only people who can write to the repository are listened to. Add review bots here."], { ph: ["relecteur[bot]", "reviewer[bot]"] }),
  "code.api_url": e(["Adresse de l'API GitHub", "GitHub API address"], ["Pour GitHub Enterprise : https://<hôte>/api/v3.", "For GitHub Enterprise: https://<host>/api/v3."], { ph: ["https://api.github.com", "https://api.github.com"] }),
  "code.web_url": e(["Adresse de GitHub", "GitHub address"], ["Pour GitHub Enterprise : https://<hôte>.", "For GitHub Enterprise: https://<host>."], { ph: ["https://github.com", "https://github.com"] }),
  "code.gitlab.token_env": e(["Secret du jeton GitLab", "GitLab token secret"], ["Nom (jamais la valeur) du secret partagé qui contient le jeton. Vide : GITLAB_TOKEN.", "Name (never the value) of the shared secret holding the token. Empty: GITLAB_TOKEN."], { ph: ["GITLAB_TOKEN", "GITLAB_TOKEN"] }),
  "code.gitlab.client_id": e(["Application OAuth GitLab", "GitLab OAuth app"], ["Identifiant d'une application OAuth GitLab, non confidentielle, avec le droit « api ». Chacun se connecte alors avec son propre compte.", "Application ID of a GitLab OAuth app, not confidential, with the “api” scope. Everyone then signs in with their own account."]),
  "code.gitlab.web_url": e(["Adresse de GitLab", "GitLab address"], ["Pour un GitLab hébergé chez vous : https://<hôte>.", "For a self-managed GitLab: https://<host>."], { ph: ["https://gitlab.com", "https://gitlab.com"] }),
  "tools.code_state": e(["État de l'exécuteur de code", "Code runner state"], ["Garde les variables, imports et fonctions d'un appel de code à l'autre dans une session.", "Keeps variables, imports and functions from one code call to the next within a session."]),
  "tools.credentials": e(["Commandes à identifiants", "Commands with credentials"], ["Commandes que l'agent peut lancer avec des identifiants, par nom. Les secrets restent dans .env : on n'écrit ici que des références ${NOM}. Vide : l'outil n'existe pas. Objet JSON.", "Commands the agent can run with credentials, by name. Secrets stay in .env: only ${NAME} references are written here. Empty: the tool does not exist. JSON object."], { kind: "json" }),
  "tools.envs": e(["Environnements Python et Node", "Python and Node environments"], ["Les commandes tournent dans un environnement Python et Node propre à chaque agent et à chaque projet (venv, préfixe npm, caches).", "Commands run in a Python and Node environment per agent and project (venv, npm prefix, caches)."]),
  "tools.files.fuzzy_patch": e(["Correctifs tolérants", "Tolerant patches"], ["Tolère les écarts d'espaces et d'indentation quand le texte exact est introuvable (refusé si plusieurs endroits conviennent).", "Tolerates whitespace and indentation differences when the exact text is missing (refused if several places match)."]),
  "tools.files.multi_patch": e(["Correctifs multi-fichiers", "Multi-file patches"], ["Accepte un correctif qui touche plusieurs fichiers, appliqué en entier ou pas du tout.", "Accepts a patch touching several files, applied entirely or not at all."]),
  "tools.files.read_before_write": e(["Lire avant d'écrire", "Read before writing"], ["Refuse de modifier un fichier que l'agent n'a pas lu dans ce tour.", "Refuses to change a file the agent has not read in this turn."]),
  "tools.files.refuse_binary": e(["Refuser les fichiers binaires", "Refuse binary files"], ["Empêche d'ouvrir un fichier binaire comme du texte.", "Prevents opening a binary file as text."]),
  "tools.files.syntax_check": e(["Vérifier la syntaxe après écriture", "Check syntax after writing"], ["Contrôle un fichier de code qui vient d'être modifié et signale l'erreur à l'agent.", "Checks a code file that was just changed and reports the error to the agent."]),
  "tools.lazy": e(["Outils découverts à la demande", "Tools discovered on demand"], ["Outils peu fréquents que le modèle va chercher quand il en a besoin, ce qui économise du contexte. Vide : tous les outils sont envoyés.", "Rarely used tools that the model looks up when it needs them, which saves context. Empty: every tool is sent."], { kind: "list", ph: ["nom d'outil", "tool name"] }),
  "tools.mcp_code_mode": e(["Mode code pour MCP", "MCP code mode"], ["L'agent appelle les outils MCP depuis un programme plutôt qu'un par un, ce qui économise du contexte.", "The agent calls MCP tools from a program rather than one by one, which saves context."]),
  "tools.network.mode": e(["Accès réseau des outils", "Tool network access"], ["Ce que les commandes de l'agent peuvent joindre sur le réseau.", "What the agent's commands can reach on the network."], { kind: "enum", options: en(["open", ["Libre", "Open"]], ["allowlist", ["Seulement les hôtes autorisés", "Allowed hosts only"]], ["deny", ["Aucun accès", "No access"]]) }),
  "tools.network.allow": e(["Hôtes autorisés", "Allowed hosts"], ["Les hôtes joignables quand l'accès est limité aux hôtes autorisés.", "The hosts reachable when access is limited to allowed hosts."], { kind: "list", ph: ["exemple.com", "example.com"] }),
  "tools.network.internal": e(["Services internes", "Internal services"], ["nom:port et plage privée où il doit se résoudre ; à déclarer aussi dans le fichier du démon (install.sh).", "name:port and the private range it must resolve to; declare it in the daemon's file too (install.sh)."], { kind: "list", ph: ["git.corp.internal:443 10.20.0.5/32", "git.corp.internal:443 10.20.0.5/32"] }),
  "tools.packages": e(["Installation de paquets", "Package installation"], ["Si l'agent peut installer des paquets (pip, npm…) : jamais, ou avec votre approbation.", "Whether the agent may install packages (pip, npm…): never, or with your approval."], { kind: "enum", options: en(["deny", ["Jamais", "Never"]], ["approve", ["Avec approbation", "With approval"]]) }),
  "tools.process.enabled": e(["Processus d'arrière-plan", "Background processes"], ["Autorise l'agent à lancer des processus qui durent (serveur de développement, surveillance).", "Lets the agent start long-running processes (dev server, watcher)."]),
  "tools.process.max_lifetime_s": e(["Durée de vie d'un processus", "Process lifetime"], undefined, { kind: "int", unit: "s" }),
  "tools.process.max_per_session": e(["Processus par session", "Processes per session"], undefined, { kind: "int" }),
  "tools.process.max_total": e(["Processus en tout", "Processes in total"], ["Nombre maximal de processus d'arrière-plan sur le serveur.", "Maximum number of background processes on the server."], { kind: "int" }),
  "tools.process.pty": e(["Terminal interactif (PTY)", "Interactive terminal (PTY)"], ["Donne aux processus un vrai terminal, utile pour les programmes interactifs.", "Gives processes a real terminal, useful for interactive programs."]),
  "tools.profile_socket": e(["Un démon d'outils par agent", "One tools daemon per agent"], ["Chemin absolu contenant {profile} (par exemple /run/neo-tools/{profile}.sock). Vide : un seul démon pour tous.", "Absolute path containing {profile} (for example /run/neo-tools/{profile}.sock). Empty: a single daemon for all."], { ph: ["(un seul démon)", "(single daemon)"] }),
  "tools.provisioner_socket": e(["Service de provisionnement", "Provisioning service"], ["Avec un démon par agent : crée celui d'un agent à son premier appel d'outil et l'arrête à sa suppression.", "With one daemon per agent: creates an agent's on its first tool call and stops it when the agent is deleted."], { ph: ["(aucun)", "(none)"] }),
  "tools.share_socket": e(["Dossier de partage", "Share folder"], ["Service neo-share, sous votre compte : les dossiers de ~/neo-share que vous prêtez aux agents (Réglages › Partage).", "The neo-share service, under your account: the folders of ~/neo-share you lend to agents (Settings › Sharing)."], { ph: ["(aucun)", "(none)"] }),
  "tools.root_profiles": e(["Agents exécutés en root (développement)", "Agents run as root (development)"], ["Développement seulement : agents dont le shell et les fichiers tournent en root sur l'hôte.", "Development only: agents whose shell and files run as root on the host."], { kind: "list", ph: ["nom d'agent", "agent name"] }),
  "tools.root_socket": e(["Socket du démon root (développement)", "Root daemon socket (development)"], ["Développement seulement.", "Development only."], { ph: ["(aucun)", "(none)"] }),
  "tools.roots": e(["Dossiers de l'hôte accessibles", "Accessible host folders"], ["Dossiers que les outils adressent par @nom/… Vide : rien de l'hôte n'est exposé. Le démon d'outils lit sa propre liste et décide.", "Folders the tools address as @name/… Empty: nothing of the host is exposed. The tools daemon reads its own list and decides."], { kind: "list", ph: ["/chemin/absolu", "/absolute/path"] }),
  "tools.secrets_passthrough": e(["Secrets injectés dans les outils", "Secrets injected into tools"], ["Noms de variables (par exemple GH_TOKEN) dont la valeur, lue dans .env au démarrage, est injectée dans les appels d'outils. Le démon ne reçoit que les noms.", "Variable names (for example GH_TOKEN) whose value, read from .env at startup, is injected into tool calls. The daemon only receives the names."], { kind: "list", ph: ["NOM_DE_VARIABLE", "VARIABLE_NAME"] }),
  "delegation.child_timeout_s": e(["Durée maximale d'un sous-agent", "Longest a sub-agent may run"], ["Un sous-agent (mode Matrix compris) qui travaille plus longtemps est arrêté. 600 s par défaut, 4 h au plus.", "A sub-agent (Matrix mode's included) that works longer is stopped. 600 s by default, 4 h at most."], { kind: "int", unit: "s", min: 60, max: 14400 }),
  "delegation.explore_rounds": e(["Tours d'outils d'une exploration", "Tool rounds of an exploration"], ["Combien de recherches et de lectures « explore » peut enchaîner, sans dépasser la limite des sous-agents.", "How many searches and reads explore may chain, never above the sub-agents' limit."], { kind: "int", min: 1, max: 200 }),
  "delegation.llm_concurrency": e(["Sous-agents qui réfléchissent à la fois", "Sub-agents thinking at once"], ["Appels au modèle des sous-agents en même temps, sur tout le serveur (le mode Matrix a sa propre limite). Plus haut : plus rapide, mais plus de limites de débit.", "Model calls sub-agents make at once, on the whole server (Matrix mode has its own limit). Higher is faster, and hits rate limits sooner."], { kind: "int", min: 1, max: 16 }),
  "delegation.fallback": e(["Reprise par un modèle plus capable", "Retry on a stronger model"], ["Un sous-agent sur un modèle moins cher que celui de son parent qui échoue est relancé sur le modèle du parent.", "A sub-agent on a cheaper model than its parent's that fails is retried on the parent's model."]),
  "delegation.fan_out.concurrency": e(["Mode Matrix : agents à la fois", "Matrix mode: agents at a time"], ["Combien de sous-agents d'une dispersion travaillent en même temps.", "How many sub-agents of a fan-out work at the same time."], { kind: "int", min: 1, max: 16 }),
  "delegation.fan_out.confirm_above": e(["Mode Matrix : accord au-delà de", "Matrix mode: ask above"], ["Une dispersion de plus d'agents que ce nombre demande votre accord avant de partir. 0 : toujours.", "A fan-out of more agents than this asks for your approval before it starts. 0: always."], { kind: "int", min: 0, max: 200 }),
  "delegation.fan_out.enabled": e(["Mode Matrix", "Matrix mode"], ["Propose, conversation par conversation, de laisser l'agent décomposer le travail entre plusieurs sous-agents.", "Offers, conversation by conversation, to let the agent split the work between several sub-agents."]),
  "delegation.fan_out.max_agents": e(["Mode Matrix : agents au plus", "Matrix mode: agents at most"], ["Nombre maximal de sous-agents d'une dispersion, toutes phases comprises.", "Maximum number of sub-agents of a fan-out, all phases included."], { kind: "int", min: 1, max: 200 }),
  "delegation.max_children": e(["Sous-agents en parallèle", "Parallel sub-agents"], ["Nombre maximal de sous-agents en même temps.", "Maximum number of sub-agents at once."], { kind: "int", min: 1 }),
  "delegation.max_rounds": e(["Tours d'outils par sous-agent", "Tool rounds per sub-agent"], undefined, { kind: "int", min: 1 }),
  "delegation.workflow.concurrency": e(["Workflows : tâches à la fois", "Workflows: tasks at a time"], ["Combien de tâches d'un graphe travaillent en même temps.", "How many tasks of a graph work at the same time."], { kind: "int", min: 1, max: 8 }),
  "delegation.workflow.enabled": e(["Workflows", "Workflows"], ["Offre à l'agent l'outil qui enchaîne des tâches dépendantes entre plusieurs sous-agents, chacune vérifiée avant la suivante. Chaque lancement demande votre accord.", "Offers the agent the tool that chains dependent tasks between several sub-agents, each checked before the next one. Each run asks for your approval."]),
  "delegation.workflow.max_cost_usd": e(["Workflows : dépense au plus", "Workflows: spending at most"], ["En dollars, pour une exécution. 0 : pas de limite propre, les budgets du serveur s'appliquent.", "In dollars, for one run. 0: no limit of its own, the server's budgets apply."], { kind: "int", min: 0, max: 10000 }),
  "delegation.workflow.max_depth": e(["Workflows : longueur de chaîne", "Workflows: chain length"], ["Nombre de tâches de la plus longue suite de dépendances.", "Number of tasks of the longest chain of dependencies."], { kind: "int", min: 1, max: 20 }),
  "delegation.workflow.max_fan_out": e(["Workflows : tâches en attente d'une même", "Workflows: tasks waiting for one"], ["Nombre de tâches qui peuvent dépendre de la même.", "Number of tasks that may depend on the same one."], { kind: "int", min: 1, max: 20 }),
  "delegation.workflow.max_retries": e(["Workflows : nouveaux essais", "Workflows: retries"], ["Nombre d'essais supplémentaires qu'une tâche peut demander.", "Number of further attempts a task may ask for."], { kind: "int", min: 0, max: 5 }),
  "delegation.workflow.max_seconds": e(["Workflows : durée au plus", "Workflows: time at most"], ["Temps de travail d'une exécution.", "Working time of one run."], { kind: "int", unit: "s", min: 10, max: 86400 }),
  "delegation.workflow.auto_resume": e(["Workflows : reprise au redémarrage", "Workflows: resume after a restart"], ["Au démarrage, le serveur reprend les graphes coupés quand aucune tâche en cours n'avait un appel à effet resté sans résultat. Les demandes d'accord restent les mêmes.", "At start, the server resumes the graphs it was cut in when no task at work had a call with an effect left without a result. Approval requests stay the same."]),
  "delegation.workflow.max_tasks": e(["Workflows : tâches par graphe", "Workflows: tasks per graph"], undefined, { kind: "int", min: 1, max: 50 }),
  "delegation.workflow.max_tokens": e(["Workflows : jetons au plus", "Workflows: tokens at most"], ["Jetons de tous les agents d'une exécution.", "Tokens of all the agents of one run."], { kind: "int", min: 1000, max: 100000000 }),
  "delegation.worktrees": e(["Copie Git par sous-agent", "Git worktree per sub-agent"], ["Un sous-agent peut demander sa propre copie Git du dépôt (branche neo/<id>), avec une carte d'approbation.", "A sub-agent may ask for its own Git copy of the repository (branch neo/<id>), with an approval card."]),
  "engines.allow_operators": e(["Harnais ouverts aux opérateurs", "Harnesses open to operators"], ["Les opérateurs peuvent utiliser un harnais externe, pas seulement les administrateurs. Exige les harnais isolés.", "Operators can use an external harness, not only administrators. Requires sandboxed harnesses."]),
  "engines.sandbox": e(["Harnais isolés", "Sandboxed harnesses"], ["Lance les harnais externes sous un utilisateur dédié.", "Runs external harnesses under a dedicated user."]),
  "engines.socket": e(["Socket des harnais", "Harness socket"], undefined),

  // ------------------------------------------------------------------ web et médias
  "web.extract.enabled": e(["Lecture de pages web", "Web page reading"], ["Offre à l'agent l'outil qui lit une page et en extrait le texte.", "Offers the agent the tool that reads a page and extracts its text."]),
  "web.extract.cache_ttl_s": e(["Durée de conservation d'une page", "Page cache duration"], ["Une page déjà lue est resservie depuis la mémoire pendant ce temps.", "A page already read is served from memory for this long."], { kind: "int", unit: "s" }),
  "web.extract.max_chars": e(["Taille maximale d'une page", "Maximum page size"], ["Le texte extrait est coupé au-delà.", "Extracted text is cut beyond this."], { kind: "int", unit: "car" }),
  "web.extract.max_urls": e(["Pages par appel", "Pages per call"], undefined, { kind: "int" }),
  "web.browser.enabled": e(["Navigateur de l'agent", "Agent browser"], ["Offre à l'agent un vrai navigateur isolé (ouvrir, cliquer, écrire, capturer). Il faut Chromium sur la machine des outils.", "Offers the agent a real, isolated browser (open, click, type, capture). Needs Chromium on the tools machine."]),
  "web.browser.max_chars": e(["Texte rendu par page", "Text returned per page"], ["Caractères lus par l'agent à chaque action ; il peut demander la suite.", "Characters the agent reads per action; it can ask for the rest."], { kind: "int", unit: "car" }),
  "web.browser.idle_s": e(["Fermeture après inactivité", "Close when idle"], ["Le navigateur d'une conversation est fermé, et son profil effacé, après ce temps sans action.", "A conversation's browser is closed, and its profile erased, after this long without an action."], { kind: "int", unit: "s" }),
  "computer.desktop.enabled": e(["Bureau isolé de l'agent", "Agent's isolated desktop"], ["Offre à l'agent un écran, une souris et un clavier à lui, pour les programmes à fenêtres. Il faut Xvfb et ces programmes sur la machine des outils.", "Gives the agent a screen, a mouse and a keyboard of its own, for programs with windows. Needs Xvfb and those programs on the tools machine."]),
  "computer.desktop.size": e(["Taille de l'écran", "Screen size"], ["Un écran plus petit se lit mieux par le modèle, et coûte moins.", "A smaller screen is easier for the model to read, and costs less."], { kind: "enum", options: en(["1280x800", ["1280 × 800", "1280 × 800"]], ["1024x768", ["1024 × 768", "1024 × 768"]], ["1280x1024", ["1280 × 1024", "1280 × 1024"]], ["1440x900", ["1440 × 900", "1440 × 900"]]) }),
  "computer.desktop.idle_s": e(["Fermeture après inactivité", "Close when idle"], ["Le bureau d'une conversation est fermé, et ce qui n'est pas enregistré perdu, après ce temps sans action de l'agent.", "A conversation's desktop is closed, and unsaved work lost, after this long without an action of the agent."], { kind: "int", unit: "s" }),
  "computer.share.enabled": e(["Partage de son propre ordinateur", "Sharing one's own computer"], ["Chacun peut prêter son écran à ses conversations, en lançant « neo computer share » sur son ordinateur.", "People can lend their screen to their conversations by running “neo computer share” on their computer."]),
  "web.policy.allow": e(["Sites autorisés", "Allowed sites"], ["Si la liste n'est pas vide, seuls ces domaines (sous-domaines compris) sont permis ; une adresse IP est alors refusée. Les sites interdits l'emportent.", "When not empty, only these domains (subdomains included) are allowed; a literal IP is then refused. Blocked sites win."], { kind: "list", ph: ["exemple.com", "example.com"] }),
  "web.policy.deny": e(["Sites interdits", "Blocked sites"], ["Domaines refusés, sous-domaines compris. Noms de domaine seulement (ni IP, ni schéma, ni chemin).", "Refused domains, subdomains included. Domain names only (no IP, scheme or path)."], { kind: "list", ph: ["exemple.com", "example.com"] }),
  "web.search.provider": e(["Moteur de recherche", "Search engine"], ["Le moteur interrogé en premier. Les autres moteurs à essayer se règlent dans « Moteurs de secours ».", "The engine queried first. Others to try are set in “Fallback engines”."], { kind: "enum", options: en(["tavily", ["Tavily", "Tavily"]], ["brave", ["Brave", "Brave"]], ["exa", ["Exa", "Exa"]], ["searxng", ["SearXNG (auto-hébergé)", "SearXNG (self-hosted)"]], ["duckduckgo", ["DuckDuckGo (sans clé)", "DuckDuckGo (no key)"]]) }),
  "web.search.api_key_env": e(["Variable de la clé de recherche", "Search key variable"], ["Nom de la variable de .env qui contient la clé du moteur.", "Name of the .env variable holding the engine's key."]),
  "web.search.fallbacks": e(["Moteurs de secours", "Fallback engines"], ["Moteurs essayés dans l'ordre quand le premier échoue.", "Engines tried in order when the first one fails."], { kind: "multi", options: en(["tavily", ["Tavily", "Tavily"]], ["brave", ["Brave", "Brave"]], ["exa", ["Exa", "Exa"]], ["searxng", ["SearXNG", "SearXNG"]], ["duckduckgo", ["DuckDuckGo", "DuckDuckGo"]]) }),
  "web.search.key_env": e(["Variables de clé par moteur", "Key variable per engine"], ["Nom de la variable de .env de chaque moteur, quand il diffère de la valeur par défaut. Objet JSON : {\"brave\": \"BRAVE_KEY\"}.", "Name of each engine's .env variable when it differs from the default. JSON object: {\"brave\": \"BRAVE_KEY\"}."], { kind: "json" }),
  "web.search.searxng.url": e(["Adresse de SearXNG", "SearXNG address"], undefined, { ph: ["https://searx.exemple.com", "https://searx.example.com"] }),
  "web.search.searxng.allow_private": e(["SearXNG sur le réseau privé", "SearXNG on the private network"], ["Autorise une adresse privée (192.168.x.x, localhost) pour SearXNG.", "Allows a private address (192.168.x.x, localhost) for SearXNG."]),
  "web.x_search.api_key_env": e(["Variable de la clé de recherche X", "X search key variable"], undefined),
  "web.x_search.model": e(["Modèle de recherche X", "X search model"], undefined),
  "web.x_search.timeout_s": e(["Délai de la recherche X", "X search timeout"], undefined, { kind: "int", unit: "s" }),
  "model_ranking.api_key_env": e(["Clé d'Artificial Analysis", "Artificial Analysis key"], ["Nom du secret qui contient la clé d'API gratuite d'Artificial Analysis, pour classer les modèles par capacité. Vide : table intégrée.", "Secret variable holding the free Artificial Analysis API key, used to rank models by capability. Empty: built-in table."]),
  "model_ranking.refresh_hours": e(["Relecture du classement", "Ranking refresh"], ["Heures entre deux lectures d'Artificial Analysis (le palier gratuit permet 100 requêtes par jour).", "Hours between two Artificial Analysis reads (the free tier allows 100 requests a day)."], { kind: "int", unit: "h", min: 1, max: 168 }),
  "media.image.size": e(["Taille des images générées", "Generated image size"], ["Largeur × hauteur, chacune entre 256 et 2048 (par exemple 1024x1024).", "Width × height, each between 256 and 2048 (for example 1024x1024)."]),
  "media.image.response_format": e(["Format de réponse des images", "Image response format"], ["« Dans la réponse » convient à dall-e et à la plupart des serveurs compatibles ; « Par défaut » n'envoie aucun format (gpt-image).", "“In the reply” suits dall-e and most compatible servers; “Default” sends no format (gpt-image)."], { kind: "enum", options: en(["b64_json", ["Dans la réponse (b64_json)", "In the reply (b64_json)"]], ["default", ["Par défaut", "Default"]]) }),
  "media.image.edit_api": e(["Protocole de la retouche IA", "AI retouch protocol"], ["Retouche d'image du Studio avec le modèle de l'usage « image ». « Automatique » : /images/edits pour les modèles d'OpenAI (gpt-image, dall-e), /chat/completions avec sortie image pour les autres (OpenRouter, Nano Banana).", "Studio image retouch with the “image” usage model. “Automatic”: /images/edits for OpenAI models (gpt-image, dall-e), /chat/completions with image output for the others (OpenRouter, Nano Banana)."], { kind: "enum", options: en(["auto", ["Automatique", "Automatic"]], ["images", ["/images/edits (OpenAI)", "/images/edits (OpenAI)"]], ["chat", ["/chat/completions (OpenRouter, Gemini)", "/chat/completions (OpenRouter, Gemini)"]]) }),
  "media.image.max_per_session": e(["Images par session", "Images per session"], undefined, { kind: "int", min: 1, max: 50 }),
  "media.image.max_per_hour": e(["Images par heure (serveur)", "Images per hour (server)"], undefined, { kind: "int", min: 1, max: 500 }),
  "media.image.max_bytes": e(["Taille maximale d'une image", "Maximum image size"], undefined, { kind: "int", unit: "o" }),
  "media.image.timeout_s": e(["Délai de génération d'une image", "Image generation timeout"], undefined, { kind: "int", unit: "s" }),
  "media.video.size": e(["Taille des vidéos générées", "Generated video size"], ["Largeur × hauteur, chacune entre 256 et 4096 (par exemple 1280x720).", "Width × height, each between 256 and 4096 (for example 1280x720)."]),
  "media.video.seconds": e(["Durée des vidéos", "Video duration"], undefined, { kind: "int", min: 1, max: 60, unit: "s" }),
  "media.video.max_per_session": e(["Vidéos par session", "Videos per session"], undefined, { kind: "int", min: 1, max: 20 }),
  "media.video.max_per_hour": e(["Vidéos par heure (serveur)", "Videos per hour (server)"], undefined, { kind: "int", min: 1, max: 100 }),
  "media.video.max_bytes": e(["Taille maximale d'une vidéo", "Maximum video size"], ["Au plus 10 Mio (limite d'écriture dans l'espace de travail).", "At most 10 MiB (workspace write limit)."], { kind: "int", unit: "o" }),
  "media.video.timeout_s": e(["Délai de génération d'une vidéo", "Video generation timeout"], ["Soumission, attente et téléchargement compris.", "Submission, waiting and download included."], { kind: "int", unit: "s" }),
  "media.video.poll_s": e(["Pause entre deux vérifications", "Pause between status checks"], undefined, { kind: "int", min: 1, max: 30, unit: "s" }),
  "media.studio.max_mb": e(["Taille maximale d'un média du Studio", "Maximum Studio media size"], ["Image retouchée ou extrait vidéo enregistré depuis le Studio (en Mo, 1 à 1024).", "Edited image or video clip saved from the Studio (in MB, 1 to 1024)."], { kind: "int", min: 1, max: 1024, unit: "mo" }),
  "media.studio.services": e(["Services d'image du Studio", "Studio image services"], ["Services auto-hébergés (ex. rembg pour détourer, Real-ESRGAN pour agrandir) que l'éditeur d'image appelle : id, label, url, protocol (multipart | raw), field, timeout_s. Pas d'authentification : à placer sur localhost ou un réseau de confiance.", "Self-hosted services (e.g. rembg to cut out, Real-ESRGAN to upscale) the image editor calls: id, label, url, protocol (multipart | raw), field, timeout_s. No authentication: keep them on localhost or a trusted network."], { kind: "json" }),
  "media.vision.max_image_bytes": e(["Taille maximale d'une image à décrire", "Maximum image size to describe"], undefined, { kind: "int", unit: "o" }),
  "media.vision.timeout_s": e(["Délai d'analyse d'une image", "Image analysis timeout"], undefined, { kind: "int", unit: "s" }),

  // ------------------------------------------------------------------ mémoire et contexte
  "memory.memory_enabled": e(["Notes de l'agent (MEMORY.md)", "Agent notes (MEMORY.md)"], ["L'agent garde des notes d'une conversation à l'autre.", "The agent keeps notes from one conversation to the next."]),
  "memory.user_profile_enabled": e(["Profil utilisateur (USER.md)", "User profile (USER.md)"], ["L'agent garde ce qu'il sait de vous (préférences, contexte).", "The agent keeps what it knows about you (preferences, context)."]),
  "memory.memory_char_limit": e(["Taille des notes de l'agent", "Agent notes size"], ["Budget de caractères de MEMORY.md (environ 40 entrées de 200 caractères pour 8 000).", "Character budget of MEMORY.md (about 40 entries of 200 characters for 8,000)."], { kind: "int", unit: "car", min: 200, max: 32000 }),
  "memory.user_char_limit": e(["Taille du profil utilisateur", "User profile size"], ["Budget de caractères de USER.md.", "Character budget of USER.md."], { kind: "int", unit: "car", min: 100, max: 16000 }),
  "memory.write_approval": e(["Approuver chaque écriture", "Approve each write"], ["Demande une carte avant d'ajouter, modifier ou retirer une entrée de mémoire.", "Asks for a card before adding, changing or removing a memory entry."]),
  "memory.per_profile": e(["Une mémoire par agent", "One memory per agent"], ["Chaque agent a sa propre mémoire au lieu d'une mémoire partagée.", "Each agent has its own memory instead of a shared one."]),
  "memory.review_interval": e(["Mémorisation automatique", "Automatic memorization"], ["Tous les N tours, un second appel du modèle relit la conversation et note ce qui mérite de l'être. 0 : désactivé.", "Every N turns, a second model call rereads the conversation and notes what is worth keeping. 0: off."], { kind: "int", zero: ["Désactivée", "Off"] }),
  "memory.provider": e(["Mémoire externe", "External memory"], ["Magasin supplémentaire de mémoire : aucun (mémoire intégrée seule) ou un service HTTP.", "Additional memory store: none (built-in only) or an HTTP service."], { kind: "enum", options: en(["", ["Aucune", "None"]], ["http", ["Service HTTP", "HTTP service"]]) }),
  "memory.http.url": e(["Adresse du service de mémoire", "Memory service address"], undefined, { ph: ["https://…", "https://…"] }),
  "memory.http.api_key_env": e(["Variable de la clé du service", "Service key variable"], undefined),
  "memory.http.max_context_chars": e(["Contexte injecté au plus", "Injected context at most"], undefined, { kind: "int", unit: "car" }),
  "memory.http.max_results": e(["Résultats par recherche", "Results per search"], undefined, { kind: "int" }),
  "memory.http.sync_turns": e(["Envoyer chaque tour au service", "Send each turn to the service"], ["Transmet chaque tour terminé au service. Éteint : seul le rappel sort de l'hôte (le message de l'utilisateur sert de requête) et rien n'est conservé côté service.", "Sends each finished turn to the service. Off: only recall leaves the host (the user's message is the query) and nothing is kept service-side."]),
  "memory.http.timeout_s": e(["Délai du service de mémoire", "Memory service timeout"], undefined, { kind: "int", unit: "s" }),
  "memory.consolidation.enabled": e(["Revue périodique de la mémoire", "Periodic memory review"], ["Un modèle relit les notes et propose une version dédoublonnée, que vous validez.", "A model rereads the notes and proposes a deduplicated version for you to approve."]),
  "memory.consolidation.interval_days": e(["Jours entre deux revues", "Days between reviews"], undefined, { kind: "int", unit: "j", min: 1, max: 90 }),
  "memory.consolidation.min_entries": e(["Entrées minimales pour une revue", "Minimum entries for a review"], ["Un fichier de moins d'entrées n'est pas relu.", "A file with fewer entries is not reviewed."], { kind: "int", min: 3, max: 200 }),
  "compression.enabled": e(["Compression automatique", "Automatic compression"], ["Résume le début d'une longue conversation pour qu'elle tienne dans le contexte du modèle.", "Summarises the start of a long conversation so it fits the model's context."]),
  "compression.threshold": e(["Seuil de déclenchement", "Trigger threshold"], ["Part du contexte du modèle (entre 0 et 1) à partir de laquelle on compresse : 0,5 = la moitié.", "Share of the model's context (between 0 and 1) from which we compress: 0.5 = half."], { kind: "float", min: 0, max: 1 }),
  "compression.min_messages_between": e(["Messages entre deux compressions", "Messages between compressions"], ["Messages à ajouter après une compression avant la suivante : une borne de coût.", "Messages to add after a compression before the next: a cost bound."], { kind: "int", min: 2, max: 200 }),
  "compression.protect_last_turns": e(["Derniers tours conservés tels quels", "Latest turns kept as-is"], ["Nombre de derniers tours (messages de l'utilisateur) que la compression ne résume pas.", "Number of latest turns (user messages) that compression does not summarise."], { kind: "int", min: 1, max: 20 }),
  "compression.prune_tool_results": e(["Alléger les longues conversations", "Lighter long conversations"], ["Les vieux résultats d'outils ne sont plus renvoyés aux modèles à grande fenêtre. Vous les voyez toujours.", "Old tool results are no longer sent again to large-window models. You still see them."]),
  "compression.resume_idle_minutes": e(["Résumer à la reprise après une pause", "Summarise when resuming after a pause"], ["Après cette durée d'inactivité, le cache de prompt du fournisseur a expiré : un long historique est résumé avant le tour plutôt que renvoyé en entier au prix fort. 0 : jamais.", "After this idle time the provider's prompt cache has expired: a long history is summarised before the turn rather than resent in full at full price. 0: never."], { kind: "int", unit: "min", zero: ["Jamais", "Never"] }),

  // ------------------------------------------------------------------ skills
  "skills.enabled": e(["Activer les skills", "Enable skills"], ["Offre à l'agent le système de skills.", "Offers the agent the skills system."]),
  "skills.disabled": e(["Skills désactivés par défaut", "Skills disabled by default"], ["Noms de skills éteints d'office ; l'onglet Skills prime.", "Names of skills off by default; the Skills tab takes priority."], { kind: "list", ph: ["nom du skill", "skill name"] }),
  "skills.locked": e(["Skills verrouillés", "Locked skills"], ["Skills que l'agent ne peut pas modifier : ils restent lisibles et chargés.", "Skills the agent cannot change: they stay readable and loaded."], { kind: "list", ph: ["nom du skill", "skill name"] }),
  "skills.template_vars": e(["Variables dans les skills", "Variables in skills"], ["Remplace ${NEO_SKILL_DIR} et ${NEO_SESSION_ID} quand un skill est chargé par une commande slash.", "Replaces ${NEO_SKILL_DIR} and ${NEO_SESSION_ID} when a skill is loaded by a slash command."]),
  "skills.index_max_bytes": e(["Taille de l'index dans le prompt", "Index size in the prompt"], ["Budget de l'index des skills dans le prompt système.", "Budget of the skills index in the system prompt."], { kind: "int", unit: "o", min: 1024, max: 32768 }),
  "skills.index_desc_limit": e(["Longueur d'une description dans l'index", "Description length in the index"], undefined, { kind: "int", unit: "car" }),
  "skills.creation_nudge_interval": e(["Relecture pour créer des skills", "Review to create skills"], ["Tous les N tours d'outils, un second appel du modèle relit la conversation et décide s'il faut créer ou affiner un skill. 0 : jamais.", "Every N tool rounds, a second model call rereads the conversation and decides whether to create or refine a skill. 0: never."], { kind: "int", min: 0, max: 200, zero: ["Jamais", "Never"] }),
  "skills.agent_create": e(["L'agent peut créer des skills", "The agent can create skills"], undefined),
  "skills.agent_create_approval": e(["Approuver la création de skills", "Approve skill creation"], ["Demande une carte quand l'agent veut créer un skill.", "Asks for a card when the agent wants to create a skill."]),
  "skills.agent_created_enabled": e(["Skills créés par l'agent actifs d'emblée", "Agent-created skills active at once"], ["Un skill créé par l'agent est actif tout de suite pour tous les agents. Sinon il est créé désactivé et une personne l'active.", "A skill created by the agent is active right away for all agents. Otherwise it is created disabled and a person turns it on."]),
  "skills.agent_created_scope": e(["Portée des skills créés par l'agent", "Scope of agent-created skills"], undefined, { kind: "enum", options: en(["all", ["Tous les agents", "All agents"]], ["profile", ["L'agent qui l'a créé", "The creating agent"]]) }),
  "skills.model_review": e(["Relecture d'un skill par un modèle", "Model review of a skill"], ["Avant qu'un skill écrit par l'agent serve, un modèle sans outil le relit et peut le retenir pour vous. Un appel par version.", "Before a skill the agent wrote is used, a model with no tool reads it and can hold it for you. One call per version."]),
  "skills.require_evaluation": e(["Exiger une évaluation avant d'activer", "Require an evaluation before activation"], ["Un skill créé ou modifié par l'agent n'est actif qu'après la réussite de ses cas d'essai (skill-evals/<nom>.yaml).", "A skill the agent writes or changes is active only once its test cases pass (skill-evals/<name>.yaml)."]),
  "skills.agent_manage": e(["L'agent peut modifier les skills", "The agent can edit skills"], ["Modifier, corriger ou supprimer un skill existant.", "Edit, patch or delete an existing skill."]),
  "skills.bundled.enabled": e(["Skills intégrés", "Bundled skills"], ["Installe les skills livrés avec le serveur.", "Installs the skills shipped with the server."]),
  "skills.bundled.dir": e(["Dossier des skills intégrés", "Bundled skills folder"], undefined),
  "skills.hub.enabled": e(["Hub de skills", "Skills hub"], ["Permet de parcourir les sources de skills.", "Lets you browse skill sources."]),
  "skills.hub.install_enabled": e(["Installation depuis le hub", "Install from the hub"], ["Permet d'installer un skill depuis une source.", "Lets you install a skill from a source."]),
  "skills.hub.sources": e(["Sources du hub", "Hub sources"], ["Dépôts de skills consultables. Liste JSON.", "Skill repositories to browse. JSON list."], { kind: "json" }),
  "skills.hub.max_file_bytes": e(["Taille maximale d'un fichier", "Maximum file size"], undefined, { kind: "int", unit: "o" }),
  "skills.hub.max_files": e(["Fichiers au plus par skill", "Maximum files per skill"], undefined, { kind: "int" }),
  "skills.hub.max_index_bytes": e(["Taille maximale de l'index d'une source", "Maximum source index size"], undefined, { kind: "int", unit: "o" }),
  "skills.hub.max_total_bytes": e(["Taille maximale d'un skill", "Maximum skill size"], undefined, { kind: "int", unit: "o" }),
  "skills.hub.timeout_s": e(["Délai de téléchargement", "Download timeout"], undefined, { kind: "int", unit: "s" }),
  "skills.curator.enabled": e(["Curateur de skills", "Skills curator"], ["Revoit périodiquement les skills et propose d'archiver, de fusionner ou d'améliorer.", "Periodically reviews skills and proposes archiving, merging or improving them."]),
  "skills.curator.interval_days": e(["Jours entre deux revues", "Days between reviews"], undefined, { kind: "int", unit: "j" }),
  "skills.curator.archive_unused_days": e(["Proposer d'archiver un skill inutilisé depuis", "Propose archiving a skill unused for"], undefined, { kind: "int", unit: "j" }),
  "skills.curator.min_failures": e(["Échecs avant une revue anticipée", "Failures before an early review"], ["Une revue peut partir plus tôt quand ce nombre d'échecs de skills s'est accumulé (jamais avant 1 jour).", "A review can start early once this many skill failures have piled up (never before 1 day)."], { kind: "int" }),
  "skills.curator.max_proposals": e(["Propositions par revue", "Proposals per review"], undefined, { kind: "int" }),
  "skills.curator.max_skills_reviewed": e(["Skills relus par revue", "Skills reviewed per run"], undefined, { kind: "int" }),
  "skills.curator.proposal_ttl_days": e(["Durée de validité d'une proposition", "Proposal lifetime"], undefined, { kind: "int", unit: "j" }),
  "skills.curator.max_input_bytes": e(["Texte envoyé au modèle par revue", "Text sent to the model per review"], undefined, { kind: "int", unit: "o" }),
  "skills.curator.max_output_tokens": e(["Jetons de réponse par revue", "Output tokens per review"], undefined, { kind: "int" }),

  // ------------------------------------------------------------------ MCP
  "mcp.enabled": e(["Activer MCP", "Enable MCP"], ["Active les serveurs MCP. Les serveurs lancés en local demandent le démon MCP (neo-mcp.service).", "Enables MCP servers. Locally launched servers need the MCP daemon (neo-mcp.service)."]),
  "mcp.socket": e(["Socket du démon MCP", "MCP daemon socket"], undefined),
  "mcp.max_live": e(["Serveurs locaux simultanés", "Concurrent local servers"], undefined, { kind: "int", min: 1, max: 2 }),
  "mcp.idle_timeout_s": e(["Arrêt d'un serveur inactif", "Stop an idle server"], undefined, { kind: "int", unit: "s", min: 60, max: 3600 }),
  "mcp.acquire_timeout_s": e(["Attente d'un serveur", "Wait for a server"], undefined, { kind: "int", unit: "s", min: 5, max: 60 }),
  "mcp.init_timeout_s": e(["Délai de démarrage d'un serveur", "Server start timeout"], undefined, { kind: "int", unit: "s", min: 5, max: 120 }),
  "mcp.call_timeout_s": e(["Délai d'un appel d'outil", "Tool call timeout"], undefined, { kind: "int", unit: "s", min: 5, max: 600 }),
  "mcp.memory_max_mb": e(["Mémoire maximale par serveur", "Maximum memory per server"], undefined, { kind: "int", unit: "mo", min: 64, max: 256 }),
  "mcp.npm_packages": e(["Paquets npm autorisés (npx)", "Allowed npm packages (npx)"], ["Les paquets npm que Neo peut lancer par « npx -y paquet@x.y.z » sans autoriser tous les lanceurs. Se remplit depuis « Ajouter un serveur npm » (Réglages › MCP).", "The npm packages Neo may start with “npx -y package@x.y.z” without allowing every launcher. Filled from “Add an npm server” (Settings › MCP)."]),
  "mcp.allow_launchers": e(["Autoriser npx, uvx…", "Allow npx, uvx…"], ["Permet de lancer un serveur par un lanceur de paquets (hygiène, pas une frontière de sécurité).", "Allows starting a server through a package launcher (hygiene, not a security boundary)."]),
  "mcp.require_isolation": e(["Exiger une isolation complète", "Require full isolation"], ["Ne lance un serveur local que si le noyau le sépare entièrement des autres : fichiers, secrets, signaux (Linux 6.12 ou plus). Sinon il est lancé avec ce que le noyau permet, et ses droits effectifs le disent.", "Starts a local server only when the kernel keeps it fully apart from the others: files, secrets, signals (Linux 6.12 or later). Otherwise it starts with what the kernel allows, and its effective grants say so."]),
  "mcp.max_schema_bytes_per_session": e(["Budget des schémas d'outils", "Tool schema budget"], ["Taille cumulée des descriptions d'outils MCP proposées à une session.", "Combined size of the MCP tool descriptions given to a session."], { kind: "int", unit: "o", min: 4096, max: 65536 }),
  "mcp.max_consecutive_failures": e(["Échecs avant de désactiver un serveur", "Failures before disabling a server"], ["Un serveur reste désactivé jusqu'à ce que quelqu'un intervienne.", "A server stays disabled until someone steps in."], { kind: "int", min: 2, max: 20 }),
  "mcp.restart_backoff_s": e(["Attente avant un premier redémarrage", "Wait before first restart"], undefined, { kind: "int", unit: "s" }),
  "mcp.restart_backoff_max_s": e(["Attente maximale entre redémarrages", "Maximum wait between restarts"], undefined, { kind: "int", unit: "s" }),
  "mcp.ping_interval_s": e(["Intervalle de vérification", "Health-check interval"], ["Fréquence du ping des serveurs vivants : 0 (aucun) ou entre 10 et 600.", "How often live servers are pinged: 0 (none) or between 10 and 600."], { kind: "int", unit: "s", zero: ["Aucune", "None"] }),
  "mcp.ping_timeout_s": e(["Délai d'une vérification", "Health-check timeout"], undefined, { kind: "int", unit: "s" }),
  "mcp.pin_tools": e(["Figer les outils approuvés", "Pin approved tools"], ["Un outil dont la description ou le schéma change après son approbation n'est plus proposé aux nouvelles sessions tant qu'il n'est pas approuvé de nouveau.", "A tool whose description or schema changes after approval is no longer offered to new sessions until approved again."]),
  "mcp.osv_check": e(["Vérifier les vulnérabilités (OSV)", "Check for vulnerabilities (OSV)"], ["Interroge la base OSV avant de lancer un serveur depuis un paquet.", "Queries the OSV database before launching a server from a package."]),
  "mcp.osv_on_error": e(["Si OSV est injoignable", "If OSV is unreachable"], undefined, { kind: "enum", options: en(["deny", ["Refuser le serveur", "Refuse the server"]], ["allow", ["Le laisser démarrer", "Let it start"]]) }),
  "mcp.sampling_max_per_call": e(["Générations par appel", "Completions per call"], ["Combien de fois un serveur peut demander une génération au modèle pendant un appel d'outil.", "How many times a server may ask the model for a completion during one tool call."], { kind: "int" }),
  "mcp.sampling_max_per_hour": e(["Générations par heure", "Completions per hour"], undefined, { kind: "int" }),
  "mcp.sampling_max_tokens": e(["Jetons par génération", "Tokens per completion"], undefined, { kind: "int" }),
  "mcp.agent_tools": e(["Outils MCP par agent", "MCP tools per agent"], ["Réglé depuis Réglages → Agents. Objet JSON.", "Set from Settings → Agents. JSON object."], { kind: "json" }),
  "mcp.oauth.allowed_hosts": e(["Hôtes OAuth autorisés", "Allowed OAuth hosts"], ["Hôtes vers lesquels la connexion OAuth d'un serveur MCP peut rediriger.", "Hosts an MCP server's OAuth sign-in may redirect to."], { kind: "list", ph: ["exemple.com", "example.com"] }),
  "mcp.oauth.redirect_base": e(["Adresse de retour OAuth", "OAuth return address"], ["Adresse publique du serveur, où l'identité OAuth revient.", "Public address of the server, where the OAuth sign-in returns."], { ph: ["https://…", "https://…"] }),

  // ------------------------------------------------------------------ plugins
  "plugins.app_activation": e(["Activation depuis l'application", "Activation from the app"], ["Permet d'activer ou désactiver un plugin depuis Réglages → Plugins.", "Allows turning a plugin on or off from Settings → Plugins."]),
  "plugins.enabled": e(["Plugins activés", "Enabled plugins"], undefined, { kind: "list", ph: ["nom du plugin", "plugin name"] }),
  "plugins.disabled": e(["Plugins désactivés", "Disabled plugins"], undefined, { kind: "list", ph: ["nom du plugin", "plugin name"] }),
  "plugins.entries": e(["Réglages par plugin", "Per-plugin settings"], ["Objet JSON, un bloc par plugin.", "JSON object, one block per plugin."], { kind: "json" }),
  "plugins.clone_timeout_seconds": e(["Délai de téléchargement", "Download timeout"], undefined, { kind: "int", unit: "s" }),
  "plugins.install.enabled": e(["Installation de plugins", "Plugin installation"], ["Permet d'installer un plugin depuis une source.", "Lets you install a plugin from a source."]),
  "plugins.install.sources": e(["Sources d'installation", "Install sources"], ["Dépôts de plugins installables. Liste JSON.", "Installable plugin repositories. JSON list."], { kind: "json" }),
  "plugins.install.max_file_bytes": e(["Taille maximale d'un fichier", "Maximum file size"], undefined, { kind: "int", unit: "o" }),
  "plugins.install.max_files": e(["Fichiers au plus par plugin", "Maximum files per plugin"], undefined, { kind: "int" }),
  "plugins.install.max_index_bytes": e(["Taille maximale de l'index", "Maximum index size"], undefined, { kind: "int", unit: "o" }),
  "plugins.install.max_total_bytes": e(["Taille maximale d'un plugin", "Maximum plugin size"], undefined, { kind: "int", unit: "o" }),
  "plugins.install.timeout_s": e(["Délai d'installation", "Install timeout"], undefined, { kind: "int", unit: "s" }),

  // ------------------------------------------------------------------ automatisation
  "cron.enabled": e(["Tâches planifiées", "Scheduled jobs"], ["Active le planificateur de tâches récurrentes.", "Turns on the recurring-job scheduler."]),
  "cron.approval_timeout_s": e(["Attente d'une approbation", "Wait for an approval"], ["Durée pendant laquelle une tâche attend une réponse avant d'être refusée.", "How long a job waits for an answer before being refused."], { kind: "int", unit: "s" }),
  "cron.retention_days": e(["Conservation des exécutions", "Run retention"], ["Les exécutions terminées plus anciennes sont supprimées.", "Finished runs older than this are deleted."], { kind: "int", unit: "j" }),
  "cron.agent.enabled": e(["L'agent peut planifier des tâches", "The agent can schedule jobs"], undefined),
  "cron.agent.max_jobs": e(["Tâches au plus par agent", "Maximum jobs per agent"], undefined, { kind: "int" }),
  "cron.agent.max_prompt_chars": e(["Taille maximale d'une consigne", "Maximum prompt size"], undefined, { kind: "int", unit: "car" }),
  "cron.agent.min_interval_minutes": e(["Intervalle minimal", "Minimum interval"], ["Plus petite période qu'un agent peut donner à une tâche.", "Shortest period an agent can give a job."], { kind: "int", unit: "min" }),
  "cron.agent.scripts": e(["Scripts dans les tâches", "Scripts in jobs"], ["Une tâche peut désigner un script déposé par une personne dans le dossier cron-scripts. L'agent ne peut pas écrire ce dossier.", "A job can name a script a person put in the cron-scripts folder. The agent cannot write to that folder."]),
  "cron.agent.script_timeout_s": e(["Délai d'un script", "Script timeout"], undefined, { kind: "int", unit: "s" }),
  "cron.agent.script_max_output": e(["Sortie maximale d'un script", "Maximum script output"], undefined, { kind: "int", unit: "o" }),
  "cron.hooks.enabled": e(["Webhooks entrants", "Inbound webhooks"], ["Une tâche peut avoir une adresse signée qui la déclenche. Désactivé, toutes les adresses répondent 404.", "A job can have a signed address that starts it. When off, every address answers 404."]),
  "cron.hooks.max_per_minute": e(["Appels par minute", "Calls per minute"], ["Au-delà, une adresse répond 429.", "Beyond it, an address answers 429."], { kind: "int", min: 1, max: 600 }),
  "cron.hooks.public_url": e(["Adresse publique des webhooks", "Public webhook address"], ["Adresse par laquelle les services externes joignent neo. Vide : celle de cette page.", "Address external services reach neo at. Empty: the one of this page."], { ph: ["https://hooks.exemple.fr", "https://hooks.example.com"] }),
  "api.enabled": e(["API compatible OpenAI", "OpenAI-compatible API"], ["D'autres programmes appellent les agents sur /v1, avec une clé créée dans Réglages › Intégrations. Désactivée, toutes les adresses répondent 404.", "Other programs call the agents at /v1, with a key made in Settings › Integrations. When off, every address answers 404."]),
  "api.max_per_minute": e(["Appels par minute", "Calls per minute"], ["Par clé. Au-delà, l'API répond 429.", "Per key. Beyond it, the API answers 429."], { kind: "int", min: 1, max: 6000 }),
  "api.max_concurrent": e(["Appels simultanés", "Calls at the same time"], ["Par clé.", "Per key."], { kind: "int", min: 1, max: 64 }),
  "api.approval_timeout_s": e(["Attente d'un accord", "Wait for an approval"], ["Pour les clés qui attendent : passé ce délai, l'action est refusée.", "For the keys that wait: past it, the action is refused."], { kind: "int", unit: "s", min: 10, max: 3600 }),
  "semantic.enabled": e(["Recherche par le sens", "Search by meaning"], ["En plus des mots, la recherche dans les documents trouve ce qui veut dire la même chose. Demande un modèle d'embeddings. Éteinte : aucun index, aucun appel. Au redémarrage.", "Besides the words, the search in documents finds what means the same. Needs an embedding model. Off: no index, no call. At restart."]),
  "semantic.provider": e(["Fournisseur du modèle", "Provider of the model"], ["Le nom d'un fournisseur déclaré dans « providers », compatible OpenAI (Ollama, LM Studio, vLLM, un service en ligne…).", "The name of a provider declared in “providers”, OpenAI-compatible (Ollama, LM Studio, vLLM, an online service…)."]),
  "semantic.model": e(["Modèle d'embeddings", "Embedding model"], ["Le nom que lui donne le fournisseur. En changer refait l'index en arrière-plan.", "As the provider names it. Changing it makes the index again in the background."], { ph: ["bge-m3", "bge-m3"] }),
  "semantic.send_to": e(["Machine autorisée à recevoir le texte", "Machine allowed to receive the text"], ["Avec un modèle qui n'est pas sur cette machine, TOUT le texte des documents cherchés lui est envoyé. Recopiez son nom d'hôte pour l'accepter ; tant qu'il n'y est pas, rien ne part.", "With a model that is not on this machine, ALL the text of the documents searched is sent to it. Write its host name again to accept; until it is here, nothing leaves."], { ph: ["api.exemple.fr", "api.example.com"] }),
  "semantic.local_only": e(["Modèles de cette machine seulement", "Models on this machine only"], ["Refuse tout modèle d'une autre machine, même recopiée ci-dessus. Sans modèle local qui réponde, la recherche se fait par les mots.", "Refuses any model on another machine, even one written above. Without a local model that answers, the search goes by words."]),
  "semantic.exclude": e(["Fichiers et dossiers exclus", "Files and folders left out"], ["Jamais indexés ni envoyés : « *.csv », « rh/ », « @juridique/contrats »… À toute profondeur, sans tenir compte des majuscules ni des accents. Les mots les trouvent encore.", "Never indexed nor sent: “*.csv”, “hr/”, “@legal/contracts”… At any depth, whatever the capitals and accents. Words still find them."], { kind: "list", ph: ["*.csv ou dossier/", "*.csv or folder/"] }),
  "semantic.exclude_workspaces": e(["Espaces de travail exclus", "Workspaces left out"], ["Noms d'agents et d'espaces partagés : rien de ce qui y est cherché n'est indexé ni envoyé.", "Names of agents and shared workspaces: nothing searched there is indexed or sent."], { kind: "list", ph: ["nom d'un agent ou d'un espace", "name of an agent or a workspace"] }),
  "semantic.exclude_marked": e(["Documents exclus par une mention", "Documents left out by a mention"], ["Un document dont le texte porte l'une de ces mentions n'est ni indexé ni envoyé. La changer fait relire les documents, sans rien renvoyer.", "A document whose text bears one of these mentions is neither indexed nor sent. Changing them has the documents read again, without sending anything again."], { kind: "list", ph: ["Confidentiel", "Confidential"] }),
  "semantic.query_prefix": e(["Texte ajouté devant une question", "Text put before a question"], ["Certains modèles le demandent (« query: » pour e5).", "Some models want it (“query: ” for e5)."]),
  "semantic.document_prefix": e(["Texte ajouté devant un passage", "Text put before a passage"], ["Certains modèles le demandent (« passage: » pour e5).", "Some models want it (“passage: ” for e5)."]),
  "semantic.max_tokens_per_day": e(["Jetons par jour", "Tokens per day"], ["L'index s'arrête à ce total et reprend le lendemain. 0 : sans limite.", "The index stops at this total and goes on the next day. 0: no limit."], { kind: "int", min: 0 }),
  "semantic.usd_per_million": e(["Prix du modèle (dollars par million de jetons)", "Price of the model (dollars per million tokens)"], ["Pour les dépenses et les budgets. 0 : gratuit ou inconnu.", "For the spending and the budgets. 0: free or unknown."], { kind: "float", min: 0, max: 1000 }),
  "semantic.timeout_ms": e(["Attente du modèle (millisecondes)", "Wait for the model (milliseconds)"], ["Passé ce délai, la recherche répond par les mots seuls.", "Past it, the search answers by words alone."], { kind: "int", min: 200, max: 20000 }),
  "chat.public_url": e(["Adresse de neo", "Address of neo"], ["Adresse à laquelle on ouvre neo, mise dans les messages de Slack et Teams. Vide : aucun lien.", "Address neo is opened at, put in the messages of Slack and Teams. Empty: no link."], { ph: ["https://neo.exemple.fr", "https://neo.example.com"] }),
  "chat.language": e(["Langue des messages de neo", "Language of neo's messages"], ["Pour ce que neo écrit lui-même dans Slack et Teams (cartes, refus). L'agent, lui, suit la langue de la question.", "For what neo itself writes in Slack and Teams (cards, refusals). The agent follows the language of the question."], { kind: "enum", options: en(["en", ["Anglais", "English"]], ["fr", ["Français", "French"]]) }),
  "chat.max_per_minute": e(["Messages par minute", "Messages per minute"], ["Par personne, depuis Slack et Teams.", "Per person, from Slack and Teams."], { kind: "int", min: 1, max: 600 }),
  "chat.approval_timeout_s": e(["Attente d'un accord dans un fil", "Wait for an approval in a thread"], ["Passé ce délai, l'action est refusée.", "Past it, the action is refused."], { kind: "int", unit: "s", min: 30, max: 86400 }),
  "chat.slack.enabled": e(["Slack", "Slack"], ["Les personnes parlent aux agents depuis Slack. neo ouvre la connexion : rien à rendre joignable depuis Internet. Au redémarrage.", "People talk to the agents from Slack. neo opens the connection: nothing has to be reachable from the Internet. At restart."]),
  "chat.slack.app_token_env": e(["Slack : jeton de l'application", "Slack: app-level token"], ["Nom de la variable, ou du secret du coffre, qui contient le jeton xapp-…", "Name of the variable, or of the secret of the vault, that holds the xapp-… token."]),
  "chat.slack.bot_token_env": e(["Slack : jeton du bot", "Slack: bot token"], ["Nom de la variable, ou du secret du coffre, qui contient le jeton xoxb-…", "Name of the variable, or of the secret of the vault, that holds the xoxb-… token."]),
  "chat.slack.agent": e(["Slack : agent des messages directs", "Slack: agent of the direct messages"], ["L'agent qui répond en message direct.", "The agent that answers in direct messages."]),
  "chat.slack.channels": e(["Slack : canaux ouverts", "Slack: open channels"], ["Un canal est lu par tous ses membres : il reste fermé tant qu'il n'est pas dans cette liste, avec l'agent qui y répond.", "A channel is read by all its members: it stays closed until it is in this list, with the agent that answers there."], { kind: "json" }),
  "chat.teams.enabled": e(["Microsoft Teams", "Microsoft Teams"], ["Les personnes parlent aux agents depuis Teams. Microsoft doit joindre /api/chat/teams en https. Au redémarrage.", "People talk to the agents from Teams. Microsoft must reach /api/chat/teams over https. At restart."]),
  "chat.teams.app_id": e(["Teams : identifiant d'application", "Teams: application id"], ["Celui de l'application (client) du bot, dans Microsoft Entra.", "That of the application (client) of the bot, in Microsoft Entra."]),
  "chat.teams.tenant_id": e(["Teams : identifiant de l'annuaire", "Teams: directory id"], ["Le tenant de l'entreprise. Les messages d'un autre sont refusés.", "The tenant of the company. Messages of another one are refused."]),
  "chat.teams.secret_env": e(["Teams : secret de l'application", "Teams: application secret"], ["Nom de la variable, ou du secret du coffre, qui le contient.", "Name of the variable, or of the secret of the vault, that holds it."]),
  "chat.teams.agent": e(["Teams : agent des discussions personnelles", "Teams: agent of the personal chats"], ["L'agent qui répond dans une discussion avec une seule personne.", "The agent that answers in a chat with one person."]),
  "chat.teams.channels": e(["Teams : canaux ouverts", "Teams: open channels"], ["Un canal est lu par tous ses membres : il reste fermé tant qu'il n'est pas dans cette liste, avec l'agent qui y répond.", "A channel is read by all its members: it stays closed until it is in this list, with the agent that answers there."], { kind: "json" }),
  "kanban.dispatch": e(["Lancer les tâches du tableau", "Dispatch board tasks"], ["La boucle prend les tâches prêtes et assignées et lance un worker (un tour d'agent en arrière-plan).", "The loop picks up ready, assigned tasks and starts a worker (a background agent turn)."]),
  "kanban.max_concurrent": e(["Workers simultanés", "Concurrent workers"], ["Tous tableaux confondus.", "Across all boards."], { kind: "int", min: 1, max: 16 }),
  "kanban.max_failures": e(["Échecs avant blocage", "Failures before blocking"], ["Échecs consécutifs d'une tâche avant qu'elle passe à « bloquée ».", "Consecutive failures of a task before it becomes “blocked”."], { kind: "int", min: 1, max: 20 }),
  "kanban.max_runtime_s": e(["Durée maximale d'une tâche", "Maximum task duration"], undefined, { kind: "int", unit: "s" }),
  "kanban.retry_delay_s": e(["Attente avant un nouvel essai", "Wait before retrying"], undefined, { kind: "int", unit: "s" }),
  "kanban.tick_s": e(["Intervalle du planificateur", "Scheduler interval"], undefined, { kind: "int", unit: "s" }),
  "kanban.heartbeat_s": e(["Intervalle de signe de vie", "Heartbeat interval"], undefined, { kind: "int", unit: "s" }),
  "kanban.stale_heartbeat_s": e(["Silence avant d'alerter sur un worker", "Silence before flagging a worker"], ["Un worker sans signe de vie depuis ce délai est signalé par les diagnostics.", "A worker silent for this long is flagged by diagnostics."], { kind: "int", unit: "s", min: 30, max: 86400 }),
  "kanban.auto_decompose_per_tick": e(["Tâches décomposées par cycle", "Tasks broken down per cycle"], ["Tâches « à trier » décomposées par tour de boucle quand la décomposition automatique est active.", "“Triage” tasks broken down per loop turn when automatic breakdown is on."], { kind: "int", min: 1, max: 50 }),
  "kanban.approval_timeout_s": e(["Attente d'une approbation", "Wait for an approval"], undefined, { kind: "int", unit: "s" }),
  "kanban.attachment_max_bytes": e(["Taille maximale d'une pièce jointe", "Maximum attachment size"], undefined, { kind: "int", unit: "o" }),
  automations_per_hour: e(["Déclenchements d'automatisations par heure", "Automation runs per hour"], ["Toutes règles confondues. Un déclenchement refusé est écrit dans les notifications.", "All rules together. A run that is refused is written in the notification feed."], { kind: "int", ph: ["30", "30"] }),
  automations: e(["Règles sur événement", "Event rules"], ["Actions lancées sans modèle quand un événement survient. Se règle dans Réglages → Système → Automatisations ; liste JSON.", "Actions run without a model when an event occurs. Managed in Settings → System → Automations; JSON list."], { kind: "json" }),
  "webhooks.targets": e(["Destinations des webhooks", "Webhook targets"], ["Adresses qui reçoivent les événements du serveur. Liste JSON.", "Addresses that receive server events. JSON list."], { kind: "json" }),
  "webhooks.max_attempts": e(["Essais par envoi", "Attempts per delivery"], undefined, { kind: "int" }),
  "webhooks.max_body_bytes": e(["Taille maximale d'un envoi", "Maximum delivery size"], ["Taille du corps JSON.", "Size of the JSON body."], { kind: "int", unit: "o", min: 512, max: 16384 }),
  "webhooks.queue_size": e(["Livraisons en attente", "Pending deliveries"], ["Au-delà, la plus récente est abandonnée.", "Beyond it, the newest is dropped."], { kind: "int", min: 16, max: 1024 }),
  "webhooks.timeout_s": e(["Délai d'un envoi", "Delivery timeout"], undefined, { kind: "int", unit: "s" }),
  "rooms.enabled": e(["Salons multi-agents", "Multi-agent rooms"], undefined),
  "rooms.max_members": e(["Membres par salon", "Members per room"], undefined, { kind: "int" }),
  "rooms.max_member_messages": e(["Tours de membres par discussion", "Member turns per discussion"], ["Tours de membres d'une discussion, tous tours confondus. Un salon peut choisir sa propre longueur.", "Member turns of a discussion across all rounds. A room can choose its own length."], { kind: "int", min: 1, max: 100 }),
  "rooms.max_rounds": e(["Tours d'une discussion", "Rounds of a discussion"], ["Le message de l'utilisateur, puis les membres cités, tour après tour.", "The user's message, then the mentioned members, round after round."], { kind: "int", min: 1, max: 20 }),
  "rooms.max_concurrent_turns": e(["Tours de membres simultanés", "Concurrent member turns"], ["Sur tout le serveur ; les autres attendent.", "Across the whole server; the others wait."], { kind: "int", min: 1, max: 8 }),
  "rooms.max_pending_per_room": e(["Messages en attente par salon", "Pending messages per room"], ["En attente ou en cours ; au-delà, l'envoi est refusé.", "Waiting or running; beyond it sending is refused."], { kind: "int", min: 1, max: 100 }),
  "rooms.max_trigger_posts_per_hour": e(["Messages des déclencheurs par heure", "Trigger messages per hour"], ["Messages qu'une tâche planifiée ou le Kanban peuvent poster dans UN salon par heure ; au-delà ils sont abandonnés. Chaque message lance des tours de modèle.", "Messages a scheduled job or Kanban may post in ONE room per hour; beyond it they are dropped. Each message starts model turns."], { kind: "int", min: 1, max: 1000 }),
  "rooms.max_turns_per_day": e(["Tours de membres par jour", "Member turns per day"], ["Sur tout le serveur, par période de 24 h. Au-delà, le tour échoue en nommant la limite.", "Across the whole server per 24 h. Beyond it the turn fails and names the limit."], { kind: "int", zero: ["Sans limite", "No limit"] }),

  // ------------------------------------------------------------------ hooks
  "hooks.allow_modify": e(["Les hooks peuvent réécrire les appels", "Hooks may rewrite calls"], ["Un hook « avant outil » peut réécrire les arguments de l'appel. Sinon, une réécriture compte comme un refus.", "A “before tool” hook can rewrite the call's arguments. Otherwise a rewrite counts as a refusal."]),
  "hooks.on_timeout": e(["Si un hook dépasse son délai", "If a hook times out"], undefined, { kind: "enum", options: en(["deny", ["Refuser l'action", "Refuse the action"]], ["allow", ["Laisser passer", "Let it through"]]) }),
  "hooks.timeout_s": e(["Délai d'un hook", "Hook timeout"], undefined, { kind: "int", unit: "s" }),
  "hooks.session_start": e(["Au début d'une session", "On session start"], ["Commandes lancées quand une session démarre. Liste JSON.", "Commands run when a session starts. JSON list."], { kind: "json" }),
  "hooks.session_end": e(["À la fin d'une session", "On session end"], undefined, { kind: "json" }),
  "hooks.pre_llm_call": e(["Avant chaque appel au modèle", "Before each model call"], undefined, { kind: "json" }),
  "hooks.pre_tool_call": e(["Avant chaque outil", "Before each tool"], undefined, { kind: "json" }),
  "hooks.post_tool_call": e(["Après chaque outil", "After each tool"], undefined, { kind: "json" }),
  "hooks.post_compact": e(["Après une compression", "After a compression"], undefined, { kind: "json" }),
  "hooks.turn_end": e(["À la fin d'un tour", "On turn end"], undefined, { kind: "json" }),
  "hooks.plan_approved": e(["Quand un plan est approuvé", "When a plan is approved"], undefined, { kind: "json" }),
  "hooks.notification": e(["À chaque notification", "On each notification"], undefined, { kind: "json" }),

  // ------------------------------------------------------------------ organisation
  "deployment.mode": e(["Mode de déploiement", "Deployment mode"], ["« Personnel » : un utilisateur de confiance. « Entreprise » : rôles, isolation des sessions par login, plafonds par utilisateur, audit.", "“Personal”: one trusted user. “Enterprise”: roles, per-login session isolation, per-user limits, audit."], { kind: "enum", options: en(["personal", ["Personnel", "Personal"]], ["enterprise", ["Entreprise", "Enterprise"]]) }),
  "enterprise.admins": e(["Administrateurs", "Administrators"], ["Logins administrateurs (« *@domaine » accepté).", "Administrator logins (“*@domain” accepted)."], { kind: "list", ph: ["ajouter un login…", "add a login…"] }),
  "enterprise.default_role": e(["Rôle par défaut", "Default role"], ["Rôle d'un login qui n'appartient à aucun groupe reconnu.", "Role of a login that belongs to no recognised group."], { kind: "enum", options: en(["admin", ["Administrateur", "Administrator"]], ["operator", ["Opérateur", "Operator"]], ["reader", ["Lecteur", "Reader"]]) }),
  "enterprise.groups_header": e(["En-tête des groupes", "Groups header"], ["En-tête posé par le proxy SSO qui liste les groupes de l'utilisateur (par exemple x-forwarded-groups).", "Header set by the SSO proxy listing the user's groups (for example x-forwarded-groups)."], { ph: ["x-forwarded-groups", "x-forwarded-groups"] }),
  "enterprise.group_roles.admins": e(["Groupes administrateurs", "Administrator groups"], ["Groupes de l'annuaire dont les membres sont administrateurs.", "Directory groups whose members are administrators."], { kind: "list", ph: ["groupe", "group"] }),
  "enterprise.group_roles.operators": e(["Groupes opérateurs", "Operator groups"], undefined, { kind: "list", ph: ["groupe", "group"] }),
  "enterprise.group_roles.readers": e(["Groupes lecteurs", "Reader groups"], undefined, { kind: "list", ph: ["groupe", "group"] }),
  "enterprise.session_isolation": e(["Isoler les sessions par utilisateur", "Isolate sessions per user"], ["Chaque login ne voit que ses sessions (les administrateurs voient tout).", "Each login only sees their own sessions (administrators see everything)."]),
  "enterprise.rate_limit_per_min": e(["Requêtes par minute et par utilisateur", "Requests per minute per user"], ["Requêtes REST et WebSocket confondues.", "REST and WebSocket requests combined."], { kind: "int", zero: ["Sans limite", "No limit"] }),
  "enterprise.user_daily_tokens": e(["Jetons par jour et par utilisateur", "Tokens per day per user"], undefined, { kind: "int", zero: ["Sans limite", "No limit"] }),
  "enterprise.user_daily_usd": e(["Dollars par jour et par utilisateur", "Dollars per day per user"], ["D'après le coût facturé par le fournisseur quand il le rapporte.", "Based on the cost the provider reports as billed."], { kind: "float", zero: ["Sans limite", "No limit"] }),
  "enterprise.user_monthly_tokens": e(["Jetons par mois et par utilisateur", "Tokens per month per user"], undefined, { kind: "int", zero: ["Sans limite", "No limit"] }),
  "enterprise.user_monthly_usd": e(["Dollars par mois et par utilisateur", "Dollars per month per user"], undefined, { kind: "float", zero: ["Sans limite", "No limit"] }),
  "enterprise.group_limits": e(["Limites par groupe", "Limits per group"], ["Par groupe du fournisseur d'identité : daily_tokens, daily_usd, monthly_tokens, monthly_usd. Dans plusieurs groupes, la plus haute s'applique.", "Per group of the identity provider: daily_tokens, daily_usd, monthly_tokens, monthly_usd. In several groups, the highest applies."], { kind: "json" }),
  "enterprise.company_message": e(["Message de l'entreprise", "Company message"], ["Texte simple, avec des adresses web, montré à tous dans l'Aide avec le contact d'accès.", "Plain text, with web addresses, shown to everyone in Help with the access contact."], { kind: "text" }),
  "enterprise.group_agents": e(["Agent par défaut d'un groupe", "Default agent of a group"], ["Par groupe du fournisseur d'identité : le nom de l'agent avec lequel une nouvelle conversation commence quand la personne n'en choisit pas.", "Per group of the identity provider: the name of the agent a new conversation starts with when the person picks none."], { kind: "json" }),
  "enterprise.group_turns": e(["Réponses en même temps par groupe", "Answers at once per group"], ["Par groupe du fournisseur d'identité : le nombre de réponses qu'une personne peut avoir en cours (0 : sans limite). Dans plusieurs groupes, le plus haut ; dans aucun, tools.max_turns_per_person.", "Per group of the identity provider: how many answers a person may have running (0: no limit). In several groups, the highest; in none, tools.max_turns_per_person."], { kind: "json" }),
  "enterprise.shared_token_access": e(["Qui peut utiliser le jeton du serveur", "Who can use the server's token"], ["Pour GitHub et GitLab en mode Code : logins, *@domaine et group:<nom>. Les autres se connectent avec leur compte. Absent : tout le monde ; liste vide : administrateurs seuls.", "For GitHub and GitLab in Code mode: logins, *@domain and group:<name>. The others sign in with their own account. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.workflow_access": e(["Qui peut lancer le mode Matrix et les workflows", "Who can run Matrix mode and workflows"], ["Liste de logins, *@domaine et group:<nom>. Absent : tout le monde ; liste vide : administrateurs seuls.", "List of logins, *@domain and group:<name>. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.room_access": e(["Qui peut utiliser les salons", "Who can use Group Chat rooms"], ["Liste de logins, *@domaine et group:<nom>. Absent : tout le monde ; liste vide : administrateurs seuls.", "List of logins, *@domain and group:<name>. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.kanban_access": e(["Qui peut utiliser le Kanban", "Who can use the Kanban board"], ["Liste de logins, *@domaine et group:<nom>. Absent : tout le monde ; liste vide : administrateurs seuls.", "List of logins, *@domain and group:<name>. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.cron_access": e(["Qui peut utiliser les tâches planifiées", "Who can use scheduled tasks"], ["Liste de logins, *@domaine et group:<nom>. Absent : tout le monde ; liste vide : administrateurs seuls.", "List of logins, *@domain and group:<name>. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.oracle_access": e(["Qui peut utiliser Oracle", "Who can use Oracle"], ["Liste de logins, *@domaine et group:<nom>. Absent : tout le monde ; liste vide : administrateurs seuls.", "List of logins, *@domain and group:<name>. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.computer_access": e(["Qui peut faire contrôler un ordinateur", "Who can have a computer controlled"], ["Bureau isolé ou ordinateur prêté. Liste de logins, *@domaine et group:<nom>. Absent : tout le monde ; liste vide : administrateurs seuls.", "Isolated desktop or lent computer. List of logins, *@domain and group:<name>. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.chat_access": e(["Qui peut utiliser neo depuis Slack et Teams", "Who can use neo from Slack and Teams"], ["Liste de logins, *@domaine et group:<nom>. Absent : tout le monde ; liste vide : administrateurs seuls.", "List of logins, *@domain and group:<name>. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.api_key_access": e(["Qui peut avoir des clés d'API", "Who can have API keys"], ["Liste de logins, *@domaine et group:<nom>. Absent : tout le monde ; liste vide : administrateurs seuls.", "List of logins, *@domain and group:<name>. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.share_access": e(["Qui peut créer des liens de partage", "Who can make sharing links"], ["Liste de logins, *@domaine et group:<nom>. Absent : tout le monde ; liste vide : administrateurs seuls.", "List of logins, *@domain and group:<name>. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.code_access": e(["Qui peut utiliser le mode Code", "Who can use Code mode"], ["Liste de logins, *@domaine et group:<nom>. Absent : tout le monde ; liste vide : administrateurs seuls.", "List of logins, *@domain and group:<name>. Not set: everyone; empty list: administrators only."], { kind: "json" }),
  "enterprise.agent_access": e(["Qui peut utiliser un agent", "Who may use an agent"], ["Par nom d'agent : des logins, *@domaine ou group:<nom>. Un agent absent est ouvert à tous ; une liste vide, aux administrateurs seuls.", "By agent name: logins, *@domain or group:<name>. An agent not listed is open to everyone; an empty list, to administrators only."], { kind: "json" }),
  "data_levels.providers": e(["Données permises par fournisseur", "Data each provider may receive"], ["Par nom de fournisseur : public, internal ou confidential. Un fournisseur absent ne reçoit que le public, dès qu'un agent ou un connecteur a un niveau.", "By provider name: public, internal or confidential. A provider not listed only receives public data, as soon as an agent or a connector has a level."], { kind: "json" }),
  "data_levels.agents": e(["Niveau des données d'un agent", "Level of an agent's data"], ["Par nom d'agent : ce que ses dossiers et ses fichiers contiennent. Absent : public.", "By agent name: what its folders and files hold. Not listed: public."], { kind: "json" }),
  "data_levels.folders": e(["Niveau des données d'un dossier de l'hôte", "Level of a host folder's data"], ["Par nom de dossier (`tools.roots`) : tout agent qui peut l'atteindre prend ce niveau.", "By folder name (`tools.roots`): every agent that can reach it takes this level."], { kind: "json" }),
  "data_levels.connectors": e(["Niveau des données d'un connecteur", "Level of a connector's data"], ["Par nom de serveur MCP : tout agent qui peut l'utiliser prend ce niveau.", "By MCP server name: every agent that can use it takes this level."], { kind: "json" }),
  "enterprise.user_limits": e(["Plafonds propres à un utilisateur", "Per-user ceilings"], ["Plafonds qui remplacent les valeurs ci-dessus pour un login. Objet JSON : {\"chef@exemple.com\": {\"daily_usd\": 50}}.", "Ceilings overriding the values above for a login. JSON object: {\"boss@example.com\": {\"daily_usd\": 50}}."], { kind: "json" }),
  "enterprise.scim.enabled": e(["Provisionnement SCIM", "SCIM provisioning"], ["Laisse l'annuaire créer et désactiver les comptes (SCIM 2.0).", "Lets the directory create and disable accounts (SCIM 2.0)."]),
  "enterprise.scim.token_env": e(["Variable du jeton SCIM", "SCIM token variable"], ["Nom de la variable de .env du jeton de l'annuaire (16 caractères au moins).", "Name of the .env variable holding the directory's token (at least 16 characters)."]),
  "enterprise.scim.require_provisioned": e(["Seuls les comptes provisionnés entrent", "Only provisioned accounts may sign in"], ["Un login absent de l'annuaire est refusé (les administrateurs entrent toujours).", "A login missing from the directory is refused (administrators always get in)."]),
  "audit.enabled": e(["Journal d'audit", "Audit log"], ["Journal chaîné des actions sensibles. Ne peut être éteint qu'en mode personnel.", "Chained log of sensitive actions. Can only be turned off in personal mode."]),
  "audit.retention_days": e(["Conservation du journal d'audit", "Audit log retention"], ["En entreprise : 0 ou au moins 30 jours.", "In enterprise mode: 0 or at least 30 days."], { kind: "int", unit: "j", zero: ["Pour toujours", "Forever"] }),
  "audit.file": e(["Copie du journal vers un fichier", "Copy the log to a file"], ["Chemin absolu d'une copie au format JSON Lines, pour un SIEM.", "Absolute path of a JSON Lines copy, for a SIEM."], { ph: ["(aucune copie)", "(no copy)"] }),
  "retention.images_warn_mb": e(["Alerte de volume des images", "Image volume warning"], ["Prévenir les administrateurs au-delà de ce volume d'images envoyées. Aucune image qu'une conversation montre n'est supprimée.", "Tell the administrators above this volume of images sent. No image a conversation shows is removed."], { kind: "int", unit: "mo", ph: ["5120", "5120"] }),
  "retention.sessions_days": e(["Suppression des conversations inactives", "Delete inactive conversations"], ["Supprime les conversations sans activité depuis ce nombre de jours (les épinglées suivent leur propre durée).", "Deletes conversations idle for this many days (pinned ones follow their own duration)."], { kind: "int", unit: "j", zero: ["Jamais", "Never"] }),
  "retention.scheduled_days": e(["Conservation des conversations planifiées", "Retention of scheduled conversations"], ["Jours sans activité pour les conversations ouvertes par les tâches planifiées, à la place des autres durées. 0 : comme les autres.", "Idle days for the conversations opened by scheduled tasks, in place of the other durations. 0: as the others."], { kind: "int", unit: "j", zero: ["Comme les autres", "As the others"] }),
  "retention.agents": e(["Conservation par agent", "Retention per agent"], ["Nom d'agent : jours sans activité, à la place de la durée générale, pour ses conversations.", "Agent name: idle days, in place of the general duration, for its conversations."], { kind: "json" }),
  "retention.hold_told": e(["Dire à la personne qu'elle est sous séquestre", "Tell a person they are under a hold"], ["La personne le lit dans « Mon usage ». Sans cela, elle ne l'apprend que si une suppression est refusée.", "The person reads it in “My usage”. Without this, they only learn it when a deletion is refused."]),
  "retention.hold": e(["Conversations sous séquestre", "Conversations under a hold"], ["Logins dont aucune conversation n'est supprimée, ni par la durée, ni à la demande ; leur effacement est refusé.", "Logins whose conversations are not deleted, by duration or on request; their erasure is refused."], { kind: "json" }),
  "retention.pinned_days": e(["Suppression des conversations épinglées", "Delete pinned conversations"], ["Durée des conversations épinglées sans activité, au moins aussi longue que celle des autres. 0 : l'épingle garde pour toujours.", "How long idle pinned conversations are kept, at least as long as the others. 0: a pin keeps for ever."], { kind: "int", unit: "j", zero: ["Jamais", "Never"] }),

  // ------------------------------------------------------------------ serveur et maintenance
  "server.listen": e(["Adresse d'écoute", "Listen address"], ["Adresse et port du serveur (par défaut le loopback : un proxy comme Tailscale serve vient devant).", "Server address and port (loopback by default: a proxy such as Tailscale serve sits in front)."], { ph: ["127.0.0.1:9119", "127.0.0.1:9119"] }),
  "profiles.agent_create": e(["L'agent peut créer des agents", "The agent can create agents"], ["Autorise un agent à créer d'autres agents.", "Lets an agent create other agents."]),
  "update.check": e(["Vérifier les mises à jour", "Check for updates"], ["Interroge périodiquement GitHub pour savoir si une version plus récente existe.", "Periodically asks GitHub whether a newer version exists."]),
  "update.check_interval_h": e(["Heures entre deux vérifications", "Hours between checks"], undefined, { kind: "int", unit: "h", min: 1, max: 720 }),
  "update.auto_install": e(["Installer automatiquement", "Install automatically"], ["Installe la nouvelle version quand le serveur est inactif. Demande la vérification ci-dessus.", "Installs the new version when the server is idle. Needs the check above."]),
  "update.idle_min": e(["Inactivité avant l'installation", "Idle time before installing"], undefined, { kind: "int", unit: "min", min: 5, max: 1440 }),
  "update.repo": e(["Dépôt des versions", "Releases repository"], ["Au format propriétaire/dépôt.", "Written as owner/repository."]),
  "backup.enabled": e(["Sauvegarde périodique", "Periodic backup"], ["Copie la configuration, les agents et les skills vers un dépôt Git privé (jamais les secrets ni les sessions).", "Copies the configuration, agents and skills to a private Git repository (never secrets nor sessions)."]),
  "backup.repo": e(["Dépôt de sauvegarde", "Backup repository"], ["Adresse https:// du dépôt, sans identifiants.", "https:// address of the repository, without credentials."], { ph: ["https://github.com/…", "https://github.com/…"] }),
  "backup.branch": e(["Branche", "Branch"], undefined),
  "backup.token_env": e(["Variable du jeton d'accès", "Access token variable"], ["Nom de la variable de .env qui contient le jeton du dépôt.", "Name of the .env variable holding the repository token."]),
  "server.restart_wait_s": e(["Attente avant redémarrage", "Wait before a restart"], ["Un redémarrage planifié laisse les réponses en cours finir, au plus ce temps.", "A planned restart lets the answers in progress finish, at most this long."], { kind: "int", unit: "s", min: 0, max: 3600 }),
  "server.stop_wait_s": e(["Attente à l'arrêt du système", "Wait when the system stops neo"], ["Sur SIGTERM ; à garder sous le délai que laisse le système.", "On SIGTERM; keep it below the time the system gives."], { kind: "int", unit: "s", min: 0, max: 3600 }),
  "update.window": e(["Fenêtre de maintenance (UTC)", "Maintenance window (UTC)"], ["03:00 ou sun 03:00 : l'installation automatique a lieu alors.", "03:00 or sun 03:00: automatic installation happens then."]),
  "deployment.proxy.url": e(["Proxy de sortie", "Outbound proxy"], ["http://hôte:port. Vide : les variables de l'environnement comptent, comme sans réglage.", "http://host:port. Empty: the variables of the environment count, as without it."], { kind: "text" }),
  "deployment.proxy.credentials_env": e(["Variable des identifiants du proxy", "Proxy credentials variable"], ["Le NOM d'une variable qui contient utilisateur:motdepasse.", "The NAME of a variable holding user:password."], { kind: "text" }),
  "deployment.proxy.no_proxy": e(["Hôtes sans proxy", "Hosts without the proxy"], ["Noms ou *.domaine joints directement.", "Names or *.domain reached directly."], { kind: "list", ph: ["*.corp.example", "*.corp.example"] }),
  "backup.interval_h": e(["Heures entre deux sauvegardes", "Hours between backups"], undefined, { kind: "int", unit: "h", min: 1, max: 720 }),
  "backup.full.enabled": e(["Copie complète programmée", "Scheduled full copy"], ["Archive de neo backup, chiffrée, envoyée hors du serveur.", "The neo backup archive, encrypted, sent away from the server."]),
  "backup.full.to": e(["Destination des copies", "Where the copies go"], ["s3://, azure://, gs:// ou le chemin d'un dossier monté.", "s3://, azure://, gs:// or the path of a mounted folder."]),
  "backup.full.endpoint": e(["Adresse du stockage S3", "S3 storage address"], ["Seulement pour un stockage compatible S3.", "Only for an S3-compatible storage."]),
  "backup.full.region": e(["Région S3", "S3 region"], undefined),
  "backup.full.key_env": e(["Variable de la clé de chiffrement", "Encryption key variable"], ["Sans clé, les copies ne sont pas chiffrées et n'ont pas les secrets.", "Without a key, the copies are not encrypted and do not hold the secrets."]),
  "backup.full.key_kept_apart": e(["Clés gardées à part", "Keys kept apart"], ["Vous gardez la clé de chiffrement et celle du coffre loin des copies.", "You keep the encryption key and the vault key away from the copies."]),
  "backup.full.interval_h": e(["Heures entre deux copies complètes", "Hours between full copies"], undefined, { kind: "int", unit: "h", min: 1, max: 720 }),
  "backup.full.keep_days": e(["Jours gardés", "Days kept"], undefined, { kind: "int", min: 0, max: 365 }),
  "backup.full.keep_weeks": e(["Semaines gardées", "Weeks kept"], undefined, { kind: "int", min: 0, max: 365 }),
  "backup.full.keep_months": e(["Mois gardés", "Months kept"], undefined, { kind: "int", min: 0, max: 365 }),
  "backup.full.delete": e(["Supprimer les anciennes copies", "Delete old copies"], ["Non : le stockage applique sa propre conservation.", "No: the storage applies its own retention."]),
  "backup.full.verify_every": e(["Vérifier une copie sur", "Check one copy in"], ["0 : jamais.", "0: never."], { kind: "int", min: 0, max: 365 }),
  "db_backup.enabled": e(["Copies de la base de données", "Database copies"], ["Copie cohérente de la base SQLite à intervalle régulier (sans effet avec PostgreSQL).", "Consistent copy of the SQLite database at regular intervals (no effect with PostgreSQL)."]),
  "db_backup.interval_h": e(["Heures entre deux copies", "Hours between copies"], undefined, { kind: "int", unit: "h", min: 1, max: 720 }),
  "db_backup.keep": e(["Copies conservées", "Copies kept"], undefined, { kind: "int", min: 1, max: 365 }),
  "db_backup.dir": e(["Dossier des copies", "Copies folder"], ["Chemin absolu ; par défaut le dossier backups/db des données.", "Absolute path; the data folder's backups/db by default."], { ph: ["(dossier par défaut)", "(default folder)"] }),
  "database.url_env": e(["Base PostgreSQL", "PostgreSQL database"], ["Nom de la variable de .env qui contient l'URL postgres://… : la base passe de SQLite à PostgreSQL.", "Name of the .env variable holding the postgres://… URL: the database moves from SQLite to PostgreSQL."]),
  "telemetry.traces": e(["Garder les traces des tours", "Keep turn traces"], ["Modèle, outils, approbations et sous-agents de chaque tour, avec durées et coûts, dans la base locale. Sans aucun contenu.", "Model calls, tools, approvals and sub-agents of each turn, with timings and costs, in the local database. No content."]),
  "telemetry.sample_percent": e(["Part des tours tracés", "Share of turns traced"], ["En pourcentage. 0 : plus de traçage.", "In percent. 0: no tracing."], { kind: "int", min: 0, max: 100, zero: ["Aucun", "None"] }),
  "telemetry.retention_days": e(["Conservation des traces", "Trace retention"], undefined, { kind: "int", unit: "j", min: 1, max: 365 }),
  "telemetry.max_spans_per_trace": e(["Étapes tracées par tour, au plus", "Most traced steps per turn"], undefined, { kind: "int", min: 10, max: 10000 }),
  "telemetry.otlp_endpoint": e(["Collecteur OpenTelemetry", "OpenTelemetry collector"], ["Adresse du collecteur (https://collecteur:4318). Aucune adresse : pas d'export.", "Collector address (https://collector:4318). No address: no export."], { ph: ["(pas d'export)", "(no export)"] }),
  "telemetry.headers": e(["En-têtes du collecteur", "Collector headers"], ["En-têtes envoyés au collecteur ; ${NOM} est remplacé par un secret. Objet JSON.", "Headers sent to the collector; ${NAME} is replaced by a secret. JSON object."], { kind: "json" }),
  "telemetry.service_name": e(["Nom du service", "Service name"], undefined),
  "telemetry.timeout_s": e(["Délai d'un envoi", "Send timeout"], undefined, { kind: "int", unit: "s", min: 1, max: 60 }),
  "metrics.enabled": e(["Métriques Prometheus", "Prometheus metrics"], ["Expose /metrics. Vide : actif seulement en mode entreprise.", "Exposes /metrics. Empty: on in enterprise mode only."], { kind: "bool" }),
  "metrics.token_env": e(["Variable du jeton de /metrics", "/metrics token variable"], ["Nom de la variable de .env d'un jeton Bearer exigé du collecteur.", "Name of the .env variable of a Bearer token required from the scraper."]),
  "registries.npm": e(["Registre npm", "npm registry"], ["Registre d'entreprise utilisé pour installer des paquets npm.", "Company registry used to install npm packages."], { ph: ["https://…", "https://…"] }),
  "registries.pypi": e(["Index PyPI", "PyPI index"], ["Index « simple » de l'entreprise pour pip et uv.", "Company “simple” index for pip and uv."], { ph: ["https://…", "https://…"] }),
  "registries.go": e(["Proxy de modules Go", "Go module proxy"], undefined, { ph: ["https://…", "https://…"] }),
  "registries.token_env": e(["Variable du jeton des registres", "Registry token variable"], undefined),
  "registries.username_env": e(["Variable de l'identifiant des registres", "Registry username variable"], undefined),
  "registries.password_env": e(["Variable du mot de passe des registres", "Registry password variable"], undefined),
  "registries.ca_file": e(["Autorité de certification de l'entreprise", "Company certificate authority"], ["Chemin absolu du fichier PEM.", "Absolute path of the PEM file."], { ph: ["/chemin/ca.pem", "/path/ca.pem"] }),
  "vault.secrets_folder": e(["Dossier de secrets", "Secrets folder"], ["Chemin absolu d'un dossier rempli par Kubernetes, Docker ou l'outil du coffre : un fichier par nom, qui passe avant .env et le coffre de neo.", "Absolute path of a folder filled by Kubernetes, Docker or the vault's tool: one file per name, winning over .env and neo's vault."], { kind: "text" }),
  "vault.key_file": e(["Fichier de clé du coffre", "Vault key file"], ["Chemin absolu du fichier de clé du coffre de secrets (32 octets en base64, droits 0600 ou 0400). Vide : la clé vient de la variable NEO_VAULT_KEY ; sans l'une ni l'autre, le coffre est indisponible.", "Absolute path of the secrets vault key file (32 bytes in base64, mode 0600 or 0400). Empty: the key comes from the NEO_VAULT_KEY variable; with neither, the vault is unavailable."], { ph: ["(variable NEO_VAULT_KEY)", "(NEO_VAULT_KEY variable)"] }),
};

// ---------------------------------------------------------------------------------------------- lecture

/**
 * Les réglages courants de chaque thème : ce que l'écran montre d'abord. Tout le reste (réglage absent d'ici,
 * donc aussi toute clé sans fiche) est derrière « Avancé ». Un réglage personnalisé ou en attente de
 * redémarrage reste toujours visible, et une recherche ou un filtre montre tout.
 */
export const STANDARD: ReadonlySet<string> = new Set([
  // accès et sécurité
  "auth.allowed_logins", "approvals.mode",
  // modèles et routage
  "default_model", "routing.auto", "fallback.on",
  // budgets
  "budget.daily_tokens", "budget.daily_usd",
  // outils et exécution (la durée d'un sous-agent : ce qu'on cherche quand le mode Matrix s'arrête)
  "tools.enabled", "tools.roots", "tools.network.mode", "delegation.child_timeout_s",
  // web et médias
  "web.search.provider", "web.search.api_key_env",
  // mémoire et contexte
  "memory.memory_enabled", "memory.write_approval",
  // skills
  "skills.enabled", "skills.agent_create",
  // serveurs MCP
  "mcp.enabled",
  // plugins
  "plugins.enabled", "plugins.install.enabled",
  // automatisation et salons
  "cron.enabled", "kanban.dispatch", "rooms.enabled",
  // hooks : les deux plus courants ; les autres moments, les délais et la modification sont avancés
  "hooks.pre_tool_call", "hooks.turn_end",
  // organisation
  "deployment.mode", "enterprise.admins", "audit.enabled", "retention.sessions_days",
  // serveur et maintenance
  "server.listen", "update.check", "update.auto_install", "backup.enabled"
]);

const ORDER = new Map(Object.keys(META).map((k, i) => [k, i]));

/**
 * L'ordre voulu au sein d'un groupe (courant, puis avancé), quand il diffère de l'ordre d'écriture du catalogue :
 * ce qui engage le plus d'abord, les familles d'usage dans l'ordre de l'écran Modèles, les crochets dans l'ordre
 * d'un tour. Les clés absentes d'ici suivent l'ordre du catalogue, après celles-ci.
 */
const SEQUENCE: readonly string[] = [
  // outils : où l'agent peut agir, puis le réseau, puis les limites
  "tools.enabled", "tools.roots", "tools.network.mode", "delegation.child_timeout_s", "tools.shell.timeout_s", "tools.limits.memory_mb", "tools.limits.processes", "tools.limits.cpu_percent", "tools.max_rounds", "tools.max_turn_s", "tools.checkpoints.enabled", "delegation.max_children",
  // modèles : les routes suivent les familles de l'écran Modèles
  "default_model", "fallback.on", "routing.auto", "routing.default", "routing.delegation",
  "fallback.cooldown_secs", "fallback.max_switches", "fallback.rate_limit_retries", "fallback.rate_limit_max_wait_secs", "fallback.transient_retries", "fallback.order",
  "routing.kanban", "routing.orchestrator", "routing.cron", "routing.title", "routing.compression", "routing.plan", "routing.web_extract", "routing.session_search",
  "routing.vision", "routing.image", "routing.video", "routing.voice", "routing.speech", "routing.skills", "routing.mcp", "routing.approval",
  // web : la recherche avant la lecture
  "web.search.provider", "web.search.api_key_env", "web.extract.enabled", "media.image.size",
  // mémoire : ce qu'on retient, où, puis la compression
  "memory.memory_enabled", "memory.user_profile_enabled", "memory.write_approval", "memory.provider", "compression.enabled", "compression.threshold",
  // crochets : dans l'ordre d'un tour
  "hooks.session_start", "hooks.pre_llm_call", "hooks.pre_tool_call", "hooks.post_tool_call", "hooks.post_compact", "hooks.plan_approved", "hooks.turn_end", "hooks.notification", "hooks.session_end",
  // budgets : par jour puis par tour
  "budget.daily_tokens", "budget.daily_usd", "budget.turn_tokens", "budget.turn_usd", "budget.turn_rounds", "budget.profiles",
];
const SEQ = new Map(SEQUENCE.map((k, i) => [k, i]));
/** L'infrastructure (sockets, ancien provider) : en queue de son groupe, jamais devant ce qu'on règle d'habitude. */
const LAST: ReadonlySet<string> = new Set(["tools.socket", "tools.profile_socket", "tools.provisioner_socket", "tools.share_socket", "tools.root_socket", "tools.root_profiles", "mcp.socket", "tools.mcp_code_mode", "llm.base_url", "llm.api_key_env", "llm.model"]);

export const orderOf = (key: string): number => {
  const at = ORDER.get(key);
  if (at === undefined) return Number.MAX_SAFE_INTEGER;
  // Le courant avant l'avancé ; dans chaque groupe, l'ordre voulu (SEQUENCE), puis celui du catalogue, puis l'infrastructure.
  const group = STANDARD.has(key) ? 0 : 1_000_000;
  return group + (LAST.has(key) ? 20_000 + at : SEQ.has(key) ? SEQ.get(key)! : 1_000 + at);
};

/** Le texte d'une paire dans la langue de l'interface. */
export const txt = (t: T): string => (locale() === "en" ? t[1] : t[0]);

const KIND_BY_TYPE = (v: unknown, d: unknown): Kind => {
  const x = v ?? d;
  if (typeof x === "boolean") return "bool";
  if (typeof x === "number") return Number.isInteger(x) ? "int" : "float";
  if (typeof x === "string") return "text";
  if (Array.isArray(x)) return x.every((i) => typeof i === "string") ? "list" : "json";
  if (x === null || x === undefined) return "text";
  return "json";
};

/** « mcp.max_live » → « Max live » : le repli d'une clé sans fiche. */
export function humanize(key: string): string {
  const last = key.split(".").pop() ?? key;
  const s = last.replace(/_/g, " ").trim();
  return s.charAt(0).toUpperCase() + s.slice(1);
}

export type Resolved = Meta & { kind: Kind; known: boolean };

/** La fiche d'un réglage, complétée par ce qu'on déduit de sa valeur quand elle manque. */
export function metaOf(key: string, value: unknown, def: unknown): Resolved {
  const m = META[key];
  const base: Meta = m ?? { label: [humanize(key), humanize(key)] };
  let kind = base.kind ?? KIND_BY_TYPE(value, def);
  // Une liste qui ne contient pas que des textes (règles, hooks) s'édite en JSON.
  if ((kind === "list" || kind === "multi") && Array.isArray(value) && !value.every((i) => typeof i === "string")) kind = "json";
  if (kind === "enum" && !base.options) kind = "text";
  return { ...base, kind, known: !!m };
}

/** Une valeur lisible à côté du champ : « 25 Mo », « 30 min », « 2 h ». */
export function humanValue(v: unknown, unit?: Unit): string {
  if (typeof v !== "number" || !Number.isFinite(v)) return "";
  const l = locale();
  const n = (x: number) => new Intl.NumberFormat(l === "en" ? "en-GB" : "fr-FR", { maximumFractionDigits: 1 }).format(x);
  if (unit === "s") {
    if (v >= 86400 && v % 3600 === 0) return `${n(v / 86400)} ${l === "en" ? "d" : "j"}`;
    if (v >= 3600) return `${n(v / 3600)} h`;
    if (v >= 120) return `${n(v / 60)} min`;
  }
  if (unit === "min" && v >= 120) return `${n(v / 60)} h`;
  if (unit === "o") {
    if (v >= 1024 * 1024) return `${n(v / 1024 / 1024)} ${l === "en" ? "MB" : "Mo"}`;
    if (v >= 1024) return `${n(v / 1024)} ${l === "en" ? "KB" : "Ko"}`;
  }
  return "";
}

/** Le symbole d'unité écrit après le champ. */
export function unitLabel(u: Unit | undefined): string {
  const en = locale() === "en";
  switch (u) {
    case "s": return en ? "seconds" : "secondes";
    case "min": return "min";
    case "h": return en ? "hours" : "heures";
    case "j": return en ? "days" : "jours";
    case "o": return en ? "bytes" : "octets";
    case "ko": return en ? "KB" : "Ko";
    case "mo": return en ? "MB" : "Mo";
    case "car": return en ? "characters" : "caractères";
    default: return "";
  }
}

/** Écrans dédiés : un thème de la configuration présenté à part, dans l'onglet où on le cherche. L'éditeur général garde tout. */
export type Panel = { id: string; title: T; help: T; match: (key: string) => boolean };
const under = (...p: string[]) => (k: string) => p.some((x) => k === x || k.startsWith(`${x}.`));
const USER_CAPS = ["enterprise.user_daily_tokens", "enterprise.user_daily_usd", "enterprise.user_monthly_tokens", "enterprise.user_monthly_usd", "enterprise.user_limits", "enterprise.group_limits"];
export const PANELS: Record<"identity" | "budgets" | "audit" | "mcp" | "models" | "skills" | "plugins" | "system", Panel> = {
  identity: {
    id: "identity",
    title: ["Identité et SSO", "Identity and SSO"],
    help: [
      "Qui peut se connecter, avec quel rôle, et comment les comptes sont provisionnés (groupes, SCIM). Attention : une erreur peut vous fermer la porte.",
      "Who can sign in, with which role, and how accounts are provisioned (groups, SCIM). Careful: a mistake can lock you out.",
    ],
    match: (k) => (under("auth", "deployment", "enterprise")(k) && !USER_CAPS.includes(k)),
  },
  budgets: {
    id: "budgets",
    title: ["Plafonds et budgets", "Ceilings and budgets"],
    help: [
      "Limites de jetons et de dollars, par tour, par jour et par utilisateur.",
      "Token and dollar limits, per turn, per day and per user.",
    ],
    match: (k) => under("budget")(k) || USER_CAPS.includes(k),
  },
  audit: {
    id: "audit",
    title: ["Audit et conservation", "Audit and retention"],
    help: [
      "Journal d'audit chaîné, durée de conservation des conversations et copies de la base.",
      "Chained audit log, conversation retention and database copies.",
    ],
    match: under("audit", "retention", "db_backup"),
  },
  mcp: {
    id: "mcp",
    title: ["Limites et sécurité des serveurs MCP", "MCP server limits and safety"],
    help: [
      "Délais, quotas, redémarrages, vérification des paquets et échantillonnage. Les serveurs eux-mêmes se déclarent plus haut.",
      "Timeouts, quotas, restarts, package checks and sampling. The servers themselves are declared above.",
    ],
    match: (k) => under("mcp")(k) || k === "tools.mcp_code_mode",
  },
  models: {
    id: "models",
    title: ["Secours et routage automatique", "Fallback and automatic routing"],
    help: [
      "Quand passer au modèle de secours, et routage par difficulté. Le modèle des conversations et celui de chaque usage se choisissent plus haut.",
      "When to switch to the fallback model, and routing by difficulty. The model of conversations and of each purpose are chosen above.",
    ],
    match: (k) => sectionOf(k) === "models",
  },
  skills: {
    id: "skills",
    title: ["Réglages des skills", "Skill settings"],
    help: [
      "Hub de skills, création par l'agent et curateur.",
      "Skills hub, creation by the agent and curator.",
    ],
    match: (k) => sectionOf(k) === "skills",
  },
  plugins: {
    id: "plugins",
    title: ["Réglages des plugins", "Plugin settings"],
    help: [
      "Activation et installation des plugins.",
      "Plugin activation and installation.",
    ],
    match: (k) => sectionOf(k) === "plugins",
  },
  system: {
    id: "system",
    title: ["Serveur et maintenance", "Server and maintenance"],
    help: [
      "Adresse d'écoute, affichage, mises à jour, sauvegarde distante, télémétrie, métriques et registres d'entreprise.",
      "Listen address, display, updates, remote backup, telemetry, metrics and enterprise registries.",
    ],
    match: (k) => sectionOf(k) === "system" && !under("db_backup")(k),
  },
};
