"use client";

import { intlLocale, tr } from "@/lib/i18n";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { formatCost, formatPrice, formatTokens, sessionCost } from "@/lib/models";
import { cachedShare, type ModelDetail } from "@/lib/settings";
import { Info } from "./Info";

/**
 * Coût estimé de la session, dans l'en-tête : jetons relus en entrée et produits en sortie (totaux du serveur),
 * au prix déclaré du modèle ACTUEL, ceux relus du cache à leur prix quand il est connu. Sans prix déclaré,
 * la pastille ne montre que les jetons.
 */
export function SessionCost({ input, output, cached, calls, model }: { input?: number; cached?: number; output?: number; calls?: number; model: ModelDetail | null }) {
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

  if (!input && !output) return null;
  const total = (input ?? 0) + (output ?? 0);
  const cost = sessionCost(input, output, cached, model);
  const share = cachedShare(input ?? 0, cached);
  const label = cost != null ? `≈ ${formatCost(cost)}` : `${formatTokens(total)} ${tr("jetons")}`;

  return (
    <>
      <button ref={btn} type="button" className="costchip" aria-haspopup="dialog" aria-expanded={open} title={tr("Coût et jetons de la session")} onClick={() => setOpen((o) => !o)}>
        {label}
      </button>
      {open &&
        pos &&
        createPortal(
          <div ref={pop} role="dialog" aria-label={tr("Coût de la session")} className="costpop" style={{ right: pos.right, top: pos.top }}>
            <b>{tr("Cette session")}</b>
            <dl>
              <div>
                <dt>{tr("Entrée (jetons relus)")}</dt>
                <dd>{(input ?? 0).toLocaleString(intlLocale())}</dd>
              </div>
              {share != null ? (
                <div>
                  <dt>{tr("Relus du cache")}</dt>
                  <dd>{share} %</dd>
                </div>
              ) : null}
              <div>
                <dt>{tr("Sortie")}</dt>
                <dd>{(output ?? 0).toLocaleString(intlLocale())}</dd>
              </div>
              {calls ? (
                <div>
                  <dt>{tr("Appels au modèle")}</dt>
                  <dd>{calls.toLocaleString(intlLocale())}</dd>
                </div>
              ) : null}
              <div className="total">
                <dt>{tr("Coût estimé")}</dt>
                <dd>{cost != null ? formatCost(cost) : "—"}</dd>
              </div>
            </dl>
            <p>
              {model && cost != null
                ? <>{tr("Estimation")} <Info about={tr("Estimation")}>{tr("Au prix déclaré de {0} : {1} l'entrée, {2} la sortie, par million de jetons. Ce que le fournisseur relit de son cache compte à son prix, au plein tarif s'il est inconnu. Un changement de modèle en cours de session est compté au modèle actuel.", model.alias, formatPrice(model.price_input), formatPrice(model.price_output))}</Info></>
                : <>{tr("Aucun prix déclaré pour ce modèle")} <Info about={tr("Aucun prix déclaré pour ce modèle")}>{tr("Ajoutez price_input et price_output dans config.yaml (Réglages > Modèles) pour estimer le coût.")}</Info></>}
            </p>
          </div>,
          document.body,
        )}
    </>
  );
}
