// Messages épinglés d'une conversation (« à retenir »), gardés dans le navigateur. Un repère retient l'identifiant
// d'affichage et le début du texte : si les identifiants changent (compression, rechargement), le texte retrouve le
// message. Pures, stockage injecté : testées dans pins.test.ts.

export type Pin = { id: number; role: "user" | "assistant"; text: string };
export type KV = Pick<Storage, "getItem" | "setItem" | "removeItem">;

export const PIN_PREFIX = "neo.pins.";
export const PIN_MAX = 20;
const SNIPPET = 240;

export const snippet = (text: string): string => text.replace(/\s+/g, " ").trim().slice(0, SNIPPET);

export function loadPins(kv: KV, session: string): Pin[] {
  try {
    const raw = JSON.parse(kv.getItem(PIN_PREFIX + session) ?? "[]") as unknown;
    if (!Array.isArray(raw)) return [];
    return raw.filter((p): p is Pin => !!p && typeof p.id === "number" && (p.role === "user" || p.role === "assistant") && typeof p.text === "string").slice(0, PIN_MAX);
  } catch {
    return [];
  }
}

export function savePins(kv: KV, session: string, pins: Pin[]): void {
  try {
    if (pins.length === 0) kv.removeItem(PIN_PREFIX + session);
    else kv.setItem(PIN_PREFIX + session, JSON.stringify(pins.slice(0, PIN_MAX)));
  } catch {
    /* stockage indisponible : les repères ne survivent pas à la page */
  }
}

type Row = { id: number; kind: string; text?: string };

/** Le message d'un repère : même identifiant et même début de texte, sinon le premier message de ce rôle qui commence pareil. */
export function resolvePin(items: Row[], pin: Pin): number | null {
  const head = pin.text.slice(0, 60);
  const ok = (i: Row) => i.kind === pin.role && snippet(i.text ?? "").startsWith(head);
  const byId = items.find((i) => i.id === pin.id);
  if (byId && ok(byId)) return byId.id;
  return items.find(ok)?.id ?? null;
}

/** Ajoute un repère ou le retire s'il y est déjà ; refuse au-delà de [`PIN_MAX`]. */
export function togglePin(pins: Pin[], item: { id: number; role: "user" | "assistant"; text: string }): Pin[] {
  const s = snippet(item.text);
  if (!s) return pins;
  const at = pins.findIndex((p) => p.id === item.id && p.text.slice(0, 60) === s.slice(0, 60));
  if (at >= 0) return pins.filter((_, i) => i !== at);
  return pins.length >= PIN_MAX ? pins : [...pins, { id: item.id, role: item.role, text: s }];
}

export const isPinned = (pins: Pin[], item: { id: number; text: string }): boolean => pins.some((p) => p.id === item.id && p.text.slice(0, 60) === snippet(item.text).slice(0, 60));
