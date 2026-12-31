import { tr } from "@/lib/i18n";
// Oracle : l'assistant qui pilote Neo (REST /api/oracle, crates/server/src/rest/oracle.rs ; docs/oracle.md).

import { apiJson } from "./api";

export type OracleSettings = {
  enabled: boolean;
  /** L'agent d'Oracle (sa conversation). */
  profile: string;
  /** L'agent de travail : les projets et les sessions qu'Oracle consulte et ouvre. */
  work_profile: string;
  ask_first: boolean;
  continue_sessions: boolean;
  archive_done: boolean;
  daily_reset: boolean;
  brief_time: string;
  night_time: string;
  timezone: string;
  max_rounds: number;
  /** Oracle dépose des brouillons dans la boîte mail ; il n'envoie jamais rien. */
  mail_drafts: boolean;
};

export type WorkStatus = "running" | "waiting" | "answered" | "failed" | "taken_over" | "done";

export type OracleWork = {
  id: number;
  session_id: string;
  title: string;
  project: string | null;
  status: WorkStatus;
  created: boolean;
  rounds: number;
  report: string | null;
  created_at: number;
  updated_at: number;
  closed_at: number | null;
  active: boolean;
};

/** Ce qu'Oracle lit de la journée : jamais une adresse ni un mot de passe ici. */
export type OracleSources = { calendars: { id: string; name: string }[]; mail: { host: string; port: number; user: string } | null };

export type OracleStatus = {
  settings: OracleSettings;
  sources: OracleSources;
  session_id: string | null;
  running: boolean;
  work: OracleWork[];
  notes: string;
  notes_updated_at: number | null;
  last_brief_day: string;
  last_night_day: string;
  pending_reports: number;
  /** La conversation n'a pas pu être ouverte (agent impossible à créer ou disparu). */
  error?: string;
};

const j = { "Content-Type": "application/json" };

export const oracleStatus = (closed = false) => apiJson<OracleStatus>(`/api/oracle${closed ? "?closed=1" : ""}`);
export const saveOracleSettings = (patch: Partial<OracleSettings>) =>
  apiJson<{ settings: OracleSettings }>("/api/oracle/settings", { method: "PUT", headers: j, body: JSON.stringify(patch) });
const SOURCES = "/api/oracle/settings";
export const addCalendar = (name: string, url: string) =>
  apiJson<{ events: number }>(`${SOURCES}/calendars`, { method: "POST", headers: j, body: JSON.stringify({ name, url }) });
export const removeCalendar = (id: string) => apiJson(`${SOURCES}/calendars/${encodeURIComponent(id)}`, { method: "DELETE" });
export const setMail = (m: { host: string; user: string; password: string }) =>
  apiJson<{ unread: number }>(`${SOURCES}/mail`, { method: "PUT", headers: j, body: JSON.stringify({ ...splitHost(m.host), user: m.user, password: m.password }) });
export const removeMail = () => apiJson(`${SOURCES}/mail`, { method: "DELETE" });

/** `imap.exemple.fr:1993` : le port est facultatif (993). */
export function splitHost(raw: string): { host: string; port?: number } {
  const m = /^(.*?):(\d{1,5})$/.exec(raw.trim());
  return m ? { host: m[1]!, port: Number(m[2]) } : { host: raw.trim() };
}

const IMAP: Record<string, string> = {
  "gmail.com": "imap.gmail.com",
  "googlemail.com": "imap.gmail.com",
  "icloud.com": "imap.mail.me.com",
  "me.com": "imap.mail.me.com",
  "mac.com": "imap.mail.me.com",
  "yahoo.com": "imap.mail.yahoo.com",
  "yahoo.fr": "imap.mail.yahoo.com",
  "orange.fr": "imap.orange.fr",
  "wanadoo.fr": "imap.orange.fr",
  "free.fr": "imap.free.fr",
  "laposte.net": "imap.laposte.net",
  "sfr.fr": "imap.sfr.fr",
  "fastmail.com": "imap.fastmail.com",
};
/** Le serveur d'une adresse : connu, sinon le nom le plus courant (à corriger). */
export function imapHost(address: string): string {
  const domain = /@([^@\s]+\.[^@\s]+)$/.exec(address.trim())?.[1]?.toLowerCase();
  return domain ? (IMAP[domain] ?? `imap.${domain}`) : "";
}

