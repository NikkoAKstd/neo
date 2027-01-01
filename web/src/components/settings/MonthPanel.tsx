"use client";

import { useRouter } from "next/navigation";
import { useState } from "react";
import { tr } from "@/lib/i18n";
import { monthName, monthReport, shift, thisMonth, versus, type MonthNamed, type MonthSaving } from "@/lib/monthReport";
import { formatUsd } from "@/lib/spend";
import { useConv } from "@/lib/useConversation";
import { Icon } from "../Icon";
import { Info } from "../Info";
import { Err, useLoad } from "./common";

function Conversations({ list }: { list: MonthNamed[] }) {
  const conv = useConv();
  const router = useRouter();
  return (
    <ul className="month-list">
      {list.map((c) => (
        <li key={c.id}>
          <button type="button" className="month-conv" onClick={() => { router.push("/"); void conv.resume(c.id, c.title); }}>
            <span className="ellipsis" data-content>{c.title || tr("Sans titre")}</span>
            <span className="muted small ellipsis">{c.model}</span>
            <span className="mrow-val">{formatUsd(c.usd)}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}

function Spenders({ title, list }: { title: string; list?: Array<{ name: string; usd: number }> }) {
  if (!list?.length) return null;
  const max = Math.max(0.000001, ...list.map((s) => s.usd));
  return (
    <>
      <h3 className="month-h">{title}</h3>
      <ul className="mrows">
        {list.slice(0, 20).map((s) => (
          <li key={s.name} title={s.name}>
            <span className="mrow-name" data-content>{s.name}</span>
            <span className="mrow-track"><span style={{ transform: `scaleX(${s.usd / max})` }} /></span>
            <span className="mrow-val">{formatUsd(s.usd)}</span>
          </li>
        ))}
      </ul>
    </>
  );
}

function Lead({ s }: { s: MonthSaving }) {
  return (
    <li className="month-lead">
      <div>
        <b>{s.from}</b> <Icon name="chevronRight" size={14} /> <b>{s.to}</b>
      </div>
      <div className="small">
        {s.conversations === 1 ? tr("1 conversation courte") : tr("{0} conversations courtes", s.conversations)}{tr(" : ")}
        {tr("{0} au lieu de {1}", formatUsd(s.would_usd), formatUsd(s.usd))}
      </div>
      <details>
        <summary className="small">{tr("Relire les plus chères")}</summary>
        <Conversations list={s.examples} />
      </details>
    </li>
  );
}

/** Le bilan d'un mois : le total, ce qui a pesé, et où un modèle moins cher aurait pu suffire. */
export function MonthPanel() {
  const [month, setMonth] = useState(() => {
    const asked = typeof window === "undefined" ? null : new URLSearchParams(window.location.search).get("month");
    return asked && /^\d{4}-(0[1-9]|1[0-2])$/.test(asked) && asked <= thisMonth() ? asked : thisMonth();
  });
  const r = useLoad(() => monthReport(month), [month]);
  const d = r.data?.month === month ? r.data : null;
  const max = Math.max(0.000001, ...(d?.by_model ?? []).map((m) => m.usd));
  return (
    <section className="panel month" data-tour="month-report">
      <div className="page-head">
        <div className="card-title">
          {tr("Bilan du mois")} <Info about={tr("Bilan du mois")}>{tr("D'après les prix de vos modèles, ou le montant facturé quand le fournisseur le dit. Le détail des conversations supprimées est perdu ; leur coût reste dans le total.")}</Info>
        </div>
        <div className="month-nav">
          <button type="button" className="icon-btn" aria-label={tr("Mois précédent")} onClick={() => setMonth(shift(month, -1))}><Icon name="chevronLeft" size={18} /></button>
          <span aria-live="polite">{monthName(month)}</span>
          <button type="button" className="icon-btn" aria-label={tr("Mois suivant")} disabled={month >= thisMonth()} onClick={() => setMonth(shift(month, 1))}><Icon name="chevronRight" size={18} /></button>
        </div>
      </div>
      <Err text={r.err} />
      {d && (
        <>
          <div className="month-total">
            <span className="stat-v">{formatUsd(d.total_usd)}</span>
            <span className="muted small">{versus(d)}</span>
          </div>
          {d.by_model.length > 0 && (
            <ul className="mrows">
              {d.by_model.slice(0, 6).map((m) => (
                <li key={m.model} title={m.model}>
                  <span className="mrow-name">{m.model}</span>
                  <span className="mrow-track"><span style={{ transform: `scaleX(${m.usd / max})` }} /></span>
                  <span className="mrow-val">{formatUsd(m.usd)}</span>
                </li>
              ))}
            </ul>
          )}
          <Spenders title={tr("Par groupe")} list={d.by_group} />
          <Spenders title={tr("Par personne")} list={d.by_person} />
          {d.savings.length > 0 && (
            <>
              <h3 className="month-h">
                {tr("Un modèle moins cher aurait pu suffire")} <Info about={tr("Un modèle moins cher aurait pu suffire")}>{tr("Seules comptent les conversations courtes, sans outil. C'est une piste : relisez-en une, comparez les deux modèles dans une conversation, ou sur vos cas avec")} <code>neo eval -m</code>.</Info>
              </h3>
              <ul className="month-leads">
                {d.savings.map((s) => <Lead key={s.from} s={s} />)}
              </ul>
            </>
          )}
          {d.conversations.length > 0 && (
            <>
              <h3 className="month-h">{tr("Conversations les plus chères")}</h3>
              <Conversations list={d.conversations} />
            </>
          )}
          {d.unpriced.length > 0 && <div className="muted small">{tr("Sans prix déclaré (non comptés) :")}{" "}{d.unpriced.join(", ")}.</div>}
        </>
      )}
    </section>
  );
}
