/* Service worker de Neo : reçoit les notifications Web Push (serveur -> service de push du navigateur ->
 * ici) et les montre, page fermée ; les boutons d'une demande d'accord y répondent sans ouvrir Neo.
 * Enregistré avec `?offline=1` (Réglages > Apparence), il ouvre aussi la page de lecture hors connexion quand le serveur
 * ne répond pas. Sinon il ne touche pas au réseau. Rien de l'API ne passe par un cache. */

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));

/** Rempli par la page (`src/lib/offline.ts`), jamais d'ici. */
const CACHE = "neo-offline";
const READER = "/offline/";
/** Au-delà, un réseau qui ne répond pas vaut une absence de réseau. */
const PATIENCE_MS = 8000;

/** La page du serveur ; un relais dont le serveur est arrêté (502, 503, 504) compte comme une absence. */
async function fromServer(request) {
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), PATIENCE_MS);
  try {
    const res = await fetch(request, { signal: stop.signal });
    if (res.status >= 502 && res.status <= 504) throw new Error("HTTP " + res.status);
    return res;
  } finally {
    clearTimeout(timer);
  }
}

async function openPage(request, url) {
  const kept = await (await caches.open(CACHE)).match(READER);
  // Rien à lire ici : le navigateur dit lui-même ce qui ne va pas.
  if (!kept) return fetch(request);
  try {
    return await fromServer(request);
  } catch (_) {
    if (url.pathname === READER) return kept;
    return Response.redirect(READER + "?from=" + encodeURIComponent(url.pathname + url.search), 302);
  }
}

async function openFile(request) {
  return (await (await caches.open(CACHE)).match(request, { ignoreVary: true })) || fetch(request);
}

if (new URL(self.location.href).searchParams.get("offline") === "1") {
  self.addEventListener("fetch", (event) => {
    const url = new URL(event.request.url);
    if (event.request.method !== "GET" || url.origin !== self.location.origin) return;
    if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/auth/")) return;
    if (event.request.mode === "navigate") event.respondWith(openPage(event.request, url));
    // Des fichiers dont le nom change avec le contenu, ou qui ne changent pas.
    else if (/^\/(_next\/static|fonts)\/|^\/icon\.svg$/.test(url.pathname)) event.respondWith(openFile(event.request));
  });
}

self.addEventListener("push", (event) => {
  let d = {};
  try {
    d = event.data ? event.data.json() : {};
  } catch (_) {
    d = {};
  }
  // Safari exige qu'un push montre toujours une notification (userVisibleOnly) : même un message illisible.
  event.waitUntil(
    self.registration.showNotification(d.title || "Neo", {
      body: d.body || "",
      tag: d.tag || "neo",
      icon: "/icon-192.png",
      // iOS ne montre pas de boutons : toucher la notification ouvre la demande.
      actions: Array.isArray(d.actions) ? d.actions : [],
      requireInteraction: d.kind === "approval",
      data: { session: d.session || "", kind: d.kind || "", request: d.request || "", lang: d.lang || "fr", title: d.title || "Neo" },
    }),
  );
});

const SAID = {
  fr: { gone: "Cette demande n'attend plus de réponse.", failed: "Réponse non envoyée. Touchez pour ouvrir Neo." },
  en: { gone: "This request is no longer waiting.", failed: "Answer not sent. Tap to open Neo." },
};

/** Répond à la demande d'accord avec l'identité de la personne, comme la page. */
async function answer(data, choice) {
  const minted = await fetch("/auth/web/session", { method: "POST", headers: { "X-Neo-Web": "1" }, credentials: "same-origin", cache: "no-store" });
  if (!minted.ok) throw new Error("session " + minted.status);
  const { access_token } = await minted.json();
  const res = await fetch("/api/sessions/" + encodeURIComponent(data.session) + "/approval", {
    method: "POST",
    headers: { "content-type": "application/json", Authorization: "Bearer " + access_token },
    body: JSON.stringify({ request_id: data.request, choice }),
    cache: "no-store",
  });
  if (!res.ok) throw new Error("approval " + res.status);
  return (await res.json()).resolved === 1;
}

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const data = event.notification.data || {};
  if ((event.action === "once" || event.action === "deny") && data.session && data.request) {
    const say = (what) =>
      self.registration.showNotification(data.title, {
        body: (SAID[data.lang] || SAID.fr)[what],
        tag: event.notification.tag,
        icon: "/icon-192.png",
        data: { session: data.session },
      });
    event.waitUntil(answer(data, event.action).then((done) => (done ? undefined : say("gone")), () => say("failed")));
    return;
  }
  const session = data.session || "";
  const url = session ? "/?resume=" + encodeURIComponent(session) : "/";
  event.waitUntil(
    self.clients.matchAll({ type: "window", includeUncontrolled: true }).then((list) => {
      for (const c of list) {
        if ("focus" in c) {
          c.postMessage({ type: "neo:open", session });
          return c.focus();
        }
      }
      return self.clients.openWindow(url);
    }),
  );
});