/** Le refus d'une source, dans la langue de la page ; les mots du serveur de messagerie restent les siens. */
export function sourceError(e: unknown): string {
  const m = e instanceof Error ? e.message : String(e);
  if (m.includes("does not return a calendar")) return tr("Cette adresse ne donne pas un agenda : prenez l'adresse au format iCal (.ics).");
  if (m.includes("must start with https") || m.includes("not an address")) return tr("L'adresse d'un agenda commence par https:// ou webcal://.");
  if (m.includes("calendar cannot be reached") || m.includes("cannot reach")) return tr("Le serveur ne répond pas : vérifiez l'adresse.");
  if (m.includes("calendar answers HTTP")) return tr("L'agenda a répondu {0} : l'adresse a peut-être été renouvelée.", m.replace(/^.*HTTP /, "HTTP "));
  if (m.includes("secure connection")) return tr("Pas de connexion sécurisée (TLS) à cette adresse.");
  if (m.includes("mail server refuses: ")) return tr("La boîte refuse : {0}", m.split("refuses: ")[1]!);
  if (m.includes("no Drafts folder")) return tr("Cette boîte n'a pas de dossier de brouillons.");
  if (m.includes("no key configured")) return tr("Le coffre de ce serveur n'a pas de clé (vault.key_file) : il ne peut rien garder.");
  if (m.includes("too long to answer")) return tr("Le serveur met trop de temps à répondre.");
  return m;
}

export const newOracleConversation = () => apiJson<{ session_id: string }>("/api/oracle/conversation", { method: "POST" });
export const oracleBrief = () => apiJson<{ session_id: string }>("/api/oracle/brief", { method: "POST" });
export const oracleNight = () => apiJson<{ session_id: string }>("/api/oracle/night", { method: "POST" });
export const closeOracleWork = (id: number) =>
  apiJson<{ session_archived: boolean }>(`/api/oracle/work/${id}/close`, { method: "POST" });
export const saveOracleNotes = (text: string) =>
  apiJson("/api/oracle/notes", { method: "PUT", headers: j, body: JSON.stringify({ text }) });

export const STATUS_LABEL: Record<WorkStatus, string> = {
  running: tr("en cours"),
  waiting: tr("attend votre décision"),
  answered: tr("a répondu"),
  failed: tr("a échoué"),
  taken_over: tr("reprise par vous"),
  done: tr("terminé"),
};

/** Les trois colonnes du panneau Travail, dans l'ordre d'affichage. */
export function workGroups(work: OracleWork[]): Array<{ key: string; label: string; items: OracleWork[] }> {
  const open = work.filter((w) => w.status !== "done");
  return [
    { key: "waiting", label: tr("Attend votre décision"), items: open.filter((w) => w.status === "waiting") },
    { key: "running", label: tr("En cours"), items: open.filter((w) => w.status === "running") },
    { key: "answered", label: tr("Répondu"), items: open.filter((w) => w.status !== "waiting" && w.status !== "running") },
  ];
}

export type ReportHead = { n: number; title: string; status: string };

// Le serveur écrit en anglais ; les messages plus anciens d'une conversation sont en français.
const REPORT = /^\[(?:Report|Rapport) #(\d+) — (?:“|« )(.*?)(?:”| ») — ([^\]]+)\]/;
const BRIEF = /^\[(?:Morning brief|Brief du matin) — ([^\]]+)\]/;
const reportStatus = (s: string) => (s === "answered" ? tr("a répondu") : s === "failed" ? tr("a échoué") : s);

/**
 * Un message `user` posé par Oracle lui-même : rapports de sessions (un ou plusieurs, séparés par `---`) ou demande de
 * brief. `null` : un message de la personne.
 */
export function systemMessage(text: string): { kind: "reports"; heads: ReportHead[] } | { kind: "brief"; day: string } | null {
  const b = BRIEF.exec(text);
  if (b) return { kind: "brief", day: b[1]! };
  if (!REPORT.test(text)) return null;
  const heads: ReportHead[] = [];
  for (const part of text.split(/\n\n---\n\n/)) {
    const m = REPORT.exec(part);
    if (m) heads.push({ n: Number(m[1]), title: m[2]!, status: m[3]! });
  }
  return { kind: "reports", heads };
}

/** Résumé d'une ligne d'un rapport : « Rapport #3 · Article 3 · a répondu » (plusieurs : « 2 rapports · … »). */
export function reportSummary(heads: ReportHead[]): string {
  if (heads.length === 1) {
    const h = heads[0]!;
    return tr("Rapport #{0} · {1} · {2}", h.n, h.title, reportStatus(h.status));
  }
  return tr("{0} rapports · {1}", heads.length, heads.map((h) => h.title).join(", "));
}

/** Début lisible d'un rapport pour une carte (sans lignes vides, borné). */
export function excerpt(text: string | null, max = 160): string {
  if (!text) return "";
  // Le rapport est du Markdown : la carte n'en garde que le texte (ni emphase, ni code, ni titres, ni liens).
  const flat = text
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/[*_`#>]+/g, "")
    .replace(/\s+/g, " ")
    .trim();
  return flat.length > max ? `${flat.slice(0, max - 1).trimEnd()}…` : flat;
}
