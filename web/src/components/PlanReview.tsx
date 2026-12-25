"use client";

import { tr } from "@/lib/i18n";
import { useRef, useState } from "react";
import type { PlanReviewCard } from "@/lib/conversation";
import { progress, tree, type Node, type Step } from "@/lib/plan";
import { addStep, editStep, moveStep, removeStep, sameSteps } from "@/lib/planreview";
import { useConv } from "@/lib/useConversation";
import { Icon } from "./Icon";
import { StepMark } from "./PlanView";
import { Info } from "./Info";

function depthOf(steps: Step[], s: Step): number {
  let d = 0;
  let p = s.parent;
  const seen = new Set<string>([s.id]);
  while (p && !seen.has(p)) {
    seen.add(p);
    d++;
    p = steps.find((x) => x.id === p)?.parent;
  }
  return d;
}

/** L'ordre d'affichage : chaque étape suivie de ses sous-étapes (c'est aussi l'ordre renvoyé au serveur). */
function inDisplayOrder(steps: Step[]): Step[] {
  const out: Step[] = [];
  const walk = (n: Node) => {
    const { children, ...step } = n;
    out.push(step);
    children.forEach(walk);
  };
  tree(steps).forEach(walk);
  return out;
}

/**
 * Le plan de l'agent à valider, avant qu'il l'exécute : on peut le lire, corriger le texte d'une étape, les réordonner,
 * en retirer, en ajouter, puis l'accepter (tel quel ou modifié) ou le refuser avec un mot pour l'agent. Valider un plan
 * n'approuve aucune action : chaque action à risque garde sa propre carte.
 */
export function PlanReviewView({ card }: { card: PlanReviewCard }) {
  const conv = useConv();
  const [steps, setSteps] = useState<Step[]>(() => card.steps);
  const [rejecting, setRejecting] = useState(false);
  const [comment, setComment] = useState("");
  const [fresh, setFresh] = useState("");
  const [busy, setBusy] = useState(false);
  const adding = useRef<HTMLInputElement>(null);
  const edited = !sameSteps(card.steps, steps);
  const p = progress(steps);
  const send = (v: Parameters<typeof conv.answerPlan>[1]) => {
    setBusy(true);
    void conv.answerPlan(card, v);
  };

  return (
    <div className="card plan" role="alertdialog" aria-label={tr("Plan à valider")}>
      <div className="card-title">
        <Icon name="kanban" size={16} />
        <span>{tr("Plan à valider")}</span>
        <span className="risk risk-plain">
          {steps.length}{" "}{tr("étape")}{steps.length > 1 ? "s" : ""}
        </span>
        {edited && <span className="risk risk-write">{tr("modifié")}</span>}
      </div>
      <p className="card-desc">{card.first ? tr("L'agent propose ce plan avant de commencer.") : tr("L'agent a modifié son plan.")}{" "}{tr("Rien ne s'exécute avant votre réponse.")}</p>

      <ol className="plan-edit">
        {steps.map((s, i) => (
          <li key={s.id} style={{ marginLeft: `${depthOf(steps, s) * 18}px` }}>
            <StepMark status={s.status} />
            <input
              className="plan-edit-input"
              value={s.content}
              aria-label={tr("Étape {0}", i + 1)}
              onChange={(e) => setSteps((l) => editStep(l, s.id, e.target.value))}
              onBlur={(e) => !e.target.value.trim() && setSteps((l) => editStep(l, s.id, card.steps.find((x) => x.id === s.id)?.content ?? tr("étape")))}
            />
            <span className="plan-edit-tools">
              <button type="button" className="icon-btn" aria-label={tr("Monter l'étape {0}", i + 1)} disabled={i === 0} onClick={() => setSteps((l) => moveStep(l, s.id, -1))}>
                <Icon name="chevronUp" size={14} />
              </button>
              <button type="button" className="icon-btn" aria-label={tr("Descendre l'étape {0}", i + 1)} disabled={i === steps.length - 1} onClick={() => setSteps((l) => moveStep(l, s.id, 1))}>
                <Icon name="chevronDown" size={14} />
              </button>
              <button type="button" className="icon-btn" aria-label={tr("Retirer l'étape {0}", i + 1)} disabled={steps.length <= 1} onClick={() => setSteps((l) => inDisplayOrder(removeStep(l, s.id)))}>
                <Icon name="close" size={14} />
              </button>
            </span>
          </li>
        ))}
      </ol>

      <form
        className="plan-add"
        onSubmit={(e) => {
          e.preventDefault();
          setSteps((l) => addStep(l, fresh));
          setFresh("");
          adding.current?.focus();
        }}
      >
        <input ref={adding} className="input" value={fresh} placeholder={tr("Ajouter une étape…")} aria-label={tr("Nouvelle étape")} onChange={(e) => setFresh(e.target.value)} />
        <button type="submit" className="btn" disabled={!fresh.trim()}>
          <Icon name="plus" size={14} />{" "}{tr("Ajouter")}
        </button>
      </form>

      {rejecting ? (
        <div className="plan-reject">
          <label className="form-label" htmlFor={`rej-${card.id}`}>
            {tr("Dites à l'agent ce qui ne va pas (facultatif)")}
          </label>
          <textarea id={`rej-${card.id}`} className="input" rows={2} value={comment} autoFocus placeholder={tr("Trop large, commencez par…")} onChange={(e) => setComment(e.target.value)} />
          <div className="card-actions">
            <button type="button" className="btn danger" disabled={busy} onClick={() => send({ decision: "reject", comment })}>
              {tr("Refuser le plan")}
            </button>
            <button type="button" className="btn ghost" onClick={() => setRejecting(false)}>
              {tr("Retour")}
            </button>
          </div>
        </div>
      ) : (
        <div className="card-actions">
          <button type="button" className="btn primary" disabled={busy || steps.length === 0} onClick={() => send(edited ? { decision: "edit", steps: inDisplayOrder(steps) } : { decision: "accept" })}>
            {edited ? tr("Accepter mes modifications") : tr("Accepter le plan")}
          </button>
          {edited && (
            <button type="button" className="btn ghost" onClick={() => setSteps(card.steps)}>
              {tr("Annuler mes modifications")}
            </button>
          )}
          <button type="button" className="btn danger" onClick={() => setRejecting(true)}>
            {tr("Refuser…")}
          </button>
        </div>
      )}
      <div className="muted small">
        {p.total}{" "}{tr("étape")}{p.total > 1 ? "s" : ""}{" "}{tr("à suivre")} <Info about={tr("Valider le plan")}>{tr("Valider le plan n'approuve aucune action : chaque action à risque demandera sa propre approbation.")}</Info>
      </div>
    </div>
  );
}
