import { apiJson } from "@/lib/api";
import { locale } from "@/lib/i18n";
import { workerUrl } from "@/lib/offline";
// Notifications Web Push : elles arrivent même WebUI fermée. Le navigateur s'abonne auprès de son service de push
// (Apple, Google, Mozilla) avec la clé VAPID du serveur ; le serveur envoie les messages (chiffrés de bout en bout).
// Les décisions pures (que proposer, comment convertir la clé) sont testées dans webpush.test.ts.

/** Mémoire locale : cet appareil est abonné (la page évite alors sa propre notification, qui ferait doublon). */
export const WEBPUSH_KEY = "neo.webpush";

export type PushState = "unsupported" | "needs-install" | "denied" | "off" | "on";

export type Env = {
  hasPush: boolean;
  hasNotification: boolean;
  permission: NotificationPermission | "none";
  ios: boolean;
  standalone: boolean;
  subscribed: boolean;
};

/**
 * Ce que Réglages propose. Sur iPhone, le Web Push n'existe que pour la WebUI ajoutée à l'écran d'accueil
 * (iOS 16.4 et plus) : dans Safari, `PushManager` est absent, et c'est « installez-la » qu'il faut dire, pas « non ».
 */
export function pushState(e: Env): PushState {
  if (!e.hasPush || !e.hasNotification) return e.ios && !e.standalone ? "needs-install" : "unsupported";
  if (e.permission === "denied") return "denied";
  return e.permission === "granted" && e.subscribed ? "on" : "off";
}

/** La clé publique VAPID (base64url) en octets, comme `pushManager.subscribe` la veut. */
export function keyBytes(b64url: string): Uint8Array {
  const pad = "=".repeat((4 - (b64url.length % 4)) % 4);
  const bin = atob((b64url + pad).replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(bin, (c) => c.charCodeAt(0));
}

export function readEnv(subscribed: boolean): Env {
  const ua = navigator.userAgent;
  const ipad = navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1;
  return {
    hasPush: "serviceWorker" in navigator && "PushManager" in window,
    hasNotification: typeof Notification !== "undefined",
    permission: typeof Notification === "undefined" ? "none" : Notification.permission,
    ios: /iPhone|iPad|iPod/.test(ua) || ipad,
    standalone: window.matchMedia("(display-mode: standalone)").matches || (navigator as { standalone?: boolean }).standalone === true,
    subscribed,
  };
}

async function registration(): Promise<ServiceWorkerRegistration | undefined> {
  return navigator.serviceWorker.getRegistration("/");
}

const announce = (sub: PushSubscription) =>
  apiJson("/api/push/web/subscribe", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ ...sub.toJSON(), lang: locale() }) });

export async function currentState(): Promise<PushState> {
  let subscribed = false;
  try {
    const sub = "serviceWorker" in navigator ? await (await registration())?.pushManager.getSubscription() : null;
    subscribed = !!sub;
    // Le serveur retient à qui est l'appareil : à redire si une autre personne s'y est connectée, ou s'il s'est abonné
    // avant que le serveur ne le retienne.
    if (sub && Notification.permission === "granted") await announce(sub).catch(() => undefined);
  } catch {
    /* pas de service worker utilisable */
  }
  const state = pushState(readEnv(subscribed));
  try {
    localStorage.setItem(WEBPUSH_KEY, state === "on" ? "1" : "0");
  } catch {
    /* stockage indisponible */
  }
  return state;
}

/** Demande la permission (sur un clic), abonne cet appareil et l'annonce au serveur. */
export async function enable(): Promise<void> {
  if ((await Notification.requestPermission()) !== "granted") return;
  const { public_key } = await apiJson<{ public_key: string }>("/api/push/web");
  await navigator.serviceWorker.register(workerUrl(), { scope: "/" });
  const reg = await navigator.serviceWorker.ready;
  const sub =
    (await reg.pushManager.getSubscription()) ??
    (await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: keyBytes(public_key) as BufferSource }));
  await announce(sub);
}

export async function disable(): Promise<void> {
  const sub = await (await registration())?.pushManager.getSubscription();
  if (!sub) return;
  const endpoint = sub.endpoint;
  await sub.unsubscribe();
  await apiJson("/api/push/web/unsubscribe", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ endpoint }) }).catch(() => undefined);
}

/** Une notification d'essai, à cet appareil. */
export async function sendTest(): Promise<void> {
  const sub = await (await registration())?.pushManager.getSubscription();
  if (!sub) throw new Error("not subscribed");
  await apiJson("/api/push/web/test", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ endpoint: sub.endpoint }) });
}

/** Le service worker et la page : rouvrir la conversation d'une notification touchée. */
export const OPEN_PARAM = "resume";
