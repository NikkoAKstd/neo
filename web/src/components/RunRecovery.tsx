"use client";

import { tr } from "@/lib/i18n";
import { stepLabel, unknownSteps, type InterruptedRun } from "@/lib/interrupted";
import { useConv } from "@/lib/useConversation";
import { Icon } from "./Icon";

/**
 * Le dernier tour a été coupé (redémarrage, mise à jour, plantage) : ce qu'on sait de ses appels, et ce qu'on peut en
 * faire. Rien ne repart tout seul, et un appel au résultat inconnu doit être tranché avant de reprendre.
 */
export function RunRecovery({ run }: { run: InterruptedRun }) {
  const conv = useConv();
  const unknown = unknownSteps(run);
  return (
    <div className="card run-recovery" role="region" aria-label={tr("Tour interrompu")}>
      <div className="card-title">
        <Icon name="alert" size={16} />
        <span>{tr("Le dernier tour a été interrompu")}</span>
      </div>
      <p className="card-desc">
        {unknown.length > 0
          ? tr("Vérifiez si les appels au résultat inconnu ont eu lieu avant de reprendre. Rien n'est relancé tout seul.")
          : tr("La reprise continue la demande sans rejouer ce qui est terminé.")}
      </p>
      {run.steps.length > 0 && (
        <ul className="run-steps">
          {run.steps.map((s) => (
            <li key={s.step} className={s.status === "unknown_outcome" ? "unknown" : undefined}>
              <code>{s.tool}</code>
              <span className="muted">{stepLabel(s.status)}</span>
              {s.status === "unknown_outcome" && (
                <span className="run-step-actions">
                  <button className="btn" onClick={() => void conv.reconcileRun(s.step, true)}>{tr("Il a eu lieu")}</button>
                  <button className="btn" onClick={() => void conv.reconcileRun(s.step, false)}>{tr("Il n'a pas eu lieu")}</button>
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
      <div className="card-actions">
        <button className="btn primary" disabled={unknown.length > 0} onClick={() => void conv.resumeRun()}>{tr("Reprendre")}</button>
        <button className="btn ghost" onClick={() => void conv.abandonRun()}>{tr("Abandonner")}</button>
      </div>
    </div>
  );
}
