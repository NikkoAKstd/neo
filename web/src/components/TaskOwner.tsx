"use client";

import { useState } from "react";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { hasOwners, ownerAction, type Owned, type OwnerAction } from "@/lib/taskOwner";
import { Info } from "./Info";

/** Au nom de qui une tâche travaille, qui lit ses résultats, et les façons de la passer à quelqu'un. */
export function TaskOwner({ task, base, onChanged }: { task: Owned; base: string; onChanged: () => void }) {
  const [to, setTo] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  if (!hasOwners(task)) return null;
  const run = (action: OwnerAction) => {
    setErr("");
    setBusy(true);
    ownerAction(base, action)
      .then(() => {
        setTo(null);
        onChanged();
      })
      .catch((e) => setErr(errorText(e)))
      .finally(() => setBusy(false));
  };
  const who = task.mine ? tr("À votre nom") : task.owner ? tr("Au nom de {0}", task.owner) : tr("Tâche de l'équipe");
  return (
    <div className="task-owner small">
      <div>
        <span className="pill">{who}</span>{" "}
        <Info about={tr("Au nom de qui la tâche travaille")}>{tr("La tâche travaille avec le rôle, le budget et les comptes de son propriétaire, et lui demande les accords. Une tâche de l'équipe travaille avec l'identité du serveur.")}</Info>
        {task.owner && !task.mine && task.results_hidden && <span className="muted"> {tr("Résultats visibles de son propriétaire seulement.")}</span>}
        {task.owner && task.mine && (
          <label className="sched-in">
            {tr("Résultats visibles de")}{" "}
            <select className="input narrow" value={task.results} disabled={busy} onChange={(e) => run({ results: e.target.value as "owner" | "team" })}>
              <option value="owner">{tr("moi seulement")}</option>
              <option value="team">{tr("l'équipe")}</option>
            </select>
          </label>
        )}
      </div>
      {task.offered ? (
        <div role="status">
          {tr("On vous propose de reprendre cette tâche.")}{" "}
          <button type="button" className="link-btn" disabled={busy} onClick={() => run({ accept: true })}>{tr("Accepter")}</button>{" · "}
          <button type="button" className="link-btn" disabled={busy} onClick={() => run({ accept: false })}>{tr("Refuser")}</button>
        </div>
      ) : task.pending_owner ? (
        <div className="muted">
          {tr("Proposée à {0}, en attente de son accord.", task.pending_owner)}{" "}
          {task.manage && <button type="button" className="link-btn" disabled={busy} onClick={() => run({ accept: false })}>{tr("Retirer la proposition")}</button>}
        </div>
      ) : null}
      {task.manage && to === null && (
        <div>
          {task.administers && !task.mine && <><button type="button" className="link-btn" disabled={busy} onClick={() => run({ owner: "me" })}>{tr("Prendre à mon nom")}</button>{" · "}</>}
          <button type="button" className="link-btn" disabled={busy} onClick={() => setTo("")}>{tr("Confier à quelqu'un")}</button>
          {task.administers && task.owner && <>{" · "}<button type="button" className="link-btn" disabled={busy} onClick={() => run({ owner: "team" })}>{tr("Donner à l'équipe")}</button></>}
        </div>
      )}
      {to !== null && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (to.trim()) run({ owner: to.trim() });
          }}
        >
          <input className="input narrow" autoFocus aria-label={tr("Identifiant de connexion")} placeholder={tr("Identifiant de connexion")} value={to} onChange={(e) => setTo(e.target.value)} />
          <button className="btn" disabled={busy || !to.trim()}>{tr("Proposer")}</button>
          <button type="button" className="btn" onClick={() => setTo(null)}>{tr("Annuler")}</button>
        </form>
      )}
      {err && <div className="error" role="alert">{err}</div>}
    </div>
  );
}
