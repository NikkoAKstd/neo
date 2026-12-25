"use client";

import { tr } from "@/lib/i18n";
import type { SlashCommand } from "@/lib/slash";

/** La liste des commandes sous le `/` en cours ; le clavier est géré par le composeur (flèches, Entrée, Échap). */
export function SlashMenu({ list, index, onPick }: { list: SlashCommand[]; index: number; onPick: (c: SlashCommand) => void }) {
  if (list.length === 0) return null;
  return (
    <ul className="mention-menu slash-menu" role="listbox" aria-label={tr("Commandes")}>
      {list.map((c, i) => (
        <li key={`${c.kind}:${c.name}`} role="option" aria-selected={i === index}>
          <button type="button" className={i === index ? "on" : ""} onMouseDown={(e) => (e.preventDefault(), onPick(c))}>
            <span className="slash-name">/{c.name}</span>
            {c.arg && <span className="slash-arg"> {c.arg}</span>}
            {c.kind !== "native" && <span className="badge">{c.kind === "skill" ? "skill" : tr("perso")}</span>}
            <span className="slash-desc">{c.desc}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}
