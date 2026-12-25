"use client";

import { useState, type ReactNode } from "react";
import { tr } from "@/lib/i18n";
import { Icon } from "../Icon";

/**
 * Le reste d'un écran de réglages, derrière un bouton « Avancé » : l'écran montre d'abord ce qui sert tout
 * le temps. `open` force l'ouverture sans bouton (recherche en cours) ; `defaultOpen` l'ouvre au départ (une valeur
 * avancée a été modifiée : on ne la cache pas) ; sans rien à cacher, rien ne s'affiche.
 */
export function Advanced({ children, count, open = false, defaultOpen = false, label }: { children: ReactNode; count?: number; open?: boolean; defaultOpen?: boolean; label?: string }) {
  const [on, setOn] = useState(defaultOpen);
  if (count === 0) return null;
  const shown = on || open;
  return (
    <div className="cfg-adv">
      {!open && (
        <button type="button" className="btn ghost cfg-adv-toggle" aria-expanded={shown} onClick={() => setOn(!on)}>
          <Icon name={shown ? "chevronUp" : "chevronDown"} size={15} />
          {label ?? tr("Avancé")}
          {count != null && <span className="muted"> ({count})</span>}
        </button>
      )}
      {shown && <div className="cfg-adv-body">{children}</div>}
    </div>
  );
}
