import { interruptedRun, type InterruptedRun } from "./interrupted";
import { readPassages, readWorkflow, type Passage, type Workflow } from "./workflows";
import { addDelta, mergeCompare, readCompare, type Compare } from "./compare";
import { fanActive, readRun, type FanRun } from "./fanOut";
import { mergeTasks, onSubagentEvent, readTask, type SubTask } from "./subagents";
import { tr } from "@/lib/i18n";
// Modèle d'une conversation, distinct de son rendu : les événements arrivent ici, la page les affiche.
//
// `reduce*` sont des fonctions pures (testées sans réseau) ; `Conversation` les branche sur le
// WebSocket et expose un état immuable à React (`useSyncExternalStore`).

import type { ConnectionState, Gateway, GatewayEvent, ServerRequest } from "./gateway";
import { RpcError } from "./gateway";
import { apiJson } from "./api";
import type { Step } from "./plan";
import { REVIEW_QID, buildAnswer, parseReviewQuestion, type Verdict } from "./planreview";
import { branchCount, branchNotes, type BranchFiles, type StoredRow } from "./branching";
import type { CodeInfo } from "./code";
import { draftCalls, mergeDraft, type DraftSettings } from "./draft";

/** Copier les fichiers d'une conversation peut durer : le serveur s'arrête à deux minutes. */
const BRANCH_TIMEOUT_MS = 150_000;
/** Résumer une longue conversation prend souvent plus d'une minute (le serveur fait un appel au modèle). */
const COMPRESS_TIMEOUT_MS = 300_000;

export type NoteLevel = "info" | "error" | "ok" | "warn" | "accent";

/** Palier de complexité évalué par le routeur `auto`, et effort associé (éphémère : non stocké). */
export type Route = { tier: string; effort?: string; fallback?: boolean };

export type ToolStatus = "running" | "ok" | "error";

export type Item =
  | { kind: "user"; id: number; text: string }
  | { kind: "assistant"; id: number; text: string; reasoning: string; streaming: boolean; /** Ligne du serveur, pour noter la réponse. */ rowId?: number; interrupted?: boolean; /** Incomplète : le modèle a atteint sa limite de sortie. */ cut?: boolean; route?: Route }
  | {
      kind: "tool";
      id: number;
      toolId: string;
      name: string;
      context: string;
      args?: unknown;
      status: ToolStatus;
      result?: unknown;
      durationS?: number;
    }
  | { kind: "note"; id: number; level: NoteLevel; text: string; cols?: Array<[string, string]> };

export type ApprovalCard = {
  kind: "approval";
  id: string; // identifiant de la requête serveur (srq-…)
  requestId?: string; // `request_id` à renvoyer à approval.respond
  command: string;
  description: string;
  choices: string[];
  timeoutS?: number;
  /** La règle que neo propose, quand la personne accepte toujours la même chose (réponse `rule`). */
  rule?: { command: string; times: number };
  /** Secondes depuis lesquelles la demande était déjà ouverte quand on a rejoint la conversation. */
  openForS?: number;
};

export type ClarifyQuestion = { qid: string; question: string; choices: string[]; multi: boolean };
/** `plan` : le plan en Markdown quand la carte est celle du mode plan (qid `plan_mode`, outil `exit_plan_mode`). */
export type ClarifyCard = { kind: "clarify"; id: string; questions: ClarifyQuestion[]; plan?: string };
/** Le plan de l'agent, à valider (carte `clarify` de qid `plan_review`) : accepter, modifier ou refuser. */
export type PlanReviewCard = { kind: "plan"; id: string; qid: string; steps: Step[]; first: boolean; total: number };
export type Card = ApprovalCard | ClarifyCard | PlanReviewCard;

export type Usage = {
  contextPercent?: number;
  contextUsed?: number;
  contextMax?: number;
  /** Totaux de la session (`session.info`) : jetons relus en entrée, jetons produits, appels au modèle. */
  inputTokens?: number;
  /** Part de `inputTokens` relue du cache du provider. */
  cachedTokens?: number;
  outputTokens?: number;
  calls?: number;
};

export type ConvState = {
  /** Réglages choisis avant le premier message (profil, modèle, effort…) ; vidés dès que la session s'ouvre. */
  draft: DraftSettings;
  conn: ConnectionState;
  connDetail?: string;
  /** Instant (ms) de la prochaine reconnexion automatique, quand le socket est fermé. */
  retryAt?: number | null;
  /** Identifiant de session vivante (runtime) ; null tant qu'aucune session n'est ouverte. */
  liveId: string | null;
  /** Identifiant stocké (celui des listes et de /api/sessions/{id}). */
  storedId: string | null;
  /** La conversation demandée, tant que le serveur ne l'a pas rendue (l'écran montre encore la précédente). */
  opening?: { storedId: string; title: string } | null;
  /** La session vient de s'ouvrir depuis l'écran vide : ce qui est déjà tapé ou joint lui appartient. */
  fromDraft?: boolean;
  title: string;
  model: string;
  yolo: boolean;
  running: boolean;
  /** Ligne d'état éphémère (« réflexion… », « outil en préparation… »). */
  status: string;
  items: Item[];
  cards: Card[];
  usage: Usage;
  nextId: number;
  /** Routage du tour en cours, en attente de la première réponse de l'assistant. */
  pendingRoute?: Route;
  /** Profil de la session (depuis session.info.profile_name). Immuable. */
  profile?: string;
  /** Dossier de travail (cwd) : peut être modifié via session.workspace.move ou changement de projet. */
  cwd?: string;
  /** Nom lisible de l'espace de travail (workspace partagé, projet ou profil), jamais un identifiant. */
  workspaceName?: string;
  workspaceKind?: "shared" | "project" | "profile" | "code";
  /** Projet qui contient la session, s'il y en a un. */
  project?: { id: string; name: string } | null;
  /** Session du mode Code : son dépôt, ses branches, l'état de son dossier. */
  code?: CodeInfo | null;
  /** La session demande à valider les plans de l'agent avant qu'il les exécute (réglage `plan_review`). */
  planReview?: boolean;
  /** Mode plan : lecture seule, l'agent soumet un plan (`exit_plan_mode`) que l'on approuve avant qu'il agisse. */
  planMode?: boolean;
  /** Sensibilité de ce que la conversation peut atteindre (`data_levels`) ; absente quand tout est public. */
  dataLevel?: "internal" | "confidential";
  /** L'agent peut disperser le travail entre beaucoup de sous-agents (réglage `fan_out`, voir fanOut.ts). */
  fanOut?: boolean;
  /** La dernière dispersion de la session, tant que la personne ne l'a pas refermée. */
  fanRun?: FanRun | null;
  /** Une question posée à plusieurs modèles, en attente du choix d'une réponse (voir compare.ts). */
  compare?: Compare | null;
  /** Le dernier tour, coupé avant la fin, tant que la personne n'en a rien fait (voir interrupted.ts). */
  interrupted?: InterruptedRun | null;
  /** The person this conversation was handed over from, if it was. */
  handedFrom?: string;
  /** Le dernier graphe de sous-agents, tant qu'il reste quelque chose à en faire ou qu'on ne l'a pas fermé. */
  workflow?: Workflow | null;
  /** Les sous-agents lancés par `delegate_task` dans cette conversation, le plus récent d'abord (voir subagents.ts). */
  subagents?: SubTask[];
  /** Mode d'approbation : "manual" | "smart" | "off" | "bypass". Modifiable via /model ou config.set. */
  approvalMode?: string;
  /** Niveau d'effort de raisonnement : "" (automatique) | "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max". Modifiable. */
  reasoningEffort?: string;
  /** Mode rapide de la session (le modèle déclare un `fast_tier`), sinon faux. */
  fast?: boolean;
};

