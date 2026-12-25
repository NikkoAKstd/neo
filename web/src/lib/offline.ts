import { apiJson, AuthError, HttpError } from "./api";
import type { SharedMessage } from "./shares";

// Lecture hors connexion : le texte des dernières conversations, gardé sur cet appareil si la personne l'a demandé.
// Les copies sont dans IndexedDB, la page `/offline/` et ses scripts dans un cache que sert `public/sw.js`.

/** Mémoire locale : présent, cet appareil garde des copies ; sa valeur est l'heure de la dernière mise à jour (ms, 0 : aucune). */
export const OFFLINE_KEY = "neo.offline";
export const OFFLINE_EVENT = "neo:offline";
export const OFFLINE_PAGE = "/offline/";
/** Le même nom dans `public/sw.js`. */
const CACHE = "neo-offline";
const DB = "neo-offline";
const STORE = "copies";

export type Copy = { id: string; title: string; /** ms */ at: number; messages: SharedMessage[]; /** Le début, trop long, manque. */ cut: boolean };
export type Answer = { conversations: Pick<Copy, "id" | "title" | "at">[]; copies: Pick<Copy, "id" | "messages" | "cut">[] };

/** Ce que l'appareil garde après une réponse du serveur : les conversations qu'elle nomme, et rien d'autre. */
export function merge(have: Copy[], a: Answer): Copy[] {
  const text = new Map<string, Pick<Copy, "messages" | "cut">>([...have, ...a.copies].map((c) => [c.id, c]));
  return a.conversations.flatMap((c) => {
    const t = text.get(c.id);
    return t ? [{ ...c, messages: t.messages, cut: t.cut }] : [];
  });
}

/** Les fichiers dont une page exportée a besoin pour s'afficher seule. */
export function assetsOf(html: string): string[] {
  const own = [...html.matchAll(/(?:src|href)="(\/_next\/static\/[^"]+)"/g)].map((m) => m[1]!);
  return [...new Set([...own, "/icon.svg", "/fonts/inter-latin.woff2", "/fonts/jetbrains-mono-latin.woff2"])];
}

export const offlineSupported = (): boolean => typeof window !== "undefined" && "serviceWorker" in navigator && "caches" in window && "indexedDB" in window;

/** L'heure de la dernière mise à jour (ms), ou `null` si cet appareil ne garde rien. */
export function offlineSince(): number | null {
  try {
    const v = localStorage.getItem(OFFLINE_KEY);
    return v === null ? null : Number(v) || 0;
  } catch {
    return null;
  }
}

/** Le service worker à enregistrer : le même script, qui ne touche au réseau que si la lecture hors connexion est voulue. */
export const workerUrl = (): string => (offlineSince() === null ? "/sw.js" : "/sw.js?offline=1");

const note = (at: number | null): void => {
  if (at === null) localStorage.removeItem(OFFLINE_KEY);
  else localStorage.setItem(OFFLINE_KEY, String(at));
  window.dispatchEvent(new Event(OFFLINE_EVENT));
};

/** Une opération sur les copies, dans une seule transaction. */
function run<T>(mode: IDBTransactionMode, f: (s: IDBObjectStore) => IDBRequest<T> | void): Promise<T | undefined> {
  return new Promise((ok, no) => {
    const open = indexedDB.open(DB, 1);
    open.onupgradeneeded = () => void open.result.createObjectStore(STORE, { keyPath: "id" });
    open.onerror = () => no(open.error);
    open.onsuccess = () => {
      const db = open.result;
      const tx = db.transaction(STORE, mode);
      const r = f(tx.objectStore(STORE));
      const end = (e?: DOMException | null) => {
        db.close();
        if (e !== undefined) no(e);
        else ok(r ? r.result : undefined);
      };
      tx.oncomplete = () => end();
      tx.onabort = () => end(tx.error);
    };
  });
}

/** Les copies de cet appareil, la plus récente d'abord. */
export async function readCopies(): Promise<Copy[]> {
  const all = (await run<Copy[]>("readonly", (s) => s.getAll() as IDBRequest<Copy[]>)) ?? [];
  return all.sort((a, b) => b.at - a.at);
}

const writeCopies = (list: Copy[]) =>
  run("readwrite", (s) => {
    s.clear();
    for (const c of list) s.put(c);
  });

/** La page de lecture et ses fichiers, tels que le serveur les sert maintenant. */
async function keepPage(): Promise<void> {
  const page = await fetch(OFFLINE_PAGE, { cache: "no-cache" });
  if (!page.ok) return;
  const html = await page.clone().text();
  const cache = await caches.open(CACHE);
  const wanted = assetsOf(html);
  const kept = (await cache.keys()).map((r) => new URL(r.url).pathname);
  await cache.addAll(wanted.filter((u) => !kept.includes(u)));
  // La page passe en dernier : jamais une page sans ses fichiers.
  await cache.put(OFFLINE_PAGE, page);
  await Promise.all(kept.filter((u) => u !== OFFLINE_PAGE && !wanted.includes(u)).map((u) => cache.delete(u)));
}

let going: Promise<void> | null = null;

/** Met les copies à jour. Un accès retiré les efface. */
export function syncOffline(): Promise<void> {
  going ??= update().finally(() => (going = null));
  return going;
}

async function update(): Promise<void> {
  const have = await readCopies();
  let a: Answer;
  try {
    a = await apiJson<Answer>(`/api/offline?${new URLSearchParams({ have: have.map((c) => `${c.id}:${c.at}`).join(",") })}`);
  } catch (e) {
    if ((e instanceof AuthError || e instanceof HttpError) && e.status === 403) await writeCopies([]);
    throw e;
  }
  // Désactivé entre-temps : rien ne revient.
  if (offlineSince() === null) return;
  await writeCopies(merge(have, a));
  await keepPage();
  await navigator.serviceWorker.register(workerUrl(), { scope: "/" });
  if (offlineSince() !== null) note(Date.now());
}

export async function enableOffline(): Promise<void> {
  note(0);
  try {
    // Sans cela, un navigateur à court de place peut effacer les copies ; un refus n'empêche rien.
    void navigator.storage?.persist?.().catch(() => false);
    await syncOffline();
  } catch (e) {
    await disableOffline();
    throw e;
  }
}

/** Arrête et efface tout ce que l'appareil gardait. Les notifications, si elles sont actives, le restent. */
export async function disableOffline(): Promise<void> {
  note(null);
  await going?.catch(() => undefined);
  await writeCopies([]);
  await caches.delete(CACHE);
  const reg = await navigator.serviceWorker.getRegistration("/");
  if (!reg) return;
  if (await reg.pushManager?.getSubscription()) await navigator.serviceWorker.register(workerUrl(), { scope: "/" });
  else await reg.unregister();
}
