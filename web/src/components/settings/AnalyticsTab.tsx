"use client";

import { MyUsage } from "./MyUsage";
import { tr } from "@/lib/i18n";
import { useState } from "react";
import { Err, Stat, useLoad } from "./common";
import { decimal } from "@/lib/numbers";
import { cachedShare, compact, usage } from "@/lib/settings";
import { buckets } from "@/lib/daily";
import { DayBars } from "../DayBars";
import { MonthPanel } from "./MonthPanel";
import { ProviderBudgets } from "./ProviderBudgets";
import { RatingsPanel } from "./RatingsPanel";

export function AnalyticsTab() {
  const [days, setDays] = useState(30);
  const u = useLoad(() => usage(days), [days]);
  const d = u.data;
  const cached = d ? cachedShare(d.totals.total_input, d.totals.total_cache_read) : null;
  return (
    <div className="stack-lg">
      <MyUsage />
      <MonthPanel />
      <ProviderBudgets />
      <RatingsPanel />
      <Err text={u.err} />
      <div className="page-head">
        <div className="card-title">{tr("Usage")}</div>
        <select className="input narrow" aria-label={tr("Période")} value={days} onChange={(e) => setDays(Number(e.target.value))}>
          {[7, 30, 90, 365].map((n) => (
            <option key={n} value={n}>
              {n}{" "}{tr("jours")}
            </option>
          ))}
        </select>
      </div>
      {d && (
        <>
          <div className="stats">
            <Stat label="sessions" value={compact(d.totals.total_sessions)} />
            <Stat label={tr("appels au modèle")} value={compact(d.totals.total_api_calls)} />
            <Stat label={tr("jetons en entrée")} value={compact(d.totals.total_input)} />
            {cached !== null && <Stat label={tr("relus du cache")} value={`${cached} %`} hint={tr("La part des jetons en entrée que le fournisseur avait gardée d'un appel précédent, facturée bien moins cher.")} />}
            <Stat label={tr("jetons en sortie")} value={compact(d.totals.total_output)} />
            <Stat label={tr("coût facturé")} value={`${decimal(d.totals.total_actual_cost, 2)} $`} hint={tr("Le montant que les fournisseurs rapportent avoir facturé.")} />
          </div>
          <section className="panel">
            <div className="card-title">{tr("Jetons par jour")}</div>
            {d.daily.length === 0 ? (
              <div className="muted small">{tr("Aucune activité sur la période.")}</div>
            ) : (
              <DayBars
                label={tr("Jetons par jour")}
                bars={buckets(d.daily, days).map((b) => {
                  const sum = (f: (x: (typeof b.days)[number]) => number) => b.days.reduce((n, x) => n + f(x), 0);
                  const [input, output] = [sum((x) => x.input_tokens), sum((x) => x.output_tokens)];
                  return { key: b.key, label: b.label, value: input, out: output, title: tr("{0} : {1} en entrée, {2} en sortie, {3} session(s)", b.label, compact(input), compact(output), sum((x) => x.sessions)) };
                })}
              />
            )}
            <div className="legend muted small">
              <span><i className="sw in" />{" "}{tr("entrée")}</span>
              <span><i className="sw out" />{" "}{tr("sortie")}</span>
            </div>
          </section>
          <section className="panel">
            <div className="card-title">{tr("Par modèle")}</div>
            <div className="tbl-wrap">
            <table className="tbl">
              <thead>
                <tr>
                  <th>{tr("Modèle")}</th>
                  <th>{tr("Sessions")}</th>
                  <th>{tr("Appels")}</th>
                  <th>{tr("Entrée")}</th>
                  <th>{tr("Sortie")}</th>
                </tr>
              </thead>
              <tbody>
                {d.by_model.map((m) => (
                  <tr key={m.model}>
                    <td>{m.model}</td>
                    <td>{m.sessions}</td>
                    <td>{m.api_calls}</td>
                    <td>{compact(m.input_tokens)}</td>
                    <td>{compact(m.output_tokens)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            </div>
          </section>
        </>
      )}
    </div>
  );
}
