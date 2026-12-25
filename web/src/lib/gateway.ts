import { tr } from "@/lib/i18n";
// Client JSON-RPC du WebSocket /api/ws (le protocole de l'app iOS, voir docs/fr/contributing/contract/tier1.md).
//
// - Le ticket (usage unique, 30 s) voyage dans le sous-protocole `neo-gateway-ticket.<ticket>`,
//   pas dans l'URL : il n'apparaît ni dans les journaux ni dans l'historique.
// - Première trame : `gateway.ready` ; on répond `client.capabilities {server_requests:true}` pour
//   recevoir les cartes d'approbation et les questions `clarify`.
// - Reconnexion automatique (backoff plafonné) ; l'appelant se rebranche à la session sur `open`.

import { AuthError, accessToken, apiFetch, forgetToken, wsOrigin } from "./api";

export type ConnectionState = "connecting" | "open" | "closed";

export type GatewayEvent = {
  type: string;
  session_id?: string;
  payload?: Record<string, unknown>;
  seq?: number;
};

/** Requête serveur → client (`approval`, `clarify`…), à laquelle il faut répondre. */
export type ServerRequest = { id: string; method: string; params: Record<string, unknown> };

export class RpcError extends Error {
  constructor(
    message: string,
    readonly code: number,
    readonly data?: unknown,
  ) {
    super(message);
    this.name = "RpcError";
  }
}

type Pending = {
  resolve: (v: unknown) => void;
  reject: (e: Error) => void;
  timer: ReturnType<typeof setTimeout>;
};

const PING_MS = 30_000;
const CALL_TIMEOUT_MS = 60_000;
const BACKOFF_MS = [500, 1_000, 2_000, 5_000, 10_000];

export class Gateway {
  private ws: WebSocket | null = null;
  private nextId = 1;
  private pending = new Map<number, Pending>();
  private state: ConnectionState = "closed";
  private stopped = true;
  private attempts = 0;
  private ping: ReturnType<typeof setInterval> | null = null;
  private retry: ReturnType<typeof setTimeout> | null = null;
  /** Instant (ms) de la prochaine tentative de reconnexion, ou null. */
  retryAt: number | null = null;

  private stateListeners = new Set<(s: ConnectionState, detail?: string) => void>();
  private eventListeners = new Set<(e: GatewayEvent) => void>();
  private requestListeners = new Set<(r: ServerRequest) => void>();

  get connection(): ConnectionState {
    return this.state;
  }

  onState(cb: (s: ConnectionState, detail?: string) => void): () => void {
    this.stateListeners.add(cb);
    return () => this.stateListeners.delete(cb);
  }
  onEvent(cb: (e: GatewayEvent) => void): () => void {
    this.eventListeners.add(cb);
    return () => this.eventListeners.delete(cb);
  }
  onRequest(cb: (r: ServerRequest) => void): () => void {
    this.requestListeners.add(cb);
    return () => this.requestListeners.delete(cb);
  }

  start(): void {
    if (!this.stopped) return;
    this.stopped = false;
    void this.connect();
  }

  stop(): void {
    this.stopped = true;
    if (this.retry) clearTimeout(this.retry);
    this.retry = null;
    this.ws?.close(1000);
    this.teardown("closed");
  }

