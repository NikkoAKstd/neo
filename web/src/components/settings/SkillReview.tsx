"use client";

import { useState } from "react";
import { askConfirm } from "../Dialogs";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { skillLifecycleAction, skillLifecycleDetail, type SkillEvent } from "@/lib/settings";
import { Err, useLoad } from "./common";

/** Les états d'une version d'un skill écrit par l'agent (voir docs/skills.md). */
export const SKILL_STATES: Record<string, string> = {
  proposed: "En attente de revue",
  reviewed: "Relu",
  evaluated: "Évalué",
  active: "Actif",
  deprecated: "Retiré",
  revoked: "Révoqué",
};

const when = (ms: number) => new Date(ms).toLocaleString();

function outcome(e: SkillEvent) {
  const ev = e.details?.evaluation;
  if (!ev) return null;
  const failures = (ev.results?.cases ?? []).filter((c) => !c.passed).map((c) => `${c.case} : ${c.failures.join(", ")}`);
  return <span className="muted small">{ev.passed ? tr("Évaluation réussie") : `${tr("Évaluation échouée")} · ${failures.join(" ; ")}`}</span>;
}

/** La revue d'un skill de l'agent : d'où vient la version, ce que les contrôles ont trouvé, son histoire, et les décisions. */
export function SkillReview({ name, onChanged, onClose }: { name: string; onChanged: () => void; onClose: () => void }) {
  const detail = useLoad(() => skillLifecycleDetail(name), [name]);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const r = detail.data?.record;
  const history = detail.data?.history ?? [];
  const fixtures = detail.data?.fixtures;
  const blocking = (r?.checks ?? []).some((c) => c.blocking);
  const earlier = history.some((e) => e.to === "active" && e.hash !== r?.hash);

  const act = (action: "decide" | "evaluate" | "rollback", to?: string) => {
    if (!r) return;
    setBusy(true);
    skillLifecycleAction(action, { name, hash: r.hash, to })
      .then(() => setErr(""))
      .catch((e) => setErr(errorText(e)))
      .finally(() => {
        setBusy(false);
        detail.reload();
        onChanged();
      });
  };
  const confirmed = (title: string, ok: string, then: () => void, danger = false) => void askConfirm({ title, ok, danger }).then((yes) => void (yes && then()));

  return (
    <section className="panel form" aria-label={tr("Revue du skill {0}", name)}>
      <div className="card-title">{tr("Revue du skill {0}", name)}</div>
      <Err text={err || detail.err} />
      {r && (
        <>
          <div>
            <span className="pill">{tr(SKILL_STATES[r.state] ?? r.state)}</span>{" "}
            <span className="muted small">
              {tr("version {0}", r.version)} · {r.creator}
              {r.model ? ` · ${r.model}` : ""} · {when(r.updated_at)}
            </span>
          </div>
          {r.checks.length > 0 && (
            <ul className="rows">
              {r.checks.map((c, i) => (
                <li key={i}>
                  <div className="row-main static">
                    <span>
                      <span className="pill">{c.blocking ? tr("bloquant") : tr("à savoir")}</span> <code>{c.line ? `${c.file}:${c.line}` : c.file}</code>
                    </span>
                    <span className="muted small">{c.message}</span>
                  </div>
                </li>
              ))}
            </ul>
          )}
          <div className="card-actions">
            {["proposed", "reviewed", "evaluated", "deprecated"].includes(r.state) && (
              <button type="button" className="btn primary" disabled={busy} onClick={() => (blocking ? confirmed(tr("Activer {0} malgré les constats ?", name), tr("Activer"), () => act("decide", "active"), true) : act("decide", "active"))}>
                {tr("Activer")}
              </button>
            )}
            {r.state === "proposed" && (
              <button type="button" className="btn" disabled={busy} onClick={() => act("decide", "reviewed")}>
                {tr("Marquer comme relu")}
              </button>
            )}
            {fixtures?.cases != null && r.state !== "revoked" && (
              <button type="button" className="btn" disabled={busy} onClick={() => act("evaluate")}>
                {tr("Évaluer ({0} cas)", fixtures.cases)}
              </button>
            )}
            {earlier && (
              <button type="button" className="btn" disabled={busy} onClick={() => confirmed(tr("Revenir à la version précédente de {0} ?", name), tr("Revenir"), () => act("rollback"))}>
                {tr("Version précédente")}
              </button>
            )}
            {r.state === "active" && (
              <button type="button" className="btn" disabled={busy} onClick={() => act("decide", "deprecated")}>
                {tr("Retirer du service")}
              </button>
            )}
            {r.state !== "revoked" && (
              <button type="button" className="btn danger" disabled={busy} onClick={() => confirmed(tr("Révoquer cette version de {0} ? Elle ne pourra plus être activée.", name), tr("Révoquer"), () => act("decide", "revoked"), true)}>
                {tr("Révoquer")}
              </button>
            )}
            <button type="button" className="btn ghost" onClick={onClose}>
              {tr("Fermer")}
            </button>
          </div>
          {fixtures?.error && <div className="banner" role="status">{fixtures.error}</div>}
          <details>
            <summary>{tr("Historique")}</summary>
            <ul className="rows">
              {history.map((e, i) => (
                <li key={i}>
                  <div className="row-main static">
                    <span>
                      <b>{tr(SKILL_STATES[e.to] ?? e.to)}</b> <span className="muted small">{tr("version {0}", e.version)} · {e.actor} · {when(e.at)}</span>
                    </span>
                    <span className="muted small">{e.reason}</span>
                    {outcome(e)}
                  </div>
                </li>
              ))}
            </ul>
          </details>
        </>
      )}
    </section>
  );
}
