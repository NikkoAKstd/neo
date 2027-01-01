"use client";

import { tr } from "@/lib/i18n";
import { exportRatings, goodShare, MIN_RATINGS, ratingTotals } from "@/lib/ratingTotals";
import { useLoad } from "./common";

/** How answers were rated, per agent and model. Only administrators are answered; nothing shows otherwise. */
export function RatingsPanel() {
  const r = useLoad(ratingTotals);
  const rows = r.data ?? [];
  if (!rows.length) return null;
  return (
    <section className="panel form">
      <div className="card-title">{tr("Notes des réponses")}</div>
      <p className="muted small">{tr("Toutes les notes gardées, par agent et par modèle. La part de bonnes réponses s'affiche à partir de {0} notes.", MIN_RATINGS)}</p>
      <div className="tbl-wrap">
        <table className="tbl tbl-cards">
          <thead>
            <tr>
              <th>{tr("Agent")}</th>
              <th>{tr("Modèle")}</th>
              <th>{tr("Notes")}</th>
              <th>{tr("Bonnes réponses")}</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((t) => {
              const share = goodShare(t);
              return (
                <tr key={`${t.agent} ${t.model}`}>
                  <td>{t.agent}</td>
                  <td data-label={tr("Modèle")}>{t.model}</td>
                  <td data-label={tr("Notes")}>{t.count}</td>
                  <td data-label={tr("Bonnes réponses")}>{share === null ? "—" : `${share} %`}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <div>
        <button type="button" className="btn" onClick={() => void exportRatings().catch(() => undefined)}>
          {tr("Exporter en JSON")}
        </button>
      </div>
    </section>
  );
}