export const initialState = (): ConvState => ({
  draft: {},
  conn: "closed",
  liveId: null,
  storedId: null,
  title: "",
  model: "",
  yolo: false,
  running: false,
  status: "",
  items: [],
  cards: [],
  usage: {},
  nextId: 1,
  profile: undefined,
  approvalMode: undefined,
  planMode: undefined,
  dataLevel: undefined,
  reasoningEffort: undefined,
});

const str = (v: unknown): string => (typeof v === "string" ? v : "");
const obj = (v: unknown): Record<string, unknown> =>
  v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {};

function push(s: ConvState, make: (id: number) => Item, extra: Partial<ConvState> = {}): ConvState {
  return { ...s, ...extra, items: [...s.items, make(s.nextId)], nextId: s.nextId + 1 };
}

function lastAssistantOpen(s: ConvState): number {
  const i = s.items.length - 1;
  const it = s.items[i];
  return it && it.kind === "assistant" && it.streaming ? i : -1;
}

function replaceAt(s: ConvState, i: number, it: Item): ConvState {
  const items = s.items.slice();
  items[i] = it;
  return { ...s, items };
}

/** Ferme le message de l'assistant en cours (avant un outil, ou à la fin du tour). */
function closeAssistant(s: ConvState): ConvState {
  const i = lastAssistantOpen(s);
  const it = s.items[i];
  if (i < 0 || !it || it.kind !== "assistant") return s;
  return replaceAt(s, i, { ...it, streaming: false });
}

function toolFailed(result: unknown): boolean {
  const r = obj(result);
  if (typeof r.error === "string" && r.error !== "") return true;
  return typeof r.exit_code === "number" && r.exit_code !== 0;
}

/**
 * Le message d'erreur d'un tour (chaînes fixes du serveur, en anglais) dit en clair : ce qui s'est
 * passé et quoi faire. Un message inconnu reste tel quel.
 */
export function providerErrorText(raw: string): string {
  const wait = /try again in (\d+) s/.exec(raw);
  if (raw.startsWith("the provider is rate limiting requests")) {
    return wait
      ? tr("Le fournisseur limite le débit des requêtes (HTTP 429). Réessayez dans {0} s.", wait[1] ?? "")
      : tr("Le fournisseur limite le débit des requêtes (HTTP 429). Réessayez dans quelques instants.");
  }
  // Avec la raison du fournisseur (`…(HTTP 403): Key limit exceeded`), on la montre : elle distingue une
  // clé refusée d'un plafond de dépense, d'un filtre de modération ou d'une règle de confidentialité.
  const denied = /^the provider denied access \(HTTP 403\): (.+)$/.exec(raw);
  if (denied && denied[1] !== "the key may not be allowed for this model") {
    return tr("Le fournisseur refuse l'accès (HTTP 403) : {0}", denied[1] ?? "");
  }
  if (raw.startsWith("the provider denied access (HTTP 403)")) {
    return tr("Le fournisseur refuse l'accès (HTTP 403) : la clé n'a peut-être pas le droit d'utiliser ce modèle. Changez de modèle ou vérifiez la clé.");
  }
  // « base (HTTP 400): raison » : la raison du fournisseur suit le message en clair.
  const why = /^(the provider rejected the (?:credentials|request)) \(HTTP (\d+)\): ([\s\S]+)$/.exec(raw);
  if (why) {
    return why[1] === "the provider rejected the credentials"
      ? tr("Le fournisseur a rejeté la clé d'API (HTTP {0}) : {1}", why[2] ?? "", why[3] ?? "")
      : tr("Le fournisseur a refusé la requête (HTTP {0}) : {1}", why[2] ?? "", why[3] ?? "");
  }
  if (raw.startsWith("the model reached its output limit before it answered")) {
    return tr("Le modèle a atteint sa limite de sortie avant de répondre : sa réflexion compte dans cette limite. Baissez l'effort, ou déclarez une sortie maximale plus haute pour ce modèle (Réglages › Modèles).");
  }
  switch (raw) {
    case "the provider rejected the credentials":
      return tr("Le fournisseur a rejeté la clé d'API (HTTP 401). Vérifiez-la dans Réglages › Fournisseurs.");
    case "the provider reported a server error":
      return tr("Le fournisseur a signalé une erreur de son côté. Réessayez dans un instant.");
    case "the conversation exceeds the model's context window":
      return tr("La conversation dépasse la fenêtre de contexte du modèle. Compressez-la ou ouvrez une nouvelle session.");
    case "the provider rejected the request":
      return tr("Le fournisseur a refusé la requête.");
    case "network error while contacting the provider":
      return tr("Erreur réseau en contactant le fournisseur.");
    case "the provider did not answer in time":
      return tr("Le fournisseur n'a pas répondu à temps.");
    case "this model is not allowed for this profile":
      return tr("Ce modèle n'est pas autorisé pour ce profil.");
    case "the provider sent an unreadable response":
      return tr("Le fournisseur a envoyé une réponse illisible.");
    case "the provider's stream ended unexpectedly":
      return tr("Le flux du fournisseur s'est interrompu de façon inattendue.");
    case "the model reached its output limit before it finished":
      return tr("Le modèle a atteint sa limite de sortie avant la fin de sa réponse.");
    case "every configured model failed":
      return tr("Tous les modèles configurés ont échoué.");
    case "turn exceeded the maximum duration":
      return tr("Le tour a dépassé la durée maximale (réglable : tools.max_turn_s).");
    default:
      return raw;
  }
}

/**
 * Applique un événement du serveur à la session vivante. Ceux des autres sessions sont ignorés, y compris quand aucune
 * n'est ouverte : un tour qui tourne ailleurs ne doit rien écrire dans l'écran d'une nouvelle conversation.
 */
/** Pourquoi un appel est retenté (`status.update`, `reason`) ; {0} : les secondes, {1}/{2} : l'essai. */
function retryText(reason: string): string {
  switch (reason) {
    case "server_error":
      return "Erreur du fournisseur : nouvelle tentative dans {0} s ({1}/{2})…";
    case "timeout":
      return "Le fournisseur ne répond pas : nouvelle tentative dans {0} s ({1}/{2})…";
    case "network":
      return "Fournisseur injoignable : nouvelle tentative dans {0} s ({1}/{2})…";
    case "stream_truncated":
      return "Réponse interrompue : nouvelle tentative dans {0} s ({1}/{2})…";
    default:
      return "Débit limité par le fournisseur (HTTP 429) : nouvelle tentative dans {0} s ({1}/{2})…";
  }
}

