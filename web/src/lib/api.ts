import { tr } from "@/lib/i18n";
// Accès à l'API de neo-server depuis le navigateur.
//
// Pas de mot de passe ni de jeton stocké : l'identité vient de `tailscale serve` (en-tête
// Tailscale-User-Login, posé devant le serveur). La page l'échange contre un jeton d'accès
// (POST /auth/web/session) gardé en mémoire seulement ; on le redemande à l'approche de
// l'expiration ou sur un 401.

const SKEW_SECONDS = 60;

export class AuthError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
    this.name = "AuthError";
  }
}

type Token = { value: string; expiresAt: number };
let token: Token | null = null;
let inflight: Promise<string> | null = null;

/** Origine HTTP de l'API : la page elle-même (même origine), sauf configuration de développement. */
export function httpOrigin(): string {
  return process.env.NEXT_PUBLIC_NEO_HTTP_ORIGIN ?? "";
}

/** Origine WebSocket de l'API. */
export function wsOrigin(): string {
  const set = process.env.NEXT_PUBLIC_NEO_WS_ORIGIN;
  if (set) return set;
  const { protocol, host } = window.location;
  return `${protocol === "https:" ? "wss:" : "ws:"}//${host}`;
}

/** Pourquoi le serveur refuse la personne, et quoi faire : il renvoie la raison et le compte qu'il a reconnu. */
export function refusalText(body: unknown): string {
  const b = (body ?? {}) as Record<string, unknown>;
  if (b.detail === "login not allowed" && typeof b.login === "string" && b.login) {
    if (typeof b.contact === "string" && b.contact)
      return tr("Vous n'avez pas encore accès à neo avec le compte {0}. Pour l'obtenir, demandez à : {1}", b.login, b.contact);
    if (b.managed === true) return tr("Vous n'avez pas encore accès à neo avec le compte {0}. Demandez-le à l'administrateur de ce serveur.", b.login);
  }
  if (b.detail === "login not allowed" && typeof b.login === "string" && b.login)
    return tr("Accès refusé : le compte {0} n'est pas autorisé sur ce serveur. Pour l'autoriser, ajoutez-le à auth.allowed_logins dans config.yaml, puis redémarrez le serveur.", b.login);
  if (b.detail === "missing identity") return tr("Accès refusé : le serveur ne sait pas qui vous êtes. Ouvrez cette page par son adresse Tailscale (tailscale serve), pas par l'adresse directe du serveur.");
  return tr("Accès refusé : ouvrez cette page par l'adresse tailnet du serveur (tailscale serve) avec un compte listé dans auth.allowed_logins.");
}

async function mint(): Promise<string> {
  const res = await fetch(`${httpOrigin()}/auth/web/session`, {
    method: "POST",
    headers: { "X-Neo-Web": "1" },
    credentials: "same-origin",
    cache: "no-store",
  });
  if (!res.ok) {
    throw new AuthError(
      res.status === 403
        ? refusalText(await res.json().catch(() => null))
        : res.status === 401 // le portail devant neo (clés d'accès, SSO) ne reconnaît plus la session
          ? tr("Votre session est terminée : rechargez la page pour vous reconnecter.")
          : tr("Connexion impossible (HTTP {0}).", res.status),
      res.status,
    );
  }
  const body = (await res.json()) as { access_token: string; expires_at: number };
  token = { value: body.access_token, expiresAt: body.expires_at };
  return token.value;
}

/** Jeton d'accès valide (en demande un au besoin, un seul appel à la fois). */
export function accessToken(force = false): Promise<string> {
  const now = Date.now() / 1000;
  if (!force && token && token.expiresAt - SKEW_SECONDS > now) return Promise.resolve(token.value);
  inflight ??= mint().finally(() => {
    inflight = null;
  });
  return inflight;
}

export function forgetToken(): void {
  token = null;
}

/** `fetch` authentifié ; un 401 redemande un jeton une fois. */
export async function apiFetch(path: string, init: RequestInit = {}): Promise<Response> {
  const run = async (force: boolean) => {
    const headers = new Headers(init.headers);
    headers.set("Authorization", `Bearer ${await accessToken(force)}`);
    return fetch(`${httpOrigin()}${path}`, { ...init, headers, cache: "no-store" });
  };
  const res = await run(false);
  if (res.status !== 401) return res;
  forgetToken();
  return run(true);
}

/** Erreur HTTP de l'API : un `Error` (donc affichable tel quel) qui garde le statut et le corps JSON. */
export class HttpError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly body: Record<string, unknown> | null,
  ) {
    super(message);
    this.name = "HttpError";
  }
}

export async function apiJson<T>(path: string, init: RequestInit = {}): Promise<T> {
  const res = await apiFetch(path, init);
  if (!res.ok) {
    let detail = `HTTP ${res.status}`;
    let parsed: Record<string, unknown> | null = null;
    try {
      parsed = (await res.json()) as Record<string, unknown>;
      if (typeof parsed.detail === "string") detail = parsed.detail;
    } catch {
      /* corps absent ou illisible : on garde le statut */
    }
    throw new HttpError(detail, res.status, parsed);
  }
  return (await res.json()) as T;
}
