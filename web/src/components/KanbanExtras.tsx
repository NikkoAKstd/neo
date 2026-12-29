"use client";

import { askConfirm, askText } from "./Dialogs";
import { useCallback, useEffect, useState } from "react";
import { agentName } from "@/lib/agentName";
import { tr } from "@/lib/i18n";
import { decimal } from "@/lib/numbers";
import { errorText } from "@/lib/rpc";
import {
  activeWorkers,
  archiveBoard,
  boardDiagnostics,
  boardStats,
  COLUMN_LABEL,
  decomposeTask,
  describeAuto,
  downloadAttachment,
  estimateTask,
  exportBoard,
  getOrchestration,
  importBoard,
  putOrchestration,
  reassignTask,
  removeAttachment,
  runInspect,
  runTerminate,
  setProfileDescription,
  specifyTask,
  taskAttachments,
  taskLog,
  updateBoard,
  uploadAttachment,
  type Attachment,
  type BoardStats,
  type DiagnosticRow,
  type Estimate,
  type Orchestration,
  type Task,
  type TaskDetail,
  type Worker,
} from "@/lib/kanban";
import type { ProfileInfo } from "@/lib/projects";

const sizeText = (n: number) => (n >= 1048576 ? tr("{0} Mo", decimal(n / 1048576)) : n >= 1024 ? tr("{0} Ko", Math.round(n / 1024)) : tr("{0} o", n));

