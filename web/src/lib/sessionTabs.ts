// Onglets de conversations : les dernières ouvertes dans ce navigateur, pour passer de l'une à l'autre d'un clic.
// Gardés localement (jamais envoyés au serveur), au plus MAX_TABS. Pures, avec un stockage injecté.

export const TABS_KEY = "neo.session-tabs";
/** Une conversation supprimée perd son onglet (`detail` : son identifiant). */
export const TAB_GONE_EVENT = "neo:tab-gone";
export const MAX_TABS = 6;
export type Tab = { id: string; title: string };
type KV = Pick<Storage, "getItem" | "setItem">;

export function loadTabs(kv: KV): Tab[] {
  try {
    const raw = JSON.parse(kv.getItem(TABS_KEY) ?? "[]") as unknown;
    if (!Array.isArray(raw)) return [];
    return raw
      .filter((t): t is Tab => !!t && typeof t.id === "string" && typeof t.title === "string")
      .slice(0, MAX_TABS)
      .map((t) => ({ id: t.id, title: t.title.slice(0, 80) }));
  } catch {
    return [];
  }
}

export const saveTabs = (kv: KV, tabs: Tab[]): void => {
  try {
    kv.setItem(TABS_KEY, JSON.stringify(tabs.slice(0, MAX_TABS)));
  } catch {
    /* sans mémoire */
  }
};

/** Ouvre (ou renomme) un onglet ; un nouvel onglet se met à la fin et, au-delà de MAX_TABS, chasse le plus ancien (jamais l'actif). */
export function openTab(tabs: Tab[], id: string, title: string): Tab[] {
  const i = tabs.findIndex((t) => t.id === id);
  if (i >= 0) return title && tabs[i]!.title !== title ? tabs.map((t, k) => (k === i ? { id, title } : t)) : tabs;
  const next = [...tabs, { id, title }];
  return next.length > MAX_TABS ? next.slice(next.length - MAX_TABS) : next;
}

/** L'onglet qui prend la place de celui qu'on ferme : son voisin de droite, sinon de gauche. */
export function neighbour(tabs: Tab[], id: string): Tab | null {
  const i = tabs.findIndex((t) => t.id === id);
  return i < 0 ? null : (tabs[i + 1] ?? tabs[i - 1] ?? null);
}

export const closeTab = (tabs: Tab[], id: string): Tab[] => tabs.filter((t) => t.id !== id);

/** L'état affiché sur un onglet : `ask` (attend une réponse), `run` (tour en cours), `unread` (réponse non lue), sinon rien. */
export type TabState = "ask" | "run" | "unread" | "";
export function tabState(live: { running: boolean; asking: boolean }, unread: boolean): TabState {
  return live.asking ? "ask" : live.running ? "run" : unread ? "unread" : "";
}
