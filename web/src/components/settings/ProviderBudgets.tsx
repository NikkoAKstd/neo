"use client";

import { serverSaid } from "@/lib/serverText";
import { intlLocale, tr } from "@/lib/i18n";
import { providerBalances, type ProviderBalance, type ProviderBudgetRow } from "@/lib/settings";
import { Err, useLoad } from "./common";
import { Info } from "../Info";

function money(n: number, cur: string): string {
  if (Math.abs(n) < 0.005) n = 0; // jamais « -0,00 $ »
  try {
    return new Intl.NumberFormat(intlLocale(), { style: "currency", currency: cur, currencyDisplay: "narrowSymbol" }).format(n);
  } catch {
    return `${n.toFixed(2)} ${cur}`;
  }
}

const usd = (n: number) => money(n, "USD");

function Meter({ label, used, total }: { label: string; used: number; total: number }) {
  const pct = total > 0 ? Math.min(100, Math.max(0, (used / total) * 100)) : 0;
  return (
    <div
      className={`meter${pct >= 90 ? " hot" : ""}`}
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={total}
      aria-valuenow={Math.min(used, total)}
      aria-valuetext={`${Math.round(pct)} %`}
    >
      <span style={{ width: `${pct}%` }} />
    </div>
  );
}

function Balance({ b }: { b: ProviderBalance }) {
  return (
    <div className="bal">
      <div className="bal-amount">
        <b>{money(b.remaining, b.currency)}</b> <span className="muted small">{tr("restant")}</span>
      </div>
      {b.note && <div className="muted small">{serverSaid(b.note)}</div>}
      {b.total != null && b.used != null && b.total > 0 && (
        <>
          <Meter label={tr("Consommé sur {0}", money(b.total, b.currency))} used={b.used} total={b.total} />
          <div className="muted small">
            {tr("{0} consommés sur {1}", money(b.used, b.currency), money(b.total, b.currency))}
          </div>
        </>
      )}
    </div>
  );
}

function Row({ p }: { p: ProviderBudgetRow }) {
  return (
    <li className="prov-bud">
      <div className="prov-bud-head">
        <b>{p.name}</b> <span className="muted small">{p.kind}</span>
        {!!p.aliases?.length && <div className="muted small">{tr("Même compte que : {0}", p.aliases.join(", "))}</div>}
      </div>
      <div className="prov-bud-bal">
        {p.status === "ok" && p.balances.map((b, i) => <Balance key={i} b={b} />)}
        {p.status === "unsupported" && <span className="muted small">{tr("Solde non publié : voir sa console.")}</span>}
        {p.status === "na" && <span className="muted small">{tr("Facturé ailleurs")}</span>}
        {p.status === "error" && <span className="error small" role="status">{serverSaid(p.error ?? "")}</span>}
      </div>
      <dl className="prov-bud-spent small">
        <div>
          <dt className="muted">{tr("Dépensé aujourd'hui")}</dt>
          <dd><Spent total={p.spent_today_usd} estimated={p.estimated_today_usd} /></dd>
        </div>
        <div>
          <dt className="muted">{tr("Sur 30 jours")}</dt>
          <dd><Spent total={p.spent_30d_usd} estimated={p.estimated_30d_usd} /></dd>
        </div>
      </dl>
    </li>
  );
}

/** Ce que le fournisseur a facturé, et à part ce que neo chiffre au tarif faute de montant rapporté. */
function Spent({ total, estimated }: { total: number; estimated: number }) {
  return (
    <>
      {usd(total - (estimated ?? 0))}
      {estimated > 0 && <div className="muted">{tr("+ {0} estimés", usd(estimated))}</div>}
    </>
  );
}

/** Ce qu'il reste chez chaque provider (quand il le publie) et ce que neo y a dépensé. */
export function ProviderBudgets() {
  const q = useLoad(providerBalances, []);
  const d = q.data;
  const cap = d?.budget.daily_usd ?? null;
  return (
    <section className="panel stack-sm" aria-label={tr("Budgets des providers")}>
      <div className="page-head">
        <div className="card-title">{tr("Budgets des providers")} <Info about={tr("Budgets des providers")}>{tr("Soldes lus chez OpenRouter, DeepSeek et Moonshot ; les dépenses viennent du registre local, au coût facturé. Les appels sans montant rapporté sont estimés au tarif du catalogue, sans remise de cache.")}</Info></div>
        <button type="button" className="btn" onClick={q.reload}>
          {tr("Actualiser")}
        </button>
      </div>
      <Err text={q.err} />
      {!d && !q.err && <div className="muted small" role="status">{tr("Lecture des soldes…")}</div>}
      {d && cap != null && (
        <div className="stack-sm">
          <div className="small">
            {tr("Plafond du jour : {0} dépensés sur {1}", usd(d.budget.spent_today_usd), usd(cap))}
          </div>
          <Meter label={tr("Plafond du jour")} used={d.budget.spent_today_usd} total={cap} />
        </div>
      )}
      {d && (
        <ul className="prov-bud-list">
          {d.providers.map((p) => (
            <Row key={p.name} p={p} />
          ))}
        </ul>
      )}
    </section>
  );
}