/** Les outils d'une tâche, sous ses réglages : IA (spécifier, décomposer, estimer), réassigner, pièces jointes, journal de travail, exécution en cours. */
export function TaskTools({ task, runs, profiles, act }: { task: Task; runs: TaskDetail["runs"]; profiles: ProfileInfo[]; act: (fn: () => Promise<unknown>) => Promise<unknown> }) {
  const [note, setNote] = useState("");
  const [est, setEst] = useState<Estimate | null>(null);
  const [busy, setBusy] = useState("");
  const [files, setFiles] = useState<Attachment[]>([]);
  const [log, setLog] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const [target, setTarget] = useState("");
  const loadFiles = useCallback(() => {
    taskAttachments(task.id).then(setFiles).catch((e) => setErr(errorText(e)));
  }, [task.id]);
  useEffect(loadFiles, [loadFiles]);
  const live = runs.find((r) => r.status === "running");

  const ai = (label: string, fn: () => Promise<{ ok: boolean; reason?: string | null; new_title?: string | null; fanout?: number }>) => {
    setBusy(label);
    setNote("");
    act(async () => {
      const r = await fn();
      setNote(r.ok ? (r.fanout ? tr("{0} sous-tâche(s) créée(s).", r.fanout) : r.new_title ? tr("Titre : {0}", r.new_title) : tr("Fait.")) : (r.reason ?? tr("Le modèle n'a rien produit.")));
    }).finally(() => setBusy(""));
  };

  return (
    <section className="task-tools" aria-label={tr("Outils de la tâche")}>
      <b className="tools-h">{tr("Outils")}</b>
      <div className="card-actions">
        {task.status === "triage" && (
          <>
            <button type="button" className="btn" disabled={!!busy} onClick={() => ai("spec", () => specifyTask(task.id))}>
              {busy === "spec" ? tr("Rédaction…") : tr("Rédiger le cahier des charges")}
            </button>
            <button type="button" className="btn" disabled={!!busy} onClick={() => ai("dec", () => decomposeTask(task.id))}>
              {busy === "dec" ? tr("Découpage…") : tr("Découper avec l'IA")}
            </button>
          </>
        )}
        <button
          type="button"
          className="btn"
          disabled={!!busy}
          onClick={() => {
            setBusy("est");
            estimateTask(task.id).then(setEst).catch((e) => setErr(errorText(e))).finally(() => setBusy(""));
          }}
        >
          {busy === "est" ? tr("Estimation…") : tr("Estimer")}
        </button>
        <button type="button" className="btn ghost" onClick={() => (log === null ? taskLog(task.id).then((l) => setLog(l.exists ? l.content : tr("Aucun journal de travail pour cette tâche."))).catch((e) => setErr(errorText(e))) : setLog(null))}>
          {log === null ? tr("Journal de travail") : tr("Masquer le journal")}
        </button>
      </div>
      {note && <div className="note small" role="status">{note}</div>}
      {est && (
        <div className="note small" role="status" data-content>
          {est.ok ? (
            <>
              {tr("Environ {0} jetons", (est.est_tokens ?? 0).toLocaleString())}
              {est.complexity ? ` · ${tr("complexité")} ${est.complexity}` : ""}
              {est.rationale ? ` — ${est.rationale}` : ""}
            </>
          ) : (
            est.reason
          )}
        </div>
      )}
      {log !== null && <pre className="cmd task-log" tabIndex={0} aria-label={tr("Journal de travail")}>{log}</pre>}
      <label className="small">
        {tr("Réassigner à")}{" "}
        <select
          className="input narrow"
          value={target}
          onChange={(e) => {
            const p = e.target.value;
            setTarget("");
            if (p) void act(() => reassignTask(task.id, p, task.status === "running"));
          }}
        >
          <option value="">{tr("(choisir)")}</option>
          {profiles.filter((p) => p.name !== task.assignee).map((p) => (
            <option key={p.name} value={p.name}>
              {agentName(p.name, p.display_name)}
            </option>
          ))}
        </select>
        {task.status === "running" && <span className="muted"> {tr("(le worker en cours est repris)")}</span>}
      </label>
      {live && (
        <div className="small">
          {tr("Exécution en cours ({0}).", live.profile)}{" "}
          <button
            type="button"
            className="link-btn"
            onClick={() =>
              runInspect(live.id)
                .then((r) => setNote(r.alive ? tr("Le worker est vivant.") : (r.reason ?? tr("Le worker ne répond plus."))))
                .catch((e) => setErr(errorText(e)))
            }
          >
            {tr("vérifier")}
          </button>{" "}
          <button type="button" className="link-btn danger" onClick={() => void askConfirm({ title: tr("Arrêter cette exécution ?"), help: tr("Le travail en cours est interrompu ; la tâche redevient disponible."), ok: tr("Arrêter"), danger: true }).then((ok) => void (ok && act(() => runTerminate(live.id, "web"))))}>
            {tr("arrêter")}
          </button>
        </div>
      )}
      <b className="tools-h">{tr("Pièces jointes")}</b>
      <ul className="att-list">
        {files.map((a) => (
          <li key={a.id} className="small">
            <button type="button" className="link-btn" onClick={() => downloadAttachment(a).catch((e) => setErr(errorText(e)))}>
              {a.filename}
            </button>{" "}
            <span className="muted">{sizeText(a.size)}</span>{" "}
            <button type="button" className="link-btn danger" aria-label={tr("Retirer {0}", a.filename)} onClick={() => void askConfirm({ title: tr("Retirer la pièce jointe {0} ?", a.filename), ok: tr("Retirer"), danger: true }).then((ok) => void (ok && removeAttachment(a.id).then(loadFiles).catch((e) => setErr(errorText(e)))))}>
              {tr("retirer")}
            </button>
          </li>
        ))}
        {files.length === 0 && <li className="muted small">{tr("Aucune pièce jointe.")}</li>}
      </ul>
      <label className="btn small">
        {tr("Joindre un fichier")}
        <input
          type="file"
          hidden
          onChange={(e) => {
            const f = e.target.files?.[0];
            e.target.value = "";
            if (f) void uploadAttachment(task.id, f).then(loadFiles).catch((x) => setErr(errorText(x)));
          }}
        />
      </label>
      {err && <div className="error small">{err}</div>}
    </section>
  );
}

const SEVERITY: Record<string, string> = { critical: tr("critique"), error: tr("erreur"), warning: tr("alerte"), info: tr("info") };

