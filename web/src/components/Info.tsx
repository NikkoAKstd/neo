"use client";

import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { tr } from "@/lib/i18n";
import { Icon } from "./Icon";

/**
 * Une explication à la demande : un bouton « i » à côté d'un titre ou d'un libellé, et une bulle au clic ou au toucher.
 * L'interface n'est pas une documentation : ce qui n'est pas nécessaire pour agir se met ici, jamais en paragraphe.
 * Restent affichés, en une phrase : une perte de données, un coût, un accès accordé.
 * À poser APRÈS le champ s'il est dans un <label> : cliquer un libellé active son premier contrôle.
 */
export function Info({ about, children, text }: { about?: string; children: ReactNode; /** Un bouton écrit (« Détails ») plutôt que l'icône seule. */ text?: string }) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLSpanElement>(null);
  const id = useId();
  const label = about ? tr("En savoir plus : {0}", about) : tr("En savoir plus");

  const close = useCallback((refocus: boolean) => {
    setOpen(false);
    setPos(null);
    if (refocus) btn.current?.focus();
  }, []);

  // Sous le bouton, au-dessus s'il n'y a pas la place ; jamais hors de l'écran.
  useLayoutEffect(() => {
    if (!open || !btn.current || !pop.current) return;
    const r = btn.current.getBoundingClientRect();
    const [w, h] = [pop.current.offsetWidth, pop.current.offsetHeight];
    const up = r.bottom + h + 14 > window.innerHeight && r.top > h + 14;
    setPos({ top: up ? r.top - h - 6 : r.bottom + 6, left: Math.max(12, Math.min(window.innerWidth - w - 12, r.left - (text ? 0 : 12))) });
    pop.current.focus({ preventScroll: true });
  }, [open, text]);

  useEffect(() => {
    if (!open) return;
    const away = (e: Event) => {
      const t = e.target as Node;
      if (!pop.current?.contains(t) && !btn.current?.contains(t)) close(false);
    };
    // Échap ferme la bulle, pas le dialogue ou le panneau qui la contient.
    const esc = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      close(true);
    };
    const resize = () => close(false);
    document.addEventListener("pointerdown", away);
    document.addEventListener("scroll", away, true);
    document.addEventListener("keydown", esc, true);
    window.addEventListener("resize", resize);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("scroll", away, true);
      document.removeEventListener("keydown", esc, true);
      window.removeEventListener("resize", resize);
    };
  }, [open, close]);

  return (
    <span className="info">
      <button
        ref={btn}
        type="button"
        className={text ? "info-btn info-text" : "info-btn"}
        aria-label={text ? undefined : label}
        title={text ? undefined : label}
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        onClick={(e) => {
          e.preventDefault();
          e.stopPropagation();
          if (open) close(false);
          else setOpen(true);
        }}
      >
        {text ?? <Icon name="info" size={16} />}
      </button>
      {open &&
        createPortal(
          <span
            ref={pop}
            id={id}
            role="note"
            aria-label={label}
            tabIndex={-1}
            className="info-pop"
            style={pos ? { top: pos.top, left: pos.left } : { top: 0, left: 0, visibility: "hidden" }}
            // Un clic dans la bulle ne remonte pas (les événements React traversent les portails) à la ligne cliquable d'où elle sort.
            onClick={(e) => e.stopPropagation()}
          >
            {children}
          </span>,
          document.body,
        )}
    </span>
  );
}