export function reduceEvent(s: ConvState, e: GatewayEvent): ConvState {
  if (e.session_id && e.session_id !== s.liveId) return s;
  const p = obj(e.payload);
  switch (e.type) {
    case "message.start":
      // Une conversation qui repart n'attend plus rien d'un tour coupé.
      return { ...s, running: true, status: "", interrupted: null };
    case "message.delta": {
      const text = str(p.text);
      if (!text) return s;
      const i = lastAssistantOpen(s);
      const it = s.items[i];
      if (i >= 0 && it && it.kind === "assistant") {
        return { ...replaceAt(s, i, { ...it, text: it.text + text }), running: true, status: "" };
      }
      return {
        ...push(s, (id) => ({ kind: "assistant", id, text, reasoning: "", streaming: true, route: s.pendingRoute }), { pendingRoute: undefined }),
        running: true,
        status: "",
      };
    }
    case "reasoning.delta":
    case "message.reasoning":
    case "message.reasoning.delta": {
      const text = str(p.reasoning) || str(p.reasoning_content) || str(p.text) || str(p.content);
      if (!text) return s;
      const i = lastAssistantOpen(s);
      const it = s.items[i];
      if (i >= 0 && it && it.kind === "assistant") {
        return replaceAt(s, i, { ...it, reasoning: it.reasoning + text });
      }
      return push(s, (id) => ({ kind: "assistant", id, text: "", reasoning: text, streaming: true, route: s.pendingRoute }), { pendingRoute: undefined });
    }
    case "status.update":
      // Routage `auto` : palier évalué et effort, affichés discrètement sous la réponse.
      if (str(p.kind) === "routed") {
        const tier = str(p.tier);
        return tier ? { ...s, pendingRoute: { tier, effort: str(p.effort) || undefined, fallback: p.fallback ? true : undefined } } : s;
      }
      // Carte répondue, mais toutes les places du serveur sont prises : le tour reprend dès qu'une se libère.
      if (str(p.kind) === "waiting_slot") {
        return { ...s, running: true, status: tr("Réponse reçue. Le serveur est occupé : la conversation reprend dès qu'une place se libère…") };
      }
      // Le message attend son tour : le nombre de messages servis avant lui, jamais de qui ils sont.
      if (str(p.kind) === "queued") {
        const n = typeof p.ahead === "number" ? p.ahead : 0;
        if (p.own_limit === true) return { ...s, running: true, status: tr("Vous avez atteint votre limite de réponses en même temps : celle-ci commence quand l'une des vôtres se termine.") };
        const status = n === 0 ? tr("Le serveur est occupé : votre message est le prochain.") : n === 1 ? tr("Le serveur est occupé : 1 message avant le vôtre.") : tr("Le serveur est occupé : {0} messages avant le vôtre.", String(n));
        return { ...s, running: true, status };
      }
      if (str(p.kind) === "slot_taken") return { ...s, status: "" };
      // Appel limité par le fournisseur (429), ou échec passager : le serveur attend puis réessaie tout seul.
      if (str(p.kind) !== "rate_limited") return s;
      return {
        ...s,
        running: true,
        status: tr(retryText(str(p.reason)), String(p.retry_in_s ?? ""), String(p.attempt ?? ""), String(p.max ?? "")),
      };
    case "thinking.delta":
      return { ...s, status: str(p.text) };
    case "tool.generating":
      return { ...s, status: tr("prépare {0}…", str(p.name) || tr("un outil")) };
    case "tool.start": {
      const closed = closeAssistant(s);
      return {
        ...push(closed, (id) => ({
          kind: "tool",
          id,
          toolId: str(p.tool_id),
          name: str(p.name),
          context: str(p.context),
          args: p.args,
          status: "running",
        })),
        status: "",
      };
    }
    case "tool.complete": {
      const toolId = str(p.tool_id);
      const i = s.items.findIndex((x) => x.kind === "tool" && x.toolId === toolId);
      const it = s.items[i];
      // Conversation rejointe pendant que l'outil tournait : son début n'est pas passé ici, sa fin le fait apparaître.
      if (i < 0 || !it || it.kind !== "tool") {
        if (!str(p.name)) return s;
        return push(closeAssistant(s), (id) => ({
          kind: "tool",
          id,
          toolId,
          name: str(p.name),
          context: str(p.context),
          args: p.args,
          status: toolFailed(p.result) ? "error" : "ok",
          result: p.result,
          durationS: typeof p.duration_s === "number" ? p.duration_s : undefined,
        }));
      }
      return replaceAt(s, i, {
        ...it,
        status: toolFailed(p.result) ? "error" : "ok",
        result: p.result,
        durationS: typeof p.duration_s === "number" ? p.duration_s : undefined,
      });
    }
    case "message.complete": {
      const text = str(p.text);
      const interrupted = p.status === "interrupted";
      const cut = p.finish_reason === "length" || undefined;
      const final = obj(p.persisted_turn).final_assistant_row_id;
      const rowId = typeof final === "number" ? final : undefined;
      let next = s;
      const i = lastAssistantOpen(next);
      const it = next.items[i];
      if (i >= 0 && it && it.kind === "assistant") {
        // Le texte final du serveur fait foi (le flux peut avoir perdu un morceau).
        next = replaceAt(next, i, {
          ...it,
          text: text !== "" ? text : it.text,
          streaming: false,
          interrupted,
          cut,
          rowId,
        });
      } else if (text.trim() !== "" && !endsWithAssistantText(next, text)) {
        next = push(next, (id) => ({ kind: "assistant", id, text, reasoning: "", streaming: false, interrupted, cut, rowId, route: next.pendingRoute }));
      }
      const u = obj(p.usage);
      return { ...next, running: false, status: "", pendingRoute: undefined, usage: usageOf(u, next.usage) };
    }
    case "error":
      return {
        ...push(closeAssistant(s), (id) => ({
          kind: "note",
          id,
          level: "error",
          text: providerErrorText(str(p.message)) || tr("Erreur du serveur."),
        })),
        running: false,
        status: "",
      };
    case "session.title": {
      const title = str(p.title);
      return title ? { ...s, title } : s;
    }
    case "session.info":
      return applyInfo(s, p);
    case "subagent.start":
    case "subagent.tool":
    case "subagent.complete": {
      const before = s.subagents ?? [];
      const subagents = onSubagentEvent(before, e.type, p, Date.now());
      return subagents === before ? s : { ...s, subagents };
    }
    case "fan_out.update":
      return { ...s, fanRun: readRun(p) ?? s.fanRun };
    case "compare.update": {
      const c = readCompare(p);
      return c ? { ...s, compare: mergeCompare(s.compare, c) } : s;
    }
    case "compare.delta":
      return s.compare ? { ...s, compare: addDelta(s.compare, p) } : s;
    case "compare.closed":
    case "compare.kept":
      return s.compare?.compare_id === p.compare_id ? { ...s, compare: null } : s;
    case "session.usage":
      return { ...s, usage: usageOf(obj(p.usage), s.usage) };
    case "request.cancel": {
      const id = str(p.id);
      return { ...s, cards: s.cards.filter((c) => c.id !== id) };
    }
    default:
      return s;
  }
}