/** Le tableau de bord d'un tableau : chiffres, alertes, workers actifs, orchestration, archive, export et import. */
export function BoardTools({ board, name, profiles, onChanged, onOpen }: { board: string; name: string; profiles: ProfileInfo[]; onChanged: () => void; onOpen: (task: string) => void }) {
  const [stats, setStats] = useState<BoardStats | null>(null);
  const [diag, setDiag] = useState<DiagnosticRow[]>([]);
  const [workers, setWorkers] = useState<Worker[]>([]);
  const [orch, setOrch] = useState<Orchestration | null>(null);
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  const load = useCallback(() => {
    boardStats(board).then(setStats).catch((e) => setErr(errorText(e)));
    boardDiagnostics(board).then((r) => setDiag(r.diagnostics)).catch(() => undefined);
    activeWorkers(board).then((r) => setWorkers(r.workers)).catch(() => undefined);
    getOrchestration().then(setOrch).catch(() => undefined);
  }, [board]);
  useEffect(load, [load]);
  const setO = (patch: Parameters<typeof putOrchestration>[0]) => putOrchestration(patch).then(setOrch).catch((e) => setErr(errorText(e)));

  const doExport = () =>
    exportBoard(board)
      .then((r) => {
        const blob = new Blob([JSON.stringify(r.data, null, 2)], { type: "application/json" });
        const url = URL.createObjectURL(blob);
        const a = document.createElement("a");
        a.href = url;
        a.download = `kanban-${board}.json`;
        document.body.appendChild(a);
        a.click();
        a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
        setNote(tr("Tableau exporté (sans les pièces jointes ni les journaux)."));
      })
      .catch((e) => setErr(errorText(e)));

  return (
    <section className="panel form board-tools" aria-label={tr("Outils du tableau")}>
      {err && <div className="error small">{err}</div>}
      {note && <div className="note small" role="status">{note}</div>}
      {stats && (
        <ul className="today-counts" aria-label={tr("Tâches par statut")}>
          {Object.entries(stats.by_status).map(([k, n]) => (
            <li key={k}>
              <b>{n}</b> {COLUMN_LABEL[k] ?? k}
            </li>
          ))}
          {stats.oldest_ready_age_seconds ? <li className="warn">{tr("la plus ancienne « prête » attend depuis {0} min", Math.round(stats.oldest_ready_age_seconds / 60))}</li> : null}
        </ul>
      )}
      {diag.length > 0 && (
        <>
          <b>{tr("À regarder ({0})", diag.length)}</b>
          <ul className="rows">
            {diag.map((r) => (
              <li key={r.task_id}>
                <button type="button" className="row-main" onClick={() => onOpen(r.task_id)}>
                  <span>
                    <b>{r.task_title}</b> <span className="pill paused">{tr(SEVERITY[r.diagnostics[0]?.severity ?? ""] ?? r.diagnostics[0]?.severity ?? "")}</span>
                  </span>
                  <span className="muted small">{r.diagnostics.map((d) => d.title).join(" · ")}</span>
                </button>
              </li>
            ))}
          </ul>
        </>
      )}
      {workers.length > 0 && (
        <>
          <b>{tr("Workers actifs ({0})", workers.length)}</b>
          <ul className="rows">
            {workers.map((w) => (
              <li key={w.run_id}>
                <button type="button" className="row-main" onClick={() => onOpen(w.task_id)}>
                  <span data-content>{w.task_title}</span>
                  <span className="muted small">{agentName(w.profile)}</span>
                </button>
                <button type="button" className="btn danger" onClick={() => void askConfirm({ title: tr("Arrêter cette exécution ?"), help: tr("Le travail en cours est interrompu ; la tâche redevient disponible."), ok: tr("Arrêter"), danger: true }).then((ok) => void (ok && runTerminate(w.run_id, "web").then(() => { load(); onChanged(); }).catch((e) => setErr(errorText(e)))))}>
                  {tr("Arrêter")}
                </button>
              </li>
            ))}
          </ul>
        </>
      )}
      {orch && (
        <fieldset className="orch">
          <legend>{tr("Orchestration")}</legend>
          <label className="small">
            {tr("Orchestrateur")}{" "}
            <select className="input narrow" value={orch.orchestrator_profile} onChange={(e) => void setO({ orchestrator_profile: e.target.value })}>
              <option value="">{tr("(par défaut : {0})", agentName(orch.resolved_orchestrator_profile))}</option>
              {profiles.map((p) => (
                <option key={p.name} value={p.name}>
                  {agentName(p.name, p.display_name)}
                </option>
              ))}
            </select>
          </label>
          <label className="small">
            {tr("Agent par défaut")}{" "}
            <select className="input narrow" value={orch.default_assignee} onChange={(e) => void setO({ default_assignee: e.target.value })}>
              <option value="">{tr("(par défaut : {0})", agentName(orch.resolved_default_assignee))}</option>
              {profiles.map((p) => (
                <option key={p.name} value={p.name}>
                  {agentName(p.name, p.display_name)}
                </option>
              ))}
            </select>
          </label>
          <label className="check">
            <input type="checkbox" checked={orch.auto_decompose} onChange={(e) => void setO({ auto_decompose: e.target.checked })} /> {tr("Découper automatiquement les tâches à trier")}
          </label>
          <label className="check">
            <input type="checkbox" checked={orch.auto_promote_children} onChange={(e) => void setO({ auto_promote_children: e.target.checked })} /> {tr("Promouvoir les sous-tâches quand leur parent est prêt")}
          </label>
        </fieldset>
      )}
      <ProfileDescriptions profiles={profiles} />
      <div className="card-actions">
        <button type="button" className="btn" onClick={() => void doExport()}>
          {tr("Exporter le tableau")}
        </button>
        <label className="btn">
          {tr("Importer un tableau")}
          <input
            type="file"
            accept="application/json,.json"
            hidden
            onChange={(e) => {
              const f = e.target.files?.[0];
              e.target.value = "";
              if (!f) return;
              f.text()
                .then((t) => importBoard(JSON.parse(t)))
                .then((r) => {
                  setNote(tr("Tableau importé : {0}.", r.board));
                  onChanged();
                })
                .catch((x) => setErr(errorText(x)));
            }}
          />
        </label>
        {board !== "default" && (
          <>
            <button
              type="button"
              className="btn"
              onClick={() => {
                void askText({ title: tr("Renommer le tableau"), label: tr("Nouveau nom du tableau"), value: name, ok: tr("Renommer") }).then(
                  (n) => void (n && n !== name && updateBoard(board, { name: n }).then(onChanged).catch((x) => setErr(errorText(x)))),
                );
              }}
            >
              {tr("Renommer")}
            </button>
            <button type="button" className="btn danger" onClick={() => void askConfirm({ title: tr("Archiver ce tableau ?"), help: tr("Ses tâches sont conservées."), ok: tr("Archiver") }).then((ok) => void (ok && archiveBoard(board).then(onChanged).catch((x) => setErr(errorText(x)))))}>
              {tr("Archiver")}
            </button>
          </>
        )}
      </div>
    </section>
  );
}

