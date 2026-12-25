// Brouillons du composer, un par conversation (« new » avant l'ouverture d'une session). Gardés dans le navigateur,
// jamais envoyés au serveur. Pures, avec un stockage injecté : testées dans drafts.test.ts.

export const DRAFT_PREFIX = "neo.draft.";
export const DRAFT_EVENT = "neo:drafts";
/** Au-delà, on ne garde pas : un brouillon n'est pas un document. */
export const DRAFT_MAX = 20_000;

export type KV = Pick<Storage, "getItem" | "setItem" | "removeItem" | "key" | "length">;

export const draftKey = (storedId: string | null | undefined): string => storedId || "new";

export function getDraft(kv: KV, key: string): string {
  try {
    return kv.getItem(DRAFT_PREFIX + key) ?? "";
  } catch {
    return "";
  }
}

export function setDraft(kv: KV, key: string, text: string): void {
  try {
    if (text.trim() === "") kv.removeItem(DRAFT_PREFIX + key);
    else kv.setItem(DRAFT_PREFIX + key, text.slice(0, DRAFT_MAX));
  } catch {
    /* stockage plein ou indisponible : le brouillon ne survit pas, rien de plus */
  }
}

/** Les conversations qui ont un brouillon non vide. */
export function draftKeys(kv: KV): Set<string> {
  const out = new Set<string>();
  try {
    for (let i = 0; i < kv.length; i++) {
      const k = kv.key(i);
      if (k?.startsWith(DRAFT_PREFIX)) out.add(k.slice(DRAFT_PREFIX.length));
    }
  } catch {
    /* idem */
  }
  return out;
}