function endsWithAssistantText(s: ConvState, text: string): boolean {
  const last = s.items[s.items.length - 1];
  return !!last && last.kind === "assistant" && last.text.trim() === text.trim();
}

function usageOf(u: Record<string, unknown>, prev: Usage): Usage {
  const max = typeof u.context_max === "number" && u.context_max > 0 ? u.context_max : prev.contextMax;
  return {
    contextMax: max,
    contextUsed: typeof u.context_used === "number" ? u.context_used : prev.contextUsed,
    contextPercent: typeof u.context_percent === "number" ? u.context_percent : prev.contextPercent,
  };
}

function workspaceOf(p: Record<string, unknown>, s: ConvState): Partial<ConvState> {
  const w = obj(p.workspace);
  const pr = obj(p.project);
  const kind = str(w.kind);
  return {
    workspaceName: str(w.name) || s.workspaceName,
    workspaceKind: kind === "shared" || kind === "project" || kind === "profile" || kind === "code" ? kind : s.workspaceKind,
    project: str(pr.id) ? { id: str(pr.id), name: str(pr.name) } : "project" in p ? null : s.project,
  };
}

/** Totaux de session d'un `usage` de `session.info` ; absents tant que rien n'a été compté. */
function totalsOf(u: Record<string, unknown>, prev: Usage): Usage {
  const n = (k: string, old?: number) => (typeof u[k] === "number" ? (u[k] as number) : old);
  return { ...prev, inputTokens: n("input", prev.inputTokens), cachedTokens: n("cache_read", prev.cachedTokens), outputTokens: n("output", prev.outputTokens), calls: n("calls", prev.calls) };
}

function applyInfo(s: ConvState, p: Record<string, unknown>): ConvState {
  return {
    ...s,
    usage: "usage" in p ? totalsOf(obj(p.usage), s.usage) : s.usage,
    model: str(p.model) || s.model,
    yolo: typeof p.yolo === "boolean" ? p.yolo : s.yolo,
    running: typeof p.running === "boolean" ? p.running : s.running,
    profile: str(p.profile_name) || s.profile,
    cwd: str(p.cwd) || s.cwd,
    ...workspaceOf(p, s),
    approvalMode: str(p.approval_mode) || s.approvalMode,
    code: "model" in p ? (p.code ? (p.code as CodeInfo) : null) : s.code,
    // Absent d'une `session.info` complète quand le réglage est coupé.
    planReview: "model" in p ? p.plan_review === true : s.planReview,
    // Absent d'une `session.info` complète quand le mode plan est coupé.
    planMode: "model" in p ? p.plan_mode === true : s.planMode,
    dataLevel: "model" in p ? (p.data_level === "internal" || p.data_level === "confidential" ? p.data_level : undefined) : s.dataLevel,
    fanOut: "model" in p ? p.fan_out === true : s.fanOut,
    reasoningEffort: "reasoning_effort" in p ? str(p.reasoning_effort) : s.reasoningEffort,
    fast: typeof p.fast === "boolean" ? p.fast : s.fast,
  };
}

/** Une requête serveur (approbation, question) devient une carte. */
export function cardOf(req: ServerRequest): Card | null {
  const p = req.params;
  if (req.method === "approval") {
    const choices = Array.isArray(p.choices) ? p.choices.filter((c): c is string => typeof c === "string") : [];
    const rule = obj(p.rule);
    return {
      kind: "approval",
      id: req.id,
      requestId: str(p.request_id) || undefined,
      command: str(p.command),
      description: str(p.description),
      choices: choices.length ? choices : ["once", "deny"],
      timeoutS: typeof p.timeout_s === "number" ? p.timeout_s : undefined,
      ...(str(rule.command) && typeof rule.times === "number" ? { rule: { command: str(rule.command), times: rule.times } } : {}),
    };
  }
  if (req.method === "clarify") {
    const qs = Array.isArray(p.questions) ? p.questions : [];
    // Le plan à valider est une question de qid `plan_review` dont le texte est le plan en JSON.
    const first = obj(qs[0]);
    if (qs.length === 1 && str(first.qid) === REVIEW_QID) {
      const r = parseReviewQuestion(str(first.question));
      if (r) return { kind: "plan", id: req.id, qid: REVIEW_QID, steps: r.steps, first: r.first, total: r.total };
    }
    const questions = qs.map((q, n): ClarifyQuestion => {
      const o = obj(q);
      return {
        qid: str(o.qid) || `q${n}`,
        question: str(o.question),
        choices: Array.isArray(o.choices) ? o.choices.filter((c): c is string => typeof c === "string") : [],
        multi: o.multi_select === true,
      };
    });
    // Le plan du mode plan : la question est « Plan to approve: » suivi du plan en Markdown.
    const only = questions.length === 1 ? questions[0] : undefined;
    if (only?.qid === PLAN_MODE_QID) {
      return { kind: "clarify", id: req.id, questions, plan: only.question.replace(/^Plan to approve:\s*/, "") };
    }
    return { kind: "clarify", id: req.id, questions };
  }
  return null;
}

/** Un message livré par une tâche planifiée : l'en-tête `[Scheduled job « nom » — titre]` posé par le serveur. */
/** Le qid de la carte du plan soumis par `exit_plan_mode`, et la réponse qui lève le mode plan. */
export const PLAN_MODE_QID = "plan_mode";
export const PLAN_APPROVE = "approve";

export const isCronReport = (text: string): boolean => /^\[Scheduled job « .+ » — .*\]\n/.test(text);

/** Les lignes du transcript rendues par `session.resume` (user, assistant, tool). */
export function itemsFromRows(rows: unknown[], firstId: number): { items: Item[]; nextId: number } {
  let id = firstId;
  const items: Item[] = [];
  for (const raw of rows) {
    const r = obj(raw);
    if (r.display_kind === "hidden") continue;
    if (r.role === "user") items.push({ kind: "user", id: id++, text: str(r.text) });
    else if (r.role === "assistant")
      items.push({ kind: "assistant", id: id++, text: str(r.text), reasoning: "", streaming: false, ...(typeof r.row_id === "number" ? { rowId: r.row_id } : {}), ...(r.display_kind === "cut" ? { cut: true } : {}) });
    else if (r.role === "tool")
      items.push({
        kind: "tool",
        id: id++,
        toolId: str(r.tool_call_id),
        name: str(r.name) || "tool",
        context: str(r.context),
        args: r.args,
        status: toolFailed(r.result) ? "error" : "ok",
        result: r.result ?? undefined,
      });
  }
  return { items, nextId: id };
}

/**
 * Le texte en cours d'un tour, sans ce que le transcript montre déjà : le serveur rend tout ce que l'agent a écrit
 * depuis le début du tour, alors que ses étapes finies sont aussi des lignes du transcript.
 */
