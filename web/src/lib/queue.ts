// File d'attente des messages écrits pendant qu'un tour tourne : le client la tient (réordonner, retirer, passer
// devant), et envoie le premier message quand la session est libre. Pures, testées dans queue.test.ts.

export type Queued = { id: number; text: string };

export const QUEUE_MAX = 10;

/** Ajoute à la fin ; ignore le vide, refuse au-delà de [`QUEUE_MAX`] (rend alors la file telle quelle). */
export function enqueue(q: Queued[], text: string, id: number): Queued[] {
  const t = text.trim();
  if (!t || q.length >= QUEUE_MAX) return q;
  return [...q, { id, text: t }];
}

export const remove = (q: Queued[], id: number): Queued[] => q.filter((x) => x.id !== id);

/** Fait remonter un message d'un cran (`delta` -1) ou le descend (+1). */
export function move(q: Queued[], id: number, delta: -1 | 1): Queued[] {
  const i = q.findIndex((x) => x.id === id);
  const j = i + delta;
  if (i < 0 || j < 0 || j >= q.length) return q;
  const out = [...q];
  [out[i], out[j]] = [out[j]!, out[i]!];
  return out;
}

/** Met un message en tête : il partira le premier. */
export function promote(q: Queued[], id: number): Queued[] {
  const m = q.find((x) => x.id === id);
  return m ? [m, ...q.filter((x) => x.id !== id)] : q;
}

export type Drain = { send: Queued; rest: Queued[] } | null;

/**
 * Faut-il envoyer le premier message ? Oui quand la connexion est ouverte, qu'aucun tour ne tourne, qu'aucune carte
 * n'attend, que la file n'est pas en pause et qu'elle n'est pas vide.
 */
export function drain(q: Queued[], s: { running: boolean; open: boolean; cards: number; paused: boolean }): Drain {
  if (s.running || !s.open || s.cards > 0 || s.paused || q.length === 0) return null;
  return { send: q[0]!, rest: q.slice(1) };
}

/**
 * Les files, une par conversation : un message en attente appartient à la conversation où il a été écrit. Changer de
 * conversation (ou de page) le laisse là ; il ne part jamais ailleurs, et part au retour si le tour est fini.
 */
export type Waiting = { items: Queued[]; paused: boolean };
export const NOTHING: Waiting = { items: [], paused: false };

export function patchWaiting(all: Record<string, Waiting>, key: string, f: (w: Waiting) => Waiting): Record<string, Waiting> {
  const next = f(all[key] ?? NOTHING);
  const { [key]: _, ...rest } = all;
  // Une file vide n'est plus en pause, et ne laisse pas de trace.
  return next.items.length === 0 ? rest : { ...rest, [key]: next };
}
