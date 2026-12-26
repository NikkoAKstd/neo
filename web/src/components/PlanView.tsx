"use client";

import { colon, tr, trn } from "@/lib/i18n";
import { useEffect, useRef, useState } from "react";
import { progress, tree, type Node, type Status, type Step } from "@/lib/plan";
import { Icon } from "./Icon";

const LABEL: Record<Status, string> = { pending: tr("à faire"), in_progress: tr("en cours"), completed: tr("terminée"), cancelled: tr("abandonnée") };

/** La pastille d'une étape : anneau vide, anneau qui tourne, coche, ou tiret barré. Jamais la couleur seule : le libellé est lu. */
export function StepMark({ status }: { status: Status }) {
  return (
    <span className={`smark ${status}`} role="img" aria-label={LABEL[status]}>
      {status === "completed" && <Icon name="check" size={11} />}
    </span>
  );
}

function Rows({ nodes, depth = 0 }: { nodes: Node[]; depth?: number }) {
  return (
    <ul className={`plan-list${depth ? " nested" : ""}`}>
      {nodes.map((n) => (
        <li key={n.id} className={`plan-step ${n.status}`}>
          <StepMark status={n.status} />
          <span className="plan-text">{n.content}</span>
          {n.children.length > 0 && <Rows nodes={n.children} depth={depth + 1} />}
        </li>
      ))}
    </ul>
  );
}

export const PlanList = ({ steps }: { steps: Step[] }) => <Rows nodes={tree(steps)} />;

/** Une barre de progression fine : une cellule par étape, remplie quand elle est terminée. */
export function PlanMeter({ steps }: { steps: Step[] }) {
  const live = steps.filter((s) => s.status !== "cancelled");
  return (
    <span className="plan-meter" aria-hidden="true">
      {live.slice(0, 24).map((s) => (
        <i key={s.id} className={s.status} />
      ))}
    </span>
  );
}

/**
 * Le plan à l'endroit où l'agent l'a écrit ou mis à jour, dans la conversation : « Plan · 3/7 » et la liste. Ouvert
 * pour la dernière mise à jour, replié pour les anciennes ; un clic sur le titre prime.
 */
export function PlanCard({ steps, latest }: { steps: Step[]; latest: boolean }) {
  const p = progress(steps);
  const [pick, setPick] = useState<boolean | null>(null);
  const open = pick ?? latest;
  return (
    <details className={`tool plancard${p.finished ? " finished" : ""}`} open={open} onToggle={(e) => (e.currentTarget as HTMLDetailsElement).open !== open && setPick((e.currentTarget as HTMLDetailsElement).open)}>
      <summary>
        <Icon name="kanban" size={14} />
        <span className="tool-name">{tr("Plan")}</span>
        <span className="plan-count">
          {p.done}/{p.total}
        </span>
        <PlanMeter steps={steps} />
        <Icon name="chevronRight" size={14} className="tool-chev" />
      </summary>
      {steps.length === 0 ? <p className="muted small pad">{tr("Plan vide.")}</p> : <PlanList steps={steps} />}
    </details>
  );
}

/**
 * Le plan courant sous l'en-tête de la conversation : « Plan 3/7 · En cours : … ». Un clic déroule toutes les étapes.
 * Une fois toutes les étapes closes il reste quelques secondes (« Plan terminé »), puis s'efface.
 */
export function PlanBar({ steps }: { steps: Step[] }) {
  const p = progress(steps);
  const [open, setOpen] = useState(false);
  const [gone, setGone] = useState(false);
  const sig = useRef("");
  const key = steps.map((s) => `${s.id}:${s.status}`).join("|");
  useEffect(() => {
    if (key !== sig.current) {
      sig.current = key;
      setGone(false);
    }
    if (!p.finished) return;
    const t = setTimeout(() => setGone(true), 8000);
    return () => clearTimeout(t);
  }, [key, p.finished]);
  if (steps.length === 0 || gone) return null;
  return (
    <div className={`planbar${p.finished ? " finished" : ""}`} role="region" aria-label={tr("Plan en cours")}>
      <button type="button" className="planbar-head" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <Icon name="kanban" size={15} />
        <span className="planbar-title">{p.finished ? tr("Plan terminé") : tr("Plan")}</span>
        <span className="plan-count">
          {p.done}/{p.total}
        </span>
        <PlanMeter steps={steps} />
        <span className="planbar-now">{p.finished ? (p.cancelled ? trn(p.cancelled, "{0} abandonnée", "{0} abandonnées") : "") : p.active ? `${p.active.status === "in_progress" ? tr("En cours") : tr("Ensuite")}${colon()}${p.active.content}` : ""}</span>
        <Icon name="chevronDown" size={14} className={`planbar-chev${open ? " open" : ""}`} />
      </button>
      {open && (
        <div className="planbar-body">
          <PlanList steps={steps} />
        </div>
      )}
    </div>
  );
}