export function unseenInflight(inflight: string, items: Item[]): string {
  let rest = inflight;
  const from = items.findLastIndex((i) => i.kind === "user") + 1;
  for (const it of items.slice(from)) {
    if (it.kind !== "assistant") continue;
    const said = it.text.trim();
    const left = rest.trimStart();
    if (!said || !left.startsWith(said)) continue;
    rest = left.slice(said.length);
  }
  return rest.trim() === "" ? "" : rest === inflight ? inflight : rest.trimStart();
}

export type SessionRow = {
  id: string;
  title: string | null;
  preview: string;
  last_active: number;
  message_count: number;
  pinned?: boolean;
  archived?: boolean;
  source?: string;
  /** Dépôt d'une session du mode Code. */
  code_repo?: string;
  /** Une réponse que vous n'avez pas encore lue. */
  unread?: boolean;
  profile?: string;
  /** Le dossier de travail de la conversation (son projet, quand il en a un). */
  cwd?: string | null;
};

/** Le serveur refuse un nouveau tour (limite de tours, session occupée…) : on le dit sobrement. */
function rpcMessage(e: unknown): string {
  if (e instanceof RpcError) return e.message;
  return e instanceof Error ? e.message : String(e);
}

export class Conversation {
  private state: ConvState = initialState();
  private listeners = new Set<() => void>();
  private offs: Array<() => void> = [];

  constructor(private readonly gw: Gateway) {}

  /**
   * Numéro de la dernière navigation (ouvrir, créer, vider). Une réponse du serveur qui arrive après une navigation plus
   * récente est jetée : cliquer A puis B montre B, même si A répond en dernier.
   */
  private nav = 0;

  /** Reconnexion immédiate (bouton « Réessayer »). */
  retryNow(): void {
    this.gw.retryNow();
  }

  /** Arrimage au socket ; à appeler une fois, `dispose` défait tout. */
  attach(): void {
    this.listen();
    this.gw.start();
  }

  /**
   * Arrimage à un socket qu'une autre conversation a démarré (la page Oracle) : mêmes écoutes, sans le démarrer ni
   * l'arrêter ; `detach` les retire. Les événements et les cartes des autres sessions sont ignorés.
   */
  attachShared(): void {
    this.listen();
  }

  detach(): void {
    for (const off of this.offs) off();
    this.offs = [];
  }

  private listen(): void {
    this.state = { ...this.state, conn: this.gw.connection };
    this.offs.push(
      this.gw.onState((conn, detail) => {
        const wasOpen = this.state.conn === "open";
        this.set({ ...this.state, conn, connDetail: detail, retryAt: this.gw.retryAt });
        if (conn === "open" && !wasOpen && this.state.storedId) void this.rejoin();
      }),
      this.gw.onEvent((e) => {
        this.set(reduceEvent(this.state, e));
        // Aucun événement ne dit qu'un graphe a bougé : l'outil qui le lance et le tour qui le rapporte le disent.
        const launched = e.type === "tool.complete" && obj(e.payload).name === "workflow";
        if (e.session_id === this.state.liveId && (launched || (e.type === "message.complete" && this.state.workflow))) void this.refreshWorkflow();
        // Une réponse gardée (ici ou dans un autre onglet) est entrée dans la conversation : on la relit.
        if (e.type === "compare.kept" && e.session_id === this.state.liveId) void this.rejoin();
      }),
      this.gw.onRequest((r) => {
        const card = cardOf(r);
        if (!card) return;
        const sid = str(r.params.session_id);
        if (sid && sid !== this.state.liveId) return;
        if (this.state.cards.some((c) => c.id === card.id)) return;
        this.set({ ...this.state, cards: [...this.state.cards, card] });
      }),
    );
  }

  dispose(): void {
    for (const off of this.offs) off();
    this.offs = [];
    this.gw.stop();
  }

  getState = (): ConvState => this.state;

  /** Compte les conversations ouvertes ou quittées : dit si l'une a été demandée depuis un moment donné. */
  get visits(): number {
    return this.nav;
  }

  subscribe = (cb: () => void): (() => void) => {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  };

  private set(next: ConvState): void {
    this.state = next;
    for (const cb of this.listeners) cb();
  }

  note(text: string, level: NoteLevel = "info", cols?: Array<[string, string]>): void {
    this.set(push(this.state, (id) => ({ kind: "note", id, level, text, cols })));
  }

  /** Nouvelle session (profil par défaut ou profil choisi). */
  async create(profile?: string, cwd?: string, fromDraft = false, code?: DraftSettings["code"]): Promise<string> {
    const nav = ++this.nav;
    const params: Record<string, unknown> = { cols: 100, source: "web" };
    if (profile) params.profile = profile;
    if (cwd) params.cwd = cwd;
    if (code) params.code = code.pull ? { repo: code.repo, pull: code.pull, environment: code.environment } : { repo: code.repo, branch: code.branch, environment: code.environment };
    const r = await this.gw.call<{ session_id: string; stored_session_id: string; info?: Record<string, unknown> }>(
      "session.create",
      params,
    );
    if (nav !== this.nav) return r.session_id;
    this.set(
      applyInfo(
        {
          ...initialState(),
          conn: this.state.conn,
          liveId: r.session_id,
          storedId: r.stored_session_id,
          nextId: 1,
          fromDraft,
        },
        obj(r.info),
      ),
    );
    return r.session_id;
  }

  /** Annonce la conversation qui va s'ouvrir dès que le socket sera prêt : l'écran le dit au lieu de rester vide. */
  expect(storedId: string): void {
    if (storedId !== this.state.storedId) this.set({ ...this.state, opening: { storedId, title: "" } });
  }

  /** Rouvre une session stockée et son transcript. Rend faux si une navigation plus récente a pris le pas. */
  async resume(storedId: string, title = ""): Promise<boolean> {
    const nav = ++this.nav;
    if (storedId !== this.state.storedId) this.set({ ...this.state, opening: { storedId, title } });
    let r: Record<string, unknown>;
    try {
      r = await this.gw.call<Record<string, unknown>>("session.resume", {
        session_id: storedId,
        omit_messages: false,
        cols: 100,
        source: "web",
        // Le résultat des outils et l'âge des demandes ouvertes, en plus de la forme commune à toutes les applications.
        details: true,
      });
    } catch (e) {
      if (nav !== this.nav) return false;
      if (this.state.opening) this.set({ ...this.state, opening: null });
      throw e;
    }
    if (nav !== this.nav) return false;
    const rows = Array.isArray(r.messages) ? r.messages : [];
    const { items, nextId } = itemsFromRows(rows, 1);
    let state: ConvState = {
      ...initialState(),
      conn: this.state.conn,
      liveId: str(r.session_id) || null,
      storedId,
      title: title || str(obj(r.info).title),
      items,
      nextId,
    };
    state = applyInfo(state, obj(r.info));
    state = { ...state, running: r.running === true, interrupted: interruptedRun(r.interrupted_run), handedFrom: str(r.handed_from) || undefined };
    const inflight = obj(r.inflight);
    const unseen = r.running === true ? unseenInflight(str(inflight.assistant), items) : "";
    if (unseen) {
      state = push(state, (id) => ({
        kind: "assistant",
        id,
        text: unseen,
        reasoning: "",
        streaming: true,
      }));
    }
    const cards: Card[] = [];
    for (const open of Array.isArray(r.open_requests) ? r.open_requests : []) {
      const o = obj(open);
      const card = cardOf({ id: str(o.id), method: str(o.method), params: obj(o.params) });
      if (card?.kind === "approval" && typeof o.open_for_s === "number") card.openForS = o.open_for_s;
      if (card) cards.push(card);
    }
    this.set({ ...state, cards });
    void this.loadFan(nav);
    void this.loadCompare(nav);
    void this.loadWorkflow(nav);
    void this.loadSubagents(nav);
    return true;
  }

