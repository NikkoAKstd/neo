import { intlLocale, tr } from "@/lib/i18n";
// Tâches planifiées : REST /api/cron/* (crates/server/src/rest/cron.rs).

import { apiJson } from "./api";
import type { Owned } from "./taskOwner";
import { readSchedule, writeSchedule } from "./scheduleBuilder";

export type CronJob = Owned & {
  id: string;
  name: string;
  prompt: string | null;
  schedule_display: string;
  schedule: { kind: string; display?: string; expr?: string; minutes?: number };
  enabled: boolean;
  state: string; // scheduled | paused | completed | running…
  next_run_at: string | null;
  last_run_at: string | null;
  last_status: string | null;
  last_error: string | null;
  /** Why the result of the last run did not reach Slack. */
  last_delivery_error?: string | null;
  deliver: string;
  /** Fuseau dans lequel la planification se lit (IANA). */
  timezone?: string;
  /** Le planificateur du serveur tourne (`cron.enabled`) : sinon rien ne part tout seul. */
  scheduler_enabled?: boolean;
  /** Profil dont la tâche exécute les tours. */
  profile?: string;
  /** Workspace partagé où ses exécutions travaillent (absent : l'espace privé du profil). */
  workspace?: string;
  paused_reason?: string | null;
  /** Une adresse déclenche cette tâche (webhook entrant). */
  webhook?: boolean;
  /** Exécution en cours (null si aucune). */
  live_execution?: unknown | null;
};
export type CronRun = { id: string; title?: string | null; preview?: string; last_active?: number; started_at?: number; message_count?: number };
export type Target = { id: string; name: string };

const j = { "Content-Type": "application/json" };

export const listJobs = () => apiJson<CronJob[]>("/api/cron/jobs?details=1");
export const deliveryTargets = async () => (await apiJson<{ targets: Target[] }>("/api/cron/delivery-targets")).targets;
export const createJob = (b: { name: string; prompt: string; schedule: string; deliver: string; workspace?: string; timezone?: string }) =>
  apiJson<CronJob>("/api/cron/jobs", { method: "POST", headers: j, body: JSON.stringify(b) });
/** `workspace` : le nom d'un workspace partagé, ou "" pour revenir à l'espace privé du profil. */
export const updateJob = (id: string, updates: Partial<{ name: string; prompt: string; schedule: string; deliver: string; workspace: string; timezone: string }>) =>
  apiJson<CronJob>(`/api/cron/jobs/${encodeURIComponent(id)}`, { method: "PUT", headers: j, body: JSON.stringify({ updates }) });
export const deleteJob = (id: string) => apiJson(`/api/cron/jobs/${encodeURIComponent(id)}`, { method: "DELETE" });
export const jobAction = (id: string, action: "pause" | "resume" | "trigger") =>
  apiJson<CronJob>(`/api/cron/jobs/${encodeURIComponent(id)}/${action}`, { method: "POST", headers: j, body: "{}" });
/** Arrête l'exécution en cours d'une tâche ; `cancelled: false` si aucune ne tournait. */
export const cancelJobRun = (id: string) =>
  apiJson<{ ok: boolean; cancelled: boolean }>(`/api/cron/jobs/${encodeURIComponent(id)}/cancel`, { method: "POST", headers: j, body: "{}" });
export const jobRuns = async (id: string) =>
  (await apiJson<{ runs: CronRun[] }>(`/api/cron/jobs/${encodeURIComponent(id)}/runs?limit=20`)).runs;

/** Date ISO du serveur (dans le fuseau du job) → texte court local. */
export function when(iso: string | null): string {
  if (!iso) return "—";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString(intlLocale(), { dateStyle: "short", timeStyle: "short" });
}

/** Le fuseau du navigateur : celui dans lequel la personne pense ses horaires. */
export const localZone = (): string => {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "";
  } catch {
    return "";
  }
};

/** Le décalage affiché d'un fuseau à un instant (`GMT+1`) ; "" si le navigateur ne le connaît pas. */
const offsetOf = (zone: string, at: Date): string => {
  try {
    return new Intl.DateTimeFormat("en-GB", { timeZone: zone, timeZoneName: "longOffset" }).formatToParts(at).find((p) => p.type === "timeZoneName")?.value ?? "";
  } catch {
    return "";
  }
};

/** Le fuseau à préciser à côté d'un horaire : celui de la tâche, quand l'heure n'y est pas la même qu'ici ; sinon "". */
export function foreignZone(zone: string | undefined, here = localZone(), at = new Date()): string {
  if (!zone || !here || zone === here) return "";
  return offsetOf(zone, at) === offsetOf(here, at) ? "" : zone;
}

