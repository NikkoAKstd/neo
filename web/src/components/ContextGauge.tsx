"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { arcLength, contextAdvice, contextTone } from "@/lib/context";
import { formatTokens } from "@/lib/models";

const R = 8;

/**
 * Anneau de contexte dans l'en-tête : il se remplit, passe à l'ambre à 70 % puis au rouge à 85 %. Un clic donne les
 * jetons, un conseil et le bouton pour compresser tout de suite, avant la compression automatique.
 */
export function ContextGauge({ pct, used, max, busy, onCompress }: {
  pct: number;
  used?: number;
  max?: number;
  busy?: boolean;
  onCompress: () => Promise<void> | void;
}) {
  const [open, setOpen] = useState(false);
  const [working, setWorking] = useState(false);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const tone = contextTone(pct);
  const value = Math.round(pct);

  useLayoutEffect(() => {
    if (!open) return;
    const r = btn.current?.getBoundingClientRect();
    if (!r) return;
    // Aligné sur le bord droit du bouton, mais gardé entièrement dans l'écran (mobile : le bouton est loin du bord droit).
    const w = Math.min(300, window.innerWidth - 16);
    setPos({ left: Math.min(Math.max(8, r.right - w), window.innerWidth - w - 8), top: r.bottom + 8 });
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

  const compress = async () => {
    setWorking(true);
    try {
      await onCompress();
    } finally {
      setWorking(false);
      setOpen(false);
    }
  };

  return (
    <>
      <button ref={btn} type="button" className={`ctxg ${tone}`} aria-haspopup="dialog" aria-expanded={open} aria-label={tr("Contexte utilisé : {0} %", value)} title={tr("Contexte utilisé : {0} %", value)} onClick={() => setOpen((o) => !o)}>
        <svg width="22" height="22" viewBox="0 0 22 22" aria-hidden="true">
          <circle className="ctxg-track" cx="11" cy="11" r={R} />
          <circle className="ctxg-arc" cx="11" cy="11" r={R} strokeDasharray={`${arcLength(pct, R)} ${arcLength(100, R)}`} transform="rotate(-90 11 11)" />
        </svg>
        <span className="ctxg-num">{value} %</span>
      </button>
      {open &&
        pos &&
        createPortal(
          <div ref={pop} role="dialog" aria-label={tr("Contexte de la conversation")} className={`ctxg-pop ${tone}`} style={{ left: pos.left, top: pos.top }}>
            <div className="ctxg-head">
              <b>{tr("Contexte")}</b>
              <span className="muted">
                {used && max ? tr("{0} sur {1} jetons", formatTokens(used), formatTokens(max)) : `${value} %`}
              </span>
            </div>
            <div className="ctxg-bar" aria-hidden="true">
              <span style={{ transform: `scaleX(${Math.min(100, pct) / 100})` }} />
              <i style={{ left: "70%" }} />
              <i style={{ left: "85%" }} />
            </div>
            <p role="status">{contextAdvice(pct)}</p>
            <button type="button" className={`btn${tone === "ok" ? "" : " primary"}`} disabled={busy || working} onClick={() => void compress()}>
              {working ? <span className="spinner" aria-hidden="true" /> : null}
              {tr("Compresser maintenant")}
            </button>
            {busy && <p className="muted small">{tr("Disponible quand le tour en cours est fini.")}</p>}
          </div>,
          document.body,
        )}
    </>
  );
}