  /** Une dispersion en cours ailleurs (autre onglet, page rechargée) réapparaît ; une dispersion finie, non. */
  private async loadFan(nav: number): Promise<void> {
    const r = await this.call<{ runs?: unknown[] }>("fan_out.list").catch(() => null);
    const run = readRun(r?.runs?.[0]);
    if (nav === this.nav && run && fanActive(run) && !this.state.fanRun) this.set({ ...this.state, fanRun: run });
  }

  /** Les sous-agents de la conversation, ceux qui travaillent comme les récents. */
  private async loadSubagents(nav: number): Promise<void> {
    const r = await this.call<{ tasks?: unknown[] }>("subagent.tasks").catch(() => null);
    const read = (r?.tasks ?? []).map(readTask).filter((t) => t !== null);
    if (nav === this.nav && read.length > 0) this.set({ ...this.state, subagents: mergeTasks(this.state.subagents ?? [], read) });
  }

  /** Ce que le serveur dit d'un sous-agent que l'on suit : sa fin, si son événement s'est perdu. */
  sawSubagent(task: SubTask): void {
    const known = this.state.subagents?.find((t) => t.id === task.id);
    if (known?.status === "running" && task.status !== "running") this.set({ ...this.state, subagents: mergeTasks(this.state.subagents ?? [], [task]) });
  }

  /** Un graphe inachevé (en cours, coupé, en échec) réapparaît ; un graphe fini, non. */
  private async loadWorkflow(nav: number): Promise<void> {
    const r = await this.call<{ runs?: unknown[] }>("workflow.list").catch(() => null);
    const run = readWorkflow(r?.runs?.[0]);
    if (nav === this.nav && run && run.status !== "completed") this.set({ ...this.state, workflow: run });
  }

  /** L'état du dernier graphe : après son lancement, et tant qu'il tourne. */
  async refreshWorkflow(): Promise<void> {
    const { liveId } = this.state;
    if (!liveId) return;
    const r = await this.gw.call<{ runs?: unknown[] }>("workflow.list", { session_id: liveId }).catch(() => null);
    const run = readWorkflow(r?.runs?.[0]);
    if (run && this.state.liveId === liveId) this.set({ ...this.state, workflow: run });
  }

  /** Les passages du graphe affiché, redémarrages compris. */
  async workflowPassages(run: string): Promise<Passage[]> {
    const { liveId } = this.state;
    if (!liveId) return [];
    const r = await this.gw.call<{ timeline?: unknown }>("trace.timeline", { session_id: liveId, id: run }).catch(() => null);
    return readPassages(r?.timeline, run);
  }

  async cancelWorkflow(): Promise<void> {
    const { liveId, workflow } = this.state;
    if (!liveId || !workflow) return;
    await this.gw.call("workflow.cancel", { session_id: liveId, run_id: workflow.run_id }).catch((e) => this.note(rpcMessage(e), "error"));
    await this.refreshWorkflow();
  }

  /** Ce qui n'a pas abouti repart, avec les mêmes demandes d'accord. */
  async resumeWorkflow(): Promise<void> {
    const { liveId, workflow } = this.state;
    if (!liveId || !workflow) return;
    try {
      await this.gw.call("workflow.resume", { session_id: liveId, run_id: workflow.run_id });
    } catch (e) {
      this.note(tr("Reprise refusée : {0}", rpcMessage(e)), "error");
    }
    await this.refreshWorkflow();
  }

  closeWorkflow(): void {
    this.set({ ...this.state, workflow: null });
  }

  /** Une comparaison en attente réapparaît (page rechargée, autre onglet). */
  private async loadCompare(nav: number): Promise<void> {
    const r = await this.call<{ compare?: unknown }>("compare.get").catch(() => null);
    const c = readCompare(r?.compare);
    if (nav === this.nav && c) this.set({ ...this.state, compare: mergeCompare(this.state.compare, c) });
  }

  /** Pose `text` à plusieurs modèles : leurs réponses arrivent côte à côte, la conversation ne change pas. */
  async compareModels(text: string, models: string[]): Promise<void> {
    const liveId = await this.ensure();
    const c = readCompare(await this.gw.call("compare.start", { session_id: liveId, text, models }));
    if (c && this.state.liveId === liveId) this.set({ ...this.state, compare: mergeCompare(this.state.compare, c) });
  }

  /** Garde la réponse `index` : elle entre dans la conversation, qui continue avec son modèle (`compare.kept` relit le tout). */
  async keepAnswer(index: number): Promise<void> {
    const c = this.state.compare;
    if (c) await this.call("compare.keep", { compare_id: c.compare_id, index });
  }

  async closeCompare(): Promise<void> {
    const c = this.state.compare;
    if (!c) return;
    await this.call("compare.close", { compare_id: c.compare_id });
    if (this.state.compare?.compare_id === c.compare_id) this.set({ ...this.state, compare: null });
  }

  closeFan(): void {
    this.set({ ...this.state, fanRun: null });
  }

  /** Reconnexion du socket : on se rebranche à la session ouverte (le tour a pu continuer sans nous). */
  private async rejoin(): Promise<void> {
    const { storedId, title } = this.state;
    if (!storedId) return;
    try {
      await this.resume(storedId, title);
    } catch (e) {
      this.note(tr("Reconnexion à la session impossible : {0}", rpcMessage(e)), "error");
    }
  }

  reset(): void {
    this.nav++;
    this.set({ ...initialState(), conn: this.state.conn });
  }

  /** Envoie un message (ou le glisse dans le tour en cours : le serveur décide, `steered`/`queued`). */
  /** Envoie un message. Rend `false` si le serveur ne l'a pas pris (l'erreur est alors notée dans le fil). */
  async send(text: string): Promise<boolean> {
    const trimmed = text.trim();
    if (!trimmed) return true;
    // La session visée est celle de l'envoi : si la personne ouvre une autre conversation entre-temps, le message (et
    // son éventuelle erreur) ne se retrouve pas dans celle-ci.
    const liveId = await this.ensure();
    if (this.state.liveId === liveId) this.set(push({ ...this.state, running: true, interrupted: null }, (id) => ({ kind: "user", id, text: trimmed })));
    try {
      const sent = await this.gw.call<{ status?: string }>("prompt.submit", { session_id: liveId, text: trimmed });
      if (sent?.status === "held" && this.state.liveId === liveId) {
        this.set({
          ...push(this.state, (id) => ({ kind: "note", id, level: "info", text: tr("neo redémarre bientôt : ce message sera traité ensuite.") })),
          running: false,
        });
      }
      return true;
    } catch (e) {
      if (this.state.liveId !== liveId) return false;
      this.set({
        ...push(this.state, (id) => ({ kind: "note", id, level: "error", text: rpcMessage(e) })),
        running: false,
      });
      return false;
    }
  }

