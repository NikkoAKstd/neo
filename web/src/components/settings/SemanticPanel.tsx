"use client";

import { useEffect, useState } from "react";
import { Info } from "../Info";
import { fmtBytes } from "@/lib/attach";
import { tr } from "@/lib/i18n";
import { formatTokens } from "@/lib/models";
import { errorText } from "@/lib/rpc";
import { pauseSemantic, semanticStatus } from "@/lib/settings";
import { Err, useLoad } from "./common";

const POLL_MS = 5000;

/** L'index de la recherche par le sens : où va le texte, ce qui est fait, ce que ça coûte. */
export function SemanticPanel() {
  const r = useLoad(semanticStatus);
  const [busy, setBusy] = useState(false);
  const title = tr("Recherche par le sens");
  const { reload } = r;
  const d = r.data;
  const moving = !!d?.enabled && (d.working || d.waiting > 0);
  useEffect(() => {
    if (!moving) return;
    const t = setInterval(() => !document.hidden && reload(), POLL_MS);
    return () => clearInterval(t);
  }, [moving, reload]);
  const pause = async (paused: boolean) => {
    setBusy(true);
    await pauseSemantic(paused).then(reload, (e: unknown) => r.setErr(errorText(e)));
    setBusy(false);
  };
  return (
    <section className="panel form" aria-label={title}>
      <div className="card-title">
        {title} <Info about={title}>{tr("La recherche dans les documents trouve aussi ce qui veut dire la même chose que la question. L'index suit les dossiers où l'on cherche, avec les droits de la conversation, et oublie un document supprimé.")}</Info>
      </div>
      <Err text={r.err} />
      {d && !d.enabled && <p className="muted small">{tr("Éteinte : la recherche dans les documents se fait par les mots. Pour l'allumer : Réglages › Configuration, « semantic ».")}</p>}
      {d?.enabled && (
        <>
          {d.host && (
            <p className="small">
              {d.local
                ? tr("Le modèle {0} est sur cette machine : aucun texte n'en sort.", d.model)
                : tr("Tout le texte des documents cherchés est envoyé à {0} (modèle {1}). Les secrets connus sont masqués avant.", d.host, d.model)}
            </p>
          )}
          <div className="muted small">
            {[
              tr("{0} documents indexés, {1} passages, {2}", d.documents, d.passages, fmtBytes(d.bytes)),
              d.waiting > 0 && tr("{0} en attente", d.waiting),
              d.max_tokens_per_day > 0
                ? tr("{0} jetons aujourd'hui sur {1}", formatTokens(d.tokens_today), formatTokens(d.max_tokens_per_day))
                : tr("{0} jetons aujourd'hui", formatTokens(d.tokens_today)),
            ].filter(Boolean).join(" · ")}
          </div>
          {d.budget_reached && <div className="banner" role="status">{tr("Budget du jour atteint : l'index reprend demain. Les mots répondent pour le reste.")}</div>}
          {d.problem && <div className="banner" role="status">{tr("L'index est arrêté : {0}", d.problem)}</div>}
          <div className="row-actions">
            <button type="button" className="btn ghost" disabled={busy} onClick={() => void pause(!d.paused)}>
              {d.paused ? tr("Reprendre l'index") : tr("Mettre l'index en pause")}
            </button>
            {d.paused && <span className="muted small">{tr("En pause : les documents déjà indexés servent encore.")}</span>}
          </div>
        </>
      )}
    </section>
  );
}
