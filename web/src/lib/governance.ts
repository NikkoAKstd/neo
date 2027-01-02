import { apiFetch, apiJson } from "./api";

/** Ce que le serveur dit de son mode de déploiement (`GET /api/deployment`). */
export type Deployment = {
  /** A word from the company and who to ask, in `enterprise` mode. */
  company?: { message: string | null; contact: string | null } | null;

  mode: "personal" | "enterprise";
  session_isolation: boolean;
  audit: boolean;
  metrics: boolean;
  db_backup: boolean;
  retention_days: number;
  pinned_retention_days?: number;
  scheduled_retention_days?: number;
  /** Conversations que la règle supprime dans les 7 jours (administrateurs). */
  retention_due_week?: number;
  /** The person has closed their welcome (#174). */
  welcome_seen?: boolean;
  /** Administrators only: the agents with a duration of their own, and how many people are under a hold. */
  retention_agents?: Record<string, number>;
  retention_holds?: number;
  retention_deleted_month?: number;
  /** Administrators only: the features kept for a list, by setting. A feature not here is open to everyone. */
  feature_access?: Record<string, string[]>;
  rate_limit_per_min: number;
  groups_header: boolean;
  role?: string;
  login?: string;
};

export type OrgUser = {
  login: string;
  groups: string[];
  role: "admin" | "operator" | "reader";
  first_seen: number;
  last_seen: number;
  disabled: boolean;
  sessions: number;
  tokens_30d: { input: number; output: number };
};

export type AuditEntry = {
  id: number;
  at: number;
  actor: string;
  action: string;
  target: string;
  outcome: string;
  detail: unknown;
};

export type DbBackups = { enabled: boolean; interval_h: number; keep: number; dir: string; copies: Array<{ name: string; bytes: number }> };

const seg = (s: string) => encodeURIComponent(s);

export const getDeployment = () => apiJson<Deployment>("/api/deployment");
export const listUsers = () => apiJson<{ users: OrgUser[]; mode: string }>("/api/users");
export const userAccess = (login: string) => apiJson<{ agents: string[]; closed: string[] }>(`/api/users/${seg(login)}/access`);
export const setUserDisabled = (login: string, disabled: boolean) =>
  apiJson<{ login: string; disabled: boolean; signed_out?: string[] }>(`/api/users/${seg(login)}/${disabled ? "disable" : "enable"}`, { method: "POST" });
export type Departure = { sessions: number; artifacts: number; scheduled_tasks: number; kanban_tasks: number; shared_links: number; api_keys: number; chat_accounts: number; sign_ins: string[] };
export const userDeparture = (login: string) => apiJson<Departure>(`/api/users/${seg(login)}/departure`);
export type Work = "conversations" | "artifacts";
export const transferSessions = (login: string, to: string, only?: Work) =>
  apiJson<{ transferred: number; artifacts: number }>(`/api/users/${seg(login)}/transfer?to=${seg(to)}${only ? `&only=${only}` : ""}`, { method: "POST" });
export const purgeUser = (login: string) => apiJson<{ deleted_sessions: number; signed_out?: string[] }>(`/api/users/${seg(login)}`, { method: "DELETE" });
export const listAudit = (q: { actor?: string; action?: string; before_id?: number; limit?: number } = {}) => {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(q)) if (v !== undefined && v !== "") p.set(k, String(v));
  const qs = p.toString();
  return apiJson<{ entries: AuditEntry[]; enabled: boolean }>(`/api/audit${qs ? `?${qs}` : ""}`);
};
export const verifyAudit = () => apiJson<{ entries: number; broken_at: number | null }>("/api/audit/verify");
export const listDbBackups = () => apiJson<DbBackups>("/api/db-backup");
export const dbBackupNow = () => apiJson<{ written: string | null }>("/api/db-backup", { method: "POST" });

/** Télécharge une réponse (export d'audit ou de données d'un login) sous le nom donné. */
export async function download(path: string, name: string): Promise<void> {
  const r = await apiFetch(path);
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  const url = URL.createObjectURL(await r.blob());
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