  /**
   * Revient à l'écran vide d'une nouvelle conversation, sans ouvrir de session : la personne règle le profil, le
   * projet, le modèle… dans la barre, et la session s'ouvre au premier message (voir `ensure`).
   */
  startDraft(draft: DraftSettings = {}): void {
    this.nav++;
    this.set({ ...initialState(), conn: this.state.conn, connDetail: this.state.connDetail, retryAt: this.state.retryAt, draft });
  }

  /**
   * Retient des réglages pour la session à venir (profil, modèle, effort, mode…). Sans effet une fois la session
   * ouverte : les réglages passent alors directement par `config.set`.
   */
  setPlanMode(on: boolean): void {
    this.set({ ...this.state, planMode: on });
  }

  setDraft(patch: DraftSettings): void {
    if (this.state.liveId) return;
    this.set({ ...this.state, draft: mergeDraft(this.state.draft, patch) });
  }

  /**
   * Ouvre une session si aucune ne l'est (les sessions vides ne sont pas conservées par le serveur), avec le profil
   * et les réglages choisis au préalable. Deux appels simultanés n'ouvrent qu'une session. Rend la session vivante.
   */
  ensure(): Promise<string> {
    // Une session qui s'ouvre n'est prête qu'une fois ses réglages posés : le message attend le bon modèle.
    if (this.pending && this.pending.nav === this.nav) return this.pending.p;
    if (this.state.liveId) return Promise.resolve(this.state.liveId);
    // Un écran vidé depuis (« Nouvelle conversation » pendant une ouverture) ouvre SA session, pas la précédente.
    const p = this.open().finally(() => {
      if (this.pending?.p === p) this.pending = null;
    });
    this.pending = { p, nav: this.nav };
    return p;
  }

  private pending: { p: Promise<string>; nav: number } | null = null;

  private async open(): Promise<string> {
    const draft = this.state.draft;
    const liveId = await this.create(draft.profile, draft.project?.cwd, true, draft.code);
    // Les réglages visent la session ouverte ici, même si la personne est déjà passée à une autre conversation.
    const here = () => this.state.liveId === liveId;
    const refused = (text: string) => here() && this.note(text, "error");
    if (draft.workspace) {
      try {
        await this.gw.call("session.workspace.use", { session_id: liveId, name: draft.workspace });
        if (here()) this.set({ ...this.state, workspaceName: draft.workspace, workspaceKind: "shared" });
      } catch (e) {
        refused(tr("Workspace « {0} » non utilisé : {1}", draft.workspace, rpcMessage(e)));
      }
    }
    for (const c of draftCalls(draft)) {
      try {
        const r = await this.gw.call<{ supported?: boolean; value?: string }>("config.set", { session_id: liveId, key: c.key, value: c.value });
        if (c.key === "model" && here()) this.set({ ...this.state, model: r.value ?? c.value });
        if (c.key === "fast" && c.value === "fast" && r.supported === false && here())
          this.note(tr("Ce modèle n'a pas de mode rapide : déclarez `fast_tier` dans son entrée de `models` (config.yaml)."), "info");
      } catch (e) {
        refused(tr("Réglage « {0} » non appliqué : {1}", c.key, rpcMessage(e)));
      }
    }
    return liveId;
  }

