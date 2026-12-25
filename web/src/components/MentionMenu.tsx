"use client";

import { tr } from "@/lib/i18n";
import { candidates, type Mention } from "@/lib/mention";

/** La liste des propositions sous le `@` en cours ; le clavier est géré par le composeur (flèches, Entrée, Échap). */
export function MentionMenu({ query, agents, sessions, index, onPick }: { query: string; agents: Mention[]; sessions: Mention[]; index: number; onPick: (m: Mention) => void }) {
  const list = candidates(query, agents, sessions);
  if (list.length === 0) return null;
  return (
    <ul className="mention-menu" role="listbox" aria-label={tr("Mentions")}>
      {list.map((m, i) => (
        <li key={`${m.kind}:${m.id}`} role="option" aria-selected={i === index}>
          <button type="button" className={i === index ? "on" : ""} onMouseDown={(e) => (e.preventDefault(), onPick(m))}>
            <span className="badge">{m.kind === "agent" ? "agent" : "conversation"}</span> {m.label}
          </button>
        </li>
      ))}
    </ul>
  );
}