/** Le nom affiché d'un fuseau : « Etc/UTC » se lit UTC. */
export const zoneName = (zone: string): string => zone.replace(/^Etc\//, "");

/** Un horaire dépend-il d'un fuseau ? « every 30m » et « in 2h » non, une heure du jour oui. */
export const hasClockTime = (schedule: string): boolean => schedule !== "webhook" && !/^\s*(?:every\s+|in\s+)?\d+\s*(?:m|h|d|min|mins|minutes?|hours?|days?)\s*$/i.test(schedule);

/** Le nom d'un jour de la semaine (0 = dimanche). */
export const dayName = (d: number, style: "long" | "short" = "long"): string => new Date(2026, 1, 1 + d).toLocaleDateString(intlLocale(), { weekday: style });

/** « 30 8 * * * » → « Chaque jour à 08:30 » ; ce qui n'est pas reconnu reste tel quel (l'expression brute fait foi). */
export function describeSchedule(display: string): string {
  const d = readSchedule(display);
  if (d.repeat === "webhook") return tr("À l'appel de son adresse");
  if (d.repeat === "once") {
    const at = new Date(d.at);
    if (!Number.isNaN(at.getTime())) return tr("Une fois, le {0}", at.toLocaleString(intlLocale(), { dateStyle: "long", timeStyle: "short" }));
  }
  if (d.repeat === "monthly") return tr("Le {0} de chaque mois à {1}", d.monthDay, d.time);
  if (d.repeat === "minutes") return d.n === 1 ? tr("Chaque minute") : tr("Toutes les {0} {1}", d.n, tr("minutes"));
  if (d.repeat === "hours") return d.n === 1 ? tr("Chaque heure") : d.n === 24 ? tr("Toutes les {0} {1}", d.n, tr("heures")) : d.n % 24 === 0 ? tr("Tous les {0} jours", d.n / 24) : tr("Toutes les {0} {1}", d.n, tr("heures"));
  if (d.repeat === "weekly" && d.days.length > 1 && writeSchedule(d).split(" ")[4] !== "1-5") {
    return tr("{0} à {1}", tr("Chaque {0}", d.days.map((x) => dayName(x)).join(", ")), d.time);
  }
  const m = /^\s*(\d{1,2})\s+(\d{1,2})\s+\*\s+\*\s+(\*|[0-6](?:[-,][0-6])*)\s*$/.exec(display);
  if (m) {
    const at = `${m[2]!.padStart(2, "0")}:${m[1]!.padStart(2, "0")}`;
    const days: Record<string, string> = { "*": tr("Chaque jour"), "1-5": tr("Du lundi au vendredi"), "0": tr("Chaque dimanche"), "1": tr("Chaque lundi"), "2": tr("Chaque mardi"), "3": tr("Chaque mercredi"), "4": tr("Chaque jeudi"), "5": tr("Chaque vendredi"), "6": tr("Chaque samedi") };
    return tr("{0} à {1}", days[m[3]!] ?? tr("Jours {0}", m[3]), at);
  }
  return display;
}

/** L'adresse d'une tâche, telle que le serveur la décrit (`secret` : seulement dans la réponse qui le crée). */
export type Hook = { path: string; public_url: string; enabled: boolean; created_by: string; created_at: number; secret?: string };
export type HookView = { hook: Hook | null; deliveries: Array<{ event: string; received_at: number; waiting: boolean }> };
const hookPath = (job: string) => `/api/cron/hooks/${encodeURIComponent(job)}`;
export const jobHook = (job: string) => apiJson<HookView>(hookPath(job));
/** Ouvre l'adresse, ou renouvelle son secret ; rend le secret, qui ne se relit plus ensuite. */
export const openHook = async (job: string) =>
  (await apiJson<{ hook: Hook }>(hookPath(job), { method: "POST", headers: j, body: "{}" })).hook.secret ?? "";
export const closeHook = (job: string) => apiJson(hookPath(job), { method: "DELETE" });
/** L'adresse complète : celle que le serveur annonce (`cron.hooks.public_url`), sinon celle de cette page. */
export const hookUrl = (h: Hook, origin: string) => `${h.public_url || origin}${h.path}`;

/** Une exécution terminée, dans la boîte de réception. */
export type InboxItem = {
  id: number;
  job_id: string;
  job_name: string;
  state: string; // succeeded | failed | interrupted
  finished_at: number | null;
  session_id: string | null;
  text: string;
  error: string | null;
  unread: boolean;
};
export type Inbox = { unread: number; items: InboxItem[] };
/** Émis après une lecture : la pastille du menu se rafraîchit sans attendre. */
export const INBOX_SEEN_EVENT = "neo-cron-inbox-seen";
export const cronInbox = () => apiJson<Inbox>("/api/cron/inbox");
/** Sans `id` : tout est marqué lu. */
export const markInboxRead = async (id?: number) => {
  await apiJson("/api/cron/inbox/read", { method: "POST", headers: j, body: JSON.stringify(id == null ? {} : { id }) });
  window.dispatchEvent(new Event(INBOX_SEEN_EVENT));
};
