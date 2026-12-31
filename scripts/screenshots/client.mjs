// Petit client JSON-RPC (Node 22, WebSocket natif) pour peupler le serveur de démonstration : il parle comme la
// page web (jeton → ticket → WebSocket `/api/ws`), avec l'identité Tailscale simulée par un en-tête.

/** `say` : traduit ce qui est envoyé (les captures de la CLI en anglais).
 *  `cookie` : une session de la page de connexion (scripts/trials/passkey.mjs), à la place de l'en-tête d'identité.
 *  `approve` : accorde « pour la session » tout ce qui est demandé (l'outil écran des captures, les essais de scripts/trials). */
export async function connect(origin, login, { approve = false, header = "Tailscale-User-Login", cookie, say = (x) => x } = {}) {
  const who = cookie ? { cookie, origin } : { [header]: login };
  const hdr = { ...who, "X-Neo-Web": "1", "Sec-Fetch-Site": "same-origin" };
  const sess = await fetch(`${origin}/auth/web/session`, { method: "POST", headers: hdr });
  if (!sess.ok) throw new Error(`/auth/web/session : HTTP ${sess.status}`);
  const { access_token: token } = await sess.json();
  const auth = { ...(cookie ? who : {}), Authorization: `Bearer ${token}` };
  const tk = await fetch(`${origin}/api/auth/ws-ticket`, { method: "POST", headers: auth });
  if (!tk.ok) throw new Error(`ws-ticket : HTTP ${tk.status}`);
  const { ticket } = await tk.json();

  const ws = new WebSocket(`${origin.replace(/^http/, "ws")}/api/ws`, { protocols: ["neo-gateway-v1", `neo-gateway-ticket.${ticket}`], headers: cookie ? who : {} });
  const pending = new Map();
  const listeners = new Set();
  let nextId = 1;
  let ready;
  const opened = new Promise((r) => (ready = r));
  ws.onmessage = (m) => {
    const f = JSON.parse(String(m.data));
    if (typeof f.id === "number" && !("method" in f)) {
      const p = pending.get(f.id);
      if (!p) return;
      pending.delete(f.id);
      if (f.error) p.reject(new Error(`${f.error.message} (${f.error.code})`));
      else p.resolve(f.result);
    } else if (f.method === "event") {
      if (f.params.type === "gateway.ready") ready();
      for (const cb of listeners) cb(f.params);
    } else if (typeof f.id === "string" && typeof f.method === "string") {
      if (approve && f.method === "approval") {
        const { session_id, request_id } = f.params;
        void call("approval.respond", { session_id, request_id, choice: "session" }).catch(() => undefined);
        return;
      }
      // Requête serveur (question…) : cette page de démonstration ne répond à rien d'autre.
      ws.send(JSON.stringify({ jsonrpc: "2.0", id: f.id, error: { code: -32601, message: "not supported" } }));
    }
  };
  await opened;

  const call = (method, params = {}, timeoutMs = 30_000) =>
    new Promise((resolve, reject) => {
      const id = nextId++;
      const t = setTimeout(() => (pending.delete(id), reject(new Error(`${method} : délai dépassé`))), timeoutMs);
      pending.set(id, { resolve: (v) => (clearTimeout(t), resolve(v)), reject: (e) => (clearTimeout(t), reject(e)) });
      ws.send(JSON.stringify({ jsonrpc: "2.0", id, method, params: say(params) }));
    });
  await call("client.capabilities", { server_requests: approve }).catch(() => undefined);

  /** REST authentifié (JSON). */
  const rest = async (path, init = {}) => {
    const body = typeof init.body === "string" ? { body: say(init.body) } : {};
    const res = await fetch(`${origin}${path}`, { ...init, ...body, headers: { ...auth, "Content-Type": "application/json", ...init.headers } });
    if (!res.ok) throw new Error(`${init.method ?? "GET"} ${path} : HTTP ${res.status} ${await res.text()}`);
    return res.json();
  };

  /** La fin du prochain tour de la session `live`. */
  const turnEnd = (live) => new Promise((resolve, reject) => {
    const t = setTimeout(() => (listeners.delete(cb), reject(new Error("réponse du modèle trop longue"))), approve ? 90_000 : 30_000);
    const cb = (e) => {
      if (e.session_id === live && e.type === "message.complete") (clearTimeout(t), listeners.delete(cb), resolve());
      if (e.session_id === live && e.type === "error") (clearTimeout(t), listeners.delete(cb), reject(new Error(e.payload?.message ?? "le tour a échoué")));
    };
    listeners.add(cb);
  });

  /** Ouvre une session, y pose `texts` l'un après l'autre (attend chaque réponse) et rend ses identifiants. */
  async function conversation(texts, { profile, cwd, title, code, workspace } = {}) {
    const r = await call("session.create", { cols: 100, source: "web", ...(profile ? { profile } : {}), ...(cwd ? { cwd } : {}), ...(code ? { code } : {}) });
    const live = r.session_id;
    if (workspace) await call("session.workspace.use", { session_id: live, name: workspace });
    for (const text of texts) {
      const done = turnEnd(live);
      await call("prompt.submit", { session_id: live, text });
      await done;
    }
    if (title) await call("session.title", { session_id: live, title });
    return { live, stored: r.stored_session_id };
  }

  return { call, rest, conversation, turnEnd, close: () => ws.close() };
}
