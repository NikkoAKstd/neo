import { apiFetch, apiJson } from "./api";
import { tr } from "./i18n";

export type ChatPlatform = "slack" | "teams";
export type ChatChannel = { id: string; agent: string };
/** Un secret : son nom de variable, s'il est là, et si l'environnement du serveur le fournit (il passe avant le coffre). */
export type ChatSecret = { field: string; name: string; set: boolean; from_env: boolean };
type Common = { enabled: boolean; running: boolean; connected: boolean; pending: boolean; agent: string; channels: ChatChannel[]; secrets: ChatSecret[] };
/** `problem` : pourquoi la dernière connexion à Slack a échoué. */
export type SlackSetup = Common & { problem: string | null; manifest: string };
/** `heard_at` : le dernier appel de Microsoft accepté, depuis le démarrage du serveur. */
export type TeamsSetup = Common & { app_id: string; tenant_id: string; heard_at: number | null };
export type ChatSetup = { vault: boolean; public_url: string; language: "en" | "fr"; slack: SlackSetup; teams: TeamsSetup };
/** Vérifié auprès de Slack ou de Microsoft avant d'être gardé : `ok` faux, rien n'a été écrit. */
export type ChatSaved =
  | { ok: true; workspace?: string; missing: string[]; restart_required: boolean }
  | { ok: false; field: string; reason: string };

const json = { "Content-Type": "application/json" };
export const chatSetup = () => apiJson<ChatSetup>("/api/chat/setup");
export const saveChatSetup = (platform: ChatPlatform, body: Record<string, unknown>) =>
  apiJson<ChatSaved>(`/api/chat/setup/${platform}`, { method: "PUT", headers: json, body: JSON.stringify(body) });
export const closeChatPlatform = (platform: ChatPlatform) =>
  apiJson<{ ok: boolean; restart_required: boolean }>(`/api/chat/setup/${platform}`, { method: "DELETE" });

/** L'application Teams, prête à charger : le manifeste rempli et ses deux icônes, dans un zip. */
export async function teamsPackage(appId: string, url: string): Promise<Blob> {
  const res = await apiFetch(`/api/chat/setup/teams/package?${new URLSearchParams({ app_id: appId, public_url: url })}`);
  if (!res.ok) throw new Error(((await res.json().catch(() => null)) as { detail?: string } | null)?.detail ?? `HTTP ${res.status}`);
  return res.blob();
}

/** La page de Slack qui crée l'application, avec le manifeste déjà rempli. */
export const slackCreateUrl = (manifest: string) => `https://api.slack.com/apps?new_app=1&manifest_yaml=${encodeURIComponent(manifest)}`;

export const isGuid = (s: string) => /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(s.trim());

/** L'identifiant d'un canal, tapé tel quel ou pris dans le lien que Slack et Teams donnent à copier. */
export function channelId(platform: ChatPlatform, text: string): string {
  const s = text.trim();
  if (!/^https?:\/\//i.test(s)) return s;
  const found = platform === "slack" ? /\/(?:archives|client\/[^/]+)\/([A-Z0-9]+)/.exec(s) : /\/channel\/([^/?#]+)/.exec(s);
  if (!found) return s;
  try {
    return decodeURIComponent(found[1]!);
  } catch {
    return s;
  }
}

/** Microsoft appelle cette adresse depuis Internet : ce qui ne marchera sûrement pas, dit avant d'enregistrer. */
export function addressProblem(url: string): string {
  let u: URL;
  try {
    u = new URL(url.trim());
  } catch {
    return tr("Écrivez une adresse complète, comme https://neo.exemple.fr.");
  }
  if (u.protocol !== "https:") return tr("Microsoft n'appelle que des adresses en https.");
  const h = u.hostname;
  if (h === "localhost" || h.endsWith(".local") || /^(127\.|10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.)/.test(h) || h.startsWith("["))
    return tr("Cette adresse n'existe que sur votre réseau : Microsoft ne pourra pas l'appeler.");
  return "";
}

/** Pourquoi Slack ou Microsoft a refusé, en clair ; un motif inconnu est montré tel quel. */
export function setupReason(platform: ChatPlatform, reason: string): string {
  const texts: Record<string, string> = {
    needed: tr("Il manque cette valeur."),
    in_env: tr("Cette variable est définie dans l'environnement du serveur (.env), qui passe avant le coffre : changez-la là-bas."),
    vault: tr("Ce serveur ne peut pas garder de secret : son coffre n'est pas configuré. Ajoutez la variable au fichier .env de son dossier, puis rechargez cette page."),
    kind_app: tr("Un jeton d'application commence par xapp-."),
    kind_bot: tr("Un jeton de bot commence par xoxb-."),
    guid: tr("C'est un identifiant de la forme 00000000-0000-0000-0000-000000000000."),
    unknown_agent: tr("Cet agent n'existe pas."),
    unreachable: platform === "slack" ? tr("Slack ne répond pas : le serveur doit pouvoir joindre slack.com en https.") : tr("Microsoft ne répond pas : le serveur doit pouvoir joindre login.microsoftonline.com en https."),
    invalid_auth: tr("Slack ne reconnaît pas ce jeton : copiez-le en entier."),
    not_authed: tr("Slack ne reconnaît pas ce jeton : copiez-le en entier."),
    token_revoked: tr("Ce jeton a été révoqué : réinstallez l'application dans Slack et copiez le nouveau."),
    token_expired: tr("Ce jeton a expiré : créez-en un autre."),
    account_inactive: tr("L'application n'est plus installée dans l'espace de travail."),
    not_allowed_token_type: tr("Ce n'est pas le bon type de jeton pour ce champ."),
    missing_scope: tr("Il manque au jeton d'application le droit connections:write."),
    "AADSTS7000215": tr("Microsoft refuse ce secret. Copiez sa valeur, pas son identifiant."),
    "AADSTS7000222": tr("Ce secret a expiré : créez-en un autre."),
    "AADSTS700016": tr("Cette application n'existe pas dans cet annuaire."),
    "AADSTS90002": tr("Microsoft ne connaît pas cet annuaire."),
  };
  return texts[reason] ?? tr("Refusé : {0}", reason);
}
