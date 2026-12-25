"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { resolvePin, type Pin } from "@/lib/pins";
import type { Item } from "@/lib/conversation";
import { Icon } from "./Icon";

/**
 * « Épinglés » : les messages que la personne veut retrouver sans remonter. Un clic va au message, la croix retire
 * le repère. Un message qui n'existe plus (compression de l'historique) reste listé, grisé, jusqu'à ce qu'on le retire.
 */
export function PinsMenu({ pins, items, onJump, onRemove }: { pins: Pin[]; items: Item[]; onJump: (id: number) => void; onRemove: (pin: Pin) => void }) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ right: number; top: number } | null>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    if (!open) return;
    const r = btn.current?.getBoundingClientRect();
    if (r) setPos({ right: Math.max(8, window.innerWidth - r.right), top: r.bottom + 8 });
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const away = (e: Event) => {
      const t = e.target as Node;
      if (!pop.current?.contains(t) && !btn.current?.contains(t)) setOpen(false);
    };
    const esc = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpen(false);
        btn.current?.focus();
      }
    };
    document.addEventListener("pointerdown", away);
    document.addEventListener("keydown", esc);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("keydown", esc);
    };
  }, [open]);
  useEffect(() => {
    if (pins.length === 0) setOpen(false);
  }, [pins.length]);

  if (pins.length === 0) return null;
  const rows = items.map((i) => ({ id: i.id, kind: i.kind, text: i.kind === "user" || i.kind === "assistant" ? i.text : undefined }));
  return (
    <>
      <button ref={btn} type="button" className="pinchip" aria-haspopup="dialog" aria-expanded={open} title={tr("Messages épinglés")} onClick={() => setOpen((o) => !o)}>
        <Icon name="pin" size={14} />
        {pins.length}
      </button>
      {open &&
        pos &&
        createPortal(
          <div ref={pop} role="dialog" aria-label={tr("Messages épinglés")} className="pinpop" style={{ right: pos.right, top: pos.top }}>
            <b>{tr("Épinglés")}</b>
            <ul>
              {pins.map((p) => {
                const at = resolvePin(rows, p);
                return (
                  <li key={`${p.id}-${p.text.slice(0, 20)}`}>
                    <button
                      type="button"
                      className="pinpop-go"
                      disabled={at == null}
                      title={at == null ? tr("Ce message n'est plus dans la conversation") : tr("Aller à ce message")}
                      onClick={() => {
                        if (at != null) {
                          onJump(at);
                          setOpen(false);
                        }
                      }}
                    >
                      <span className="pinpop-role">{p.role === "user" ? tr("Vous") : "Neo"}</span>
                      <span className="pinpop-text">{p.text}</span>
                    </button>
                    <button type="button" className="icon-btn" aria-label={tr("Retirer l'épingle")} onClick={() => onRemove(p)}>
                      <Icon name="close" size={14} />
                    </button>
                  </li>
                );
              })}
            </ul>
          </div>,
          document.body,
        )}
    </>
  );
}
