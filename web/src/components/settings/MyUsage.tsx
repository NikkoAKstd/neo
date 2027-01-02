"use client";

import { tr } from "@/lib/i18n";
import { maintenance } from "@/lib/maintenance";
import { useLoad } from "./common";

/** Mon usage : ce que la personne a dépensé de ses budgets. Rien quand elle n'a aucune limite. */
export function MyUsage() {
  const m = useLoad(maintenance);
  const budgets = m.data?.budgets;
  const due = m.data?.retention_due_week;
  const held = m.data?.retention_held;
  if (!budgets?.length && !due && !held) return null;
  return (
    <section className="panel form">
      <div className="card-title">{tr("Mon usage")}</div>
      {due ? <p className="small">{tr("Vos conversations supprimées dans les 7 jours par la règle de conservation : {0}", due)}</p> : null}
      {held && <p className="small">{tr("Vos conversations sont conservées sous séquestre : rien n'en est supprimé. Demandez à un administrateur.")}</p>}
      <ul className="rows">
        {(budgets ?? []).map((b) => (
          <li key={b.period}>
            <div className="row-main static">
              <span>
                <b>{b.period === "daily" ? tr("Aujourd'hui") : tr("Ce mois-ci")}</b> <span className={`pill ${b.percent >= 80 ? "paused" : "scheduled"}`}>{b.percent} %</span>
              </span>
              <span className="muted small">
                {b.max_usd > 0 && tr("{0} $ sur {1} $", b.used_usd.toFixed(2), b.max_usd.toFixed(2))}
                {b.max_usd > 0 && b.max_tokens > 0 && " · "}
                {b.max_tokens > 0 && tr("{0} jetons sur {1}", b.used_tokens, b.max_tokens)}
                {b.group && ` · ${tr("limite du groupe {0}", b.group)}`}
              </span>
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}