  /** Appel JSON-RPC ; rejette avec `RpcError` si le serveur répond une erreur. */
  call<T = Record<string, unknown>>(
    method: string,
    params: Record<string, unknown> = {},
    timeoutMs = CALL_TIMEOUT_MS,
  ): Promise<T> {
    const ws = this.ws;
    if (!ws || ws.readyState !== WebSocket.OPEN || this.state !== "open") {
      return Promise.reject(new Error(tr("Pas de connexion au serveur.")));
    }
    const id = this.nextId++;
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(tr("{0} : pas de réponse du serveur.", method)));
      }, timeoutMs);
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject, timer });
      ws.send(JSON.stringify({ jsonrpc: "2.0", id, method, params }));
    });
  }

  /** Répond à une requête serveur (erreur si `error` est donné). */
  reply(id: string, result: unknown, error?: { code: number; message: string }): void {
    const ws = this.ws;
    if (!ws || ws.readyState !== WebSocket.OPEN) return;
    const frame = error
      ? { jsonrpc: "2.0", id, error }
      : { jsonrpc: "2.0", id, result: result ?? {} };
    ws.send(JSON.stringify(frame));
  }

  private setState(s: ConnectionState, detail?: string): void {
    this.state = s;
    for (const cb of this.stateListeners) cb(s, detail);
  }

  private async connect(): Promise<void> {
    if (this.stopped) return;
    this.retryAt = null;
    this.setState("connecting");
    try {
      const res = await apiFetch("/api/auth/ws-ticket", { method: "POST" });
      if (!res.ok) throw new AuthError(tr("Ticket refusé (HTTP {0}).", res.status), res.status);
      const { ticket } = (await res.json()) as { ticket: string };
      if (this.stopped) return;
      const ws = new WebSocket(`${wsOrigin()}/api/ws`, [
        "neo-gateway-v1",
        `neo-gateway-ticket.${ticket}`,
      ]);
      this.ws = ws;
      ws.onmessage = (m) => this.onFrame(ws, String(m.data));
      ws.onclose = (ev) => this.onClose(ws, ev);
      ws.onerror = () => undefined; // `onclose` suit toujours
    } catch (e) {
      if (e instanceof AuthError && e.status === 403) {
        this.stopped = true; // inutile de réessayer : l'identité n'est pas admise
        this.teardown("closed", e.message);
        return;
      }
      this.scheduleRetry(e instanceof Error ? e.message : String(e));
    }
  }

  private onFrame(ws: WebSocket, raw: string): void {
    if (ws !== this.ws) return;
    let f: Record<string, unknown>;
    try {
      f = JSON.parse(raw) as Record<string, unknown>;
    } catch {
      return;
    }
    // Réponse à un appel.
    if (typeof f.id === "number" && !("method" in f)) {
      const p = this.pending.get(f.id);
      if (!p) return;
      this.pending.delete(f.id);
      clearTimeout(p.timer);
      const err = f.error as { code: number; message: string; data?: unknown } | undefined;
      if (err) p.reject(new RpcError(err.message, err.code, err.data));
      else p.resolve(f.result);
      return;
    }
    // Requête serveur → client.
    if (typeof f.id === "string" && typeof f.method === "string") {
      const req: ServerRequest = {
        id: f.id,
        method: f.method,
        params: (f.params as Record<string, unknown>) ?? {},
      };
      if (req.method === "approval" || req.method === "clarify") {
        for (const cb of this.requestListeners) cb(req);
      } else {
        // Une capacité que cette page n'a pas annoncée : on le dit au serveur plutôt que de le faire attendre.
        this.reply(req.id, null, { code: -32601, message: tr("not supported by the web UI") });
      }
      return;
    }
    if (f.method === "event") {
      const e = f.params as GatewayEvent;
      if (e.type === "gateway.ready") {
        void this.handshake(ws);
        return;
      }
      for (const cb of this.eventListeners) cb(e);
    }
  }

  private async handshake(ws: WebSocket): Promise<void> {
    this.state = "open"; // `call` l'exige ; l'annonce aux écouteurs vient après les capacités
    try {
      await this.call("client.capabilities", { server_requests: true });
    } catch {
      /* un serveur qui l'ignore reste utilisable sans cartes */
    }
    if (ws !== this.ws) return;
    this.attempts = 0;
    this.ping = setInterval(() => {
      void this.call("gateway.ping", {}, 10_000).catch(() => undefined);
    }, PING_MS);
    this.setState("open");
  }

  private onClose(ws: WebSocket, ev: CloseEvent): void {
    if (ws !== this.ws) return;
    this.teardown("closed");
    if (this.stopped) return;
    // Un ticket refusé avant l'upgrade ressemble à un 1006 : on redemande un jeton.
    if (ev.code === 1006) forgetToken();
    this.scheduleRetry(ev.reason || undefined);
  }

  private teardown(next: ConnectionState, detail?: string): void {
    if (this.ping) clearInterval(this.ping);
    this.ping = null;
    this.ws = null;
    for (const [, p] of this.pending) {
      clearTimeout(p.timer);
      p.reject(new Error(tr("Connexion perdue.")));
    }
    this.pending.clear();
    this.setState(next, detail);
  }

  private scheduleRetry(detail?: string): void {
    if (this.stopped) return;
    const wait = BACKOFF_MS[Math.min(this.attempts, BACKOFF_MS.length - 1)] ?? 10_000;
    this.attempts += 1;
    this.retryAt = Date.now() + wait;
    this.setState("closed", detail);
    this.retry = setTimeout(() => void this.connect(), wait);
  }

  /** Reconnexion tout de suite, sans attendre le délai. Sans effet quand le socket est ouvert ou arrêté. */
  retryNow(): void {
    if (this.stopped || this.state === "open") return;
    if (this.retry) clearTimeout(this.retry);
    this.retry = null;
    this.retryAt = null;
    void this.connect();
  }
}

// Un seul socket par onglet, partagé par le chat et le mode CLI.
let shared: Gateway | null = null;
export function gateway(): Gateway {
  shared ??= new Gateway();
  return shared;
}

// Jeton redemandé à l'ouverture suivante : utile pour les tests et la déconnexion volontaire.
export async function warmUp(): Promise<void> {
  await accessToken();
}