  /** Appel RPC brut sur la conversation en cours (`model.options`, `commands.catalog`…). */
  call<T = Record<string, unknown>>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    return this.gw.call<T>(method, { ...(this.state.liveId ? { session_id: this.state.liveId } : {}), ...params });
  }

  async interrupt(): Promise<void> {
    if (!this.state.liveId) return;
    try {
      await this.gw.call("session.interrupt", { session_id: this.state.liveId });
    } catch (e) {
      this.note(rpcMessage(e), "error");
    }
  }

  async rename(title: string): Promise<void> {
    await this.ensure();
    if (!this.state.liveId) return;
    const r = await this.gw.call<{ title?: string }>("session.title", {
      session_id: this.state.liveId,
      title,
    });
    this.set({ ...this.state, title: r.title ?? title });
  }

  async setYolo(on: boolean): Promise<void> {
    await this.ensure();
    await this.gw.call("config.set", { session_id: this.state.liveId, key: "yolo", value: on ? "1" : "0" });
    this.set({ ...this.state, yolo: on });
  }

  async setModel(spec: string): Promise<string> {
    await this.ensure();
    const r = await this.gw.call<{ value?: string }>("config.set", {
      session_id: this.state.liveId,
      key: "model",
      value: spec,
    });
    const model = r.value ?? spec;
    this.set({ ...this.state, model });
    return model;
  }

  /** Retire le dernier tour (message et réponse) puis recharge le transcript. Faux si une autre conversation est ouverte depuis. */
  async undo(): Promise<boolean> {
    const { liveId, storedId, title } = this.state;
    if (!liveId || !storedId) return false;
    const r = await this.gw.call<{ removed?: number }>("session.undo", { session_id: liveId });
    if (this.state.storedId !== storedId || !(await this.resume(storedId, title))) return false;
    this.note(tr("dernier tour retiré ({0} message(s))", r.removed ?? 0));
    return true;
  }

  /** Refait le dernier échange : le retire, puis renvoie le même message (jamais en double dans l'historique). */
  async redo(text: string): Promise<void> {
    if (await this.undo()) await this.send(text);
  }

  /** Copie la session dans une nouvelle et s'y place ; rend l'identifiant stocké de la copie. */
  async branch(): Promise<string> {
    if (!this.state.liveId) throw new Error(tr("Pas de session ouverte."));
    return this.openBranch({ session_id: this.state.liveId });
  }

  /** Demande la copie, avec ses propres fichiers, s'y place et dit ce qui n'a pas pu être copié. */
  private async openBranch(params: { session_id: string; count?: number }): Promise<string> {
    const { storedId } = this.state;
    const r = await this.gw.call<{ stored_session_id: string; title?: string; workspace?: BranchFiles | null }>("session.branch", { ...params, workspace: true }, BRANCH_TIMEOUT_MS);
    // Une autre conversation ouverte pendant la copie : on y reste, la copie est dans la liste.
    if (this.state.storedId !== storedId) return r.stored_session_id;
    if (await this.resume(r.stored_session_id, r.title ?? "")) for (const n of branchNotes(r.workspace)) this.note(n);
    return r.stored_session_id;
  }

  /**
   * Bifurque à partir de la `ordinal`-ième réponse de l'assistant : la nouvelle session garde les messages jusque-là.
   * Le rang est vérifié sur le texte (jamais de coupe au mauvais endroit).
   */
  async branchFromAnswer(ordinal: number, text: string): Promise<void> {
    const { storedId, liveId } = this.state;
    if (!storedId || !liveId) throw new Error(tr("Pas de session ouverte."));
    // Les messages bruts du serveur, page par page (le serveur borne la taille d'une page).
    const rows: StoredRow[] = [];
    for (let offset = 0, page = 0; page < 40; page++) {
      const r = await apiJson<{ messages?: StoredRow[]; pagination?: { limit?: number; returned?: number } }>(
        `/api/sessions/${encodeURIComponent(storedId)}/messages?limit=500&offset=${offset}`,
      );
      const got = Array.isArray(r.messages) ? r.messages : [];
      rows.push(...got);
      const asked = r.pagination?.limit ?? 500;
      if (got.length === 0 || got.length < asked) break;
      offset += got.length;
    }
    const count = branchCount(rows, ordinal, text);
    if (count == null) throw new Error(tr("Impossible de repérer ce message dans la session."));
    await this.openBranch({ session_id: liveId, count });
  }

  /** Compresse l'historique (le serveur résume les messages anciens). */
  async compress(): Promise<string> {
    const { liveId, storedId } = this.state;
    if (!liveId) throw new Error(tr("Pas de session ouverte."));
    const r = await this.gw.call<{ status?: string; message?: string }>("session.compress", { session_id: liveId }, COMPRESS_TIMEOUT_MS);
    if (this.state.storedId && this.state.storedId === storedId) await this.resume(this.state.storedId, this.state.title);
    return r.message ?? r.status ?? "ok";
  }

  /** Relecture à la demande : ce qui vaut d'être retenu va en mémoire, une procédure réutilisable devient un skill. Rend un résumé. */
  async learn(): Promise<string> {
    const { liveId, storedId } = this.state;
    if (!liveId) throw new Error(tr("Pas de session ouverte."));
    const r = await this.gw.call<LearnResult>("session.learn", { session_id: liveId });
    if (this.state.storedId && this.state.storedId === storedId) await this.resume(this.state.storedId, this.state.title);
    return learnSummary(r);
  }

  /** La personne a vérifié un appel au résultat inconnu : il a eu lieu, ou non. */
  async reconcileRun(step: number, happened: boolean): Promise<void> {
    const { liveId, interrupted: run } = this.state;
    if (!liveId || !run) return;
    try {
      await this.gw.call("run.reconcile", { session_id: liveId, run_id: run.run_id, step, happened });
      const r = await this.gw.call<{ runs?: unknown[] }>("run.list", { session_id: liveId });
      if (this.state.liveId === liveId) this.set({ ...this.state, interrupted: interruptedRun(r.runs?.[0]) });
    } catch (e) {
      this.note(tr("Réponse refusée : {0}", rpcMessage(e)), "error");
    }
  }

  /** Reprend le tour coupé : un tour ordinaire de la conversation, avec les mêmes demandes d'accord. */
  async resumeRun(): Promise<void> {
    const { liveId, interrupted: run } = this.state;
    if (!liveId || !run) return;
    this.set({ ...this.state, running: true, interrupted: null });
    try {
      await this.gw.call("run.resume", { session_id: liveId, run_id: run.run_id });
    } catch (e) {
      if (this.state.liveId !== liveId) return;
      this.set({ ...this.state, running: false, interrupted: run });
      this.note(tr("Reprise refusée : {0}", rpcMessage(e)), "error");
    }
  }

  async abandonRun(): Promise<void> {
    const { liveId, interrupted: run } = this.state;
    if (!liveId || !run) return;
    this.set({ ...this.state, interrupted: null });
    try {
      await this.gw.call("run.abandon", { session_id: liveId, run_id: run.run_id });
    } catch (e) {
      if (this.state.liveId !== liveId) return;
      this.set({ ...this.state, interrupted: run });
      this.note(tr("Réponse refusée : {0}", rpcMessage(e)), "error");
    }
  }

  /** Réponse à une carte d'approbation (`once` | `session` | `always` | `deny`, ou `rule` : accepter et ne plus demander). */
  async approve(card: ApprovalCard, choice: string): Promise<void> {
    this.set({ ...this.state, cards: this.state.cards.filter((c) => c.id !== card.id) });
    if (!this.state.liveId) return;
    try {
      await this.gw.call("approval.respond", {
        session_id: this.state.liveId,
        choice,
        ...(card.requestId ? { request_id: card.requestId } : {}),
      });
    } catch (e) {
      this.note(tr("Réponse à l'approbation refusée : {0}", rpcMessage(e)), "error");
    }
  }

  /** Réponse à la carte de validation du plan : accepter, modifier (la liste éditée) ou refuser (commentaire facultatif). */
  async answerPlan(card: PlanReviewCard, verdict: Verdict): Promise<void> {
    this.set({ ...this.state, cards: this.state.cards.filter((c) => c.id !== card.id) });
    try {
      await this.gw.call("clarify.lock", { request_id: card.id, question_id: card.qid, answer: buildAnswer(verdict) });
    } catch (e) {
      this.note(tr("Réponse refusée : {0}", rpcMessage(e)), "error");
    }
  }

  /** Réponses à une question `clarify` : une par `qid`. */
  async answer(card: ClarifyCard, answers: Record<string, string>): Promise<void> {
    this.set({ ...this.state, cards: this.state.cards.filter((c) => c.id !== card.id) });
    for (const q of card.questions) {
      const answer = answers[q.qid] ?? "";
      try {
        await this.gw.call("clarify.lock", { request_id: card.id, question_id: q.qid, answer });
      } catch (e) {
        this.note(tr("Réponse refusée : {0}", rpcMessage(e)), "error");
        return;
      }
    }
    // Approuver le plan lève le mode plan côté serveur ; l'état local le suit sans attendre `session.info`.
    if (card.plan !== undefined && answers[PLAN_MODE_QID] === PLAN_APPROVE) this.set({ ...this.state, planMode: false });
  }
}

export type LearnResult = {
  skills_created?: number;
  skills_changed?: number;
  remembered?: string[];
  skills?: { name: string; description?: string }[];
  notes?: string[];
};

/** Ce que la relecture a écrit, en une ou deux phrases (français de l'interface). */
export function learnSummary(r: LearnResult): string {
  const parts: string[] = [];
  const mem = r.remembered ?? [];
  if (mem.length) parts.push(tr("{0} note(s) ajoutée(s) à la mémoire", mem.length));
  const made = r.skills ?? [];
  if (made.length) parts.push(tr("skill créé : {0}", made.map((s) => s.name).join(", ")));
  else if ((r.skills_changed ?? 0) > 0) parts.push(tr("{0} skill(s) amélioré(s)", r.skills_changed ?? 0));
  if (parts.length) return parts.join("\u00a0; ");
  return (r.notes ?? []).length ? tr("Relecture impossible : {0}", (r.notes ?? []).join("\u00a0; ")) : tr("Rien de nouveau à retenir ou à transformer en skill.");
}
