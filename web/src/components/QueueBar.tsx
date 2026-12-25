"use client";

import { tr } from "@/lib/i18n";
import type { Queued } from "@/lib/queue";
import { Icon } from "./Icon";

/**
 * Les messages en attente, au-dessus du composer : ils partent un par un à la fin du tour. On peut les remonter, les
 * passer devant (« Envoyer maintenant » interrompt le tour en cours) ou les retirer. Après un arrêt ou une erreur la
 * file se met en pause et attend « Reprendre ».
 */
export function QueueBar({ items, paused, running, onRemove, onUp, onNow, onResume, onClear }: {
  items: Queued[];
  paused: boolean;
  running: boolean;
  onRemove: (id: number) => void;
  onUp: (id: number) => void;
  onNow: (id: number) => void;
  onResume: () => void;
  onClear: () => void;
}) {
  if (items.length === 0) return null;
  return (
    <div className={`qbar${paused ? " paused" : ""}`} role="region" aria-label={tr("Messages en attente")}>
      <div className="qbar-head">
        <span>
          {paused ? tr("File en pause") : tr("{0} message{1} en attente", items.length, items.length > 1 ? "s" : "")}
          {paused && <span className="muted"> · {items.length}{" "}{tr("en attente")}</span>}
        </span>
        <span className="qbar-tools">
          {paused && (
            <button type="button" className="btn ghost" onClick={onResume}>
              {tr("Reprendre")}
            </button>
          )}
          <button type="button" className="btn ghost" onClick={onClear}>
            {tr("Tout retirer")}
          </button>
        </span>
      </div>
      <ol className="qbar-list">
        {items.map((m, i) => (
          <li key={m.id} className="qbar-item">
            <span className="qbar-n" aria-hidden="true">{i + 1}</span>
            <span className="qbar-text" title={m.text}>{m.text}</span>
            <span className="qbar-actions">
              {i > 0 && (
                <button type="button" className="icon-btn" aria-label={tr("Remonter le message {0}", i + 1)} title={tr("Remonter")} onClick={() => onUp(m.id)}>
                  <Icon name="chevronUp" size={15} />
                </button>
              )}
              <button type="button" className="btn ghost" title={running ? tr("Interrompt le tour en cours puis envoie ce message") : tr("Envoyer ce message maintenant")} onClick={() => onNow(m.id)}>
                {running ? tr("Envoyer maintenant") : tr("Envoyer")}
              </button>
              <button type="button" className="icon-btn" aria-label={tr("Retirer le message {0}", i + 1)} title={tr("Retirer")} onClick={() => onRemove(m.id)}>
                <Icon name="close" size={15} />
              </button>
            </span>
          </li>
        ))}
      </ol>
    </div>
  );
}