/** Ce que chaque agent sait faire, en une phrase : le répartiteur et l'orchestrateur s'en servent pour confier une tâche. */
function ProfileDescriptions({ profiles }: { profiles: ProfileInfo[] }) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState("");
  const [err, setErr] = useState("");
  return (
    <details open={open} onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
      <summary>{tr("Descriptions des agents")}</summary>
      {err && <div className="error small">{err}</div>}
      <ul className="rows">
        {profiles.map((p) => (
          <li key={p.name} className="top">
            <div className="row-main static">
              <b>{agentName(p.name, p.display_name)}</b>
              <input
                className="input"
                aria-label={tr("Description de {0}", p.name)}
                value={text[p.name] ?? p.description ?? ""}
                placeholder={tr("Ce que cet agent sait faire")}
                onChange={(e) => setText({ ...text, [p.name]: e.target.value })}
                onBlur={() => text[p.name] !== undefined && text[p.name] !== (p.description ?? "") && void setProfileDescription(p.name, text[p.name]!).catch((x) => setErr(errorText(x)))}
              />
            </div>
            <button
              type="button"
              className="btn ghost"
              disabled={busy !== ""}
              onClick={() => {
                const has = (text[p.name] ?? p.description ?? "").trim() !== "";
                void (has ? askConfirm({ title: tr("Remplacer la description de {0} ?", p.name), help: tr("Celle qui est écrite est perdue."), ok: tr("Remplacer") }) : Promise.resolve(true)).then((ok) => {
                  if (!ok) return;
                  setBusy(p.name);
                  setErr("");
                  describeAuto(p.name, true)
                    .then((r) => (r.ok ? setText((t) => ({ ...t, [p.name]: r.description ?? "" })) : setErr(r.reason ?? tr("Le modèle n'a rien produit."))))
                    .catch((x) => setErr(errorText(x)))
                    .finally(() => setBusy(""));
                });
              }}
            >
              {busy === p.name ? tr("Rédaction…") : tr("Rédiger avec l'IA")}
            </button>
          </li>
        ))}
      </ul>
    </details>
  );
}
