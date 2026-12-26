"use client";

import { useEffect } from "react";
import { fmtDuration } from "@/lib/duration";
import { tr } from "@/lib/i18n";
import { formatTokens } from "@/lib/models";
import { useConv } from "@/lib/useConversation";
import { resumable, stages, workflowStatusLabel, type Workflow } from "@/lib/workflows";
import { Icon } from "./Icon";

/**
 * Le dernier graphe de sous-agents de la conversation : ses étages, l'état de chaque tâche, et de quoi l'arrêter ou le
 * reprendre. Le serveur ne pousse rien à son sujet : tant qu'il tourne, on redemande.
 */
export function WorkflowPanel({ run }: { run: Workflow }) {
  const conv = useConv();
  const running = run.status === "running";
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => void conv.refreshWorkflow(), 2000);
    return () => clearInterval(timer);
  }, [running, conv]);
  return (
    <div className={`card workflow ${run.status}`} role="region" aria-label={tr("Graphe de sous-agents")}>
      <div className="card-title">
        <Icon name="branch" size={16} />
        <span>{run.title || run.run_id}</span>
        <span className="muted">
          {workflowStatusLabel(run.status)}
          {" · "}
          {fmtDuration(run.seconds)}
          {run.tokens > 0 && ` · ${formatTokens(run.tokens)}`}
        </span>
      </div>
      {run.note && <p className="card-desc">{run.note}</p>}
      <ol className="workflow-stages">
        {stages(run.tasks).map((stage, i) => (
          <li key={i}>
            <ul>
              {stage.map((t) => (
                <li key={t.id} className={`workflow-task ${t.status}`}>
                  <code>{t.id}</code>
                  <span className="muted">
                    {workflowStatusLabel(t.status)}
                    {t.verified && ` · ${tr("vérifié")}`}
                    {t.attempts > 1 && ` · ${tr("{0} essais", String(t.attempts))}`}
                  </span>
                  {t.needs.length > 0 && <span className="muted">{tr("après {0}", t.needs.join(", "))}</span>}
                  {t.error && <span className="workflow-error">{t.error}</span>}
                </li>
              ))}
            </ul>
          </li>
        ))}
      </ol>
      <div className="card-actions">
        {running && <button className="btn" onClick={() => void conv.cancelWorkflow()}>{tr("Arrêter")}</button>}
        {resumable(run) && <button className="btn primary" onClick={() => void conv.resumeWorkflow()}>{tr("Reprendre")}</button>}
        {!running && <button className="btn ghost" onClick={() => conv.closeWorkflow()}>{tr("Fermer")}</button>}
      </div>
    </div>
  );
}
