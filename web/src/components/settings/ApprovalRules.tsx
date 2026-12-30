"use client";

import { agentName } from "@/lib/agentName";
import { tr } from "@/lib/i18n";
import { ago } from "@/lib/sessions";
import { rulePlace } from "@/lib/approval";
import { getApprovalRules, removeApprovalRule } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { Icon } from "../Icon";
import { Info } from "../Info";
import { Err, useLoad } from "./common";

/** Les règles « ne plus demander » de la personne, faites depuis les cartes d'approbation. Absent tant qu'il n'y en a pas. */
export function ApprovalRules() {
  const r = useLoad(getApprovalRules);
  const rules = r.data?.rules ?? [];
  if (!rules.length) return null;
  const remove = (id: string) => removeApprovalRule(id).then(r.reload, (e: unknown) => r.setErr(errorText(e)));
  return (
    <section className="panel form" aria-label={tr("Vos règles d'approbation")}>
      <div className="card-title">
        {tr("Vos règles d'approbation")} <Info about={tr("Vos règles d'approbation")}>{tr("Les commandes pour lesquelles vous avez choisi « ne plus demander ». Elles ne valent que pour vos conversations. Retirez-en une, et neo demande à nouveau.")}</Info>
      </div>
      <Err text={r.err} />
      <ul className="rows">
        {rules.map((x) => (
          <li key={x.id}>
            <div className="row-main static">
              <code>{x.command}</code>
              <span className="muted small">
                {[x.profile && agentName(x.profile), rulePlace(x.place), x.used_at ? tr("servie {0} fois, {1}", x.used, ago(x.used_at)) : tr("pas encore servie")].filter(Boolean).join(" · ")}
              </span>
            </div>
            <button type="button" className="icon-btn" aria-label={tr("Retirer {0}", x.command)} title={tr("Retirer {0}", x.command)} onClick={() => void remove(x.id)}>
              <Icon name="trash" size={16} />
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
