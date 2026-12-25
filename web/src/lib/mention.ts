import { tr } from "@/lib/i18n";
// Mentions `@` dans le composeur : on tape `@` puis un bout de nom, une liste propose les agents et les conversations
// récentes, Entrée ou un clic insère la référence. Pures (testées dans mention.test.ts).

export type Mention = { kind: "agent" | "session"; id: string; label: string };

/** Le `@mot` sous le curseur : début (sur le `@`) et ce qui est tapé après. `null` hors mention (le `@` doit commencer un mot : pas dans une adresse e-mail). */
export function mentionAt(text: string, caret: number): { start: number; query: string } | null {
  const before = text.slice(0, caret);
  const m = /(^|\s)@([^\s@]{0,40})$/.exec(before);
  if (!m) return null;
  return { start: caret - m[2]!.length - 1, query: m[2]! };
}

const norm = (s: string) => s.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase();

/** Les propositions : agents d'abord, puis conversations ; la requête est cherchée dans le libellé (sans accents ni casse). Huit au plus. */
export function candidates(query: string, agents: Mention[], sessions: Mention[]): Mention[] {
  const q = norm(query);
  const keep = (m: Mention) => !q || norm(m.label).includes(q);
  return [...agents.filter(keep), ...sessions.filter(keep)].slice(0, 8);
}

/** Le texte inséré : `@nom` pour un agent, une référence lisible et sans ambiguïté pour une conversation. */
export function mentionText(m: Mention): string {
  return m.kind === "agent" ? `@${m.id}` : tr("« {0} » (conversation {1})", m.label.replace(/[«»\n]/g, " ").trim(), m.id);
}

/** Remplace `@requête` (de `start` au curseur) par la mention et un espace ; rend le nouveau texte et la position du curseur. */
export function applyMention(text: string, start: number, caret: number, m: Mention): { text: string; caret: number } {
  const ins = `${mentionText(m)} `;
  return { text: text.slice(0, start) + ins + text.slice(caret), caret: start + ins.length };
}
