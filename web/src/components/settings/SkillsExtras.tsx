"use client";

import { DiffBlock } from "../TurnSummary";
import { askConfirm } from "../Dialogs";
import { useState } from "react";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { actionStatus, hubScan, hubSources, hubUpdate, hubUpdates, skillProposalAction, skillProposals, type HubHit, type HubScan, type SkillProposal } from "@/lib/settings";
import { Err, useLoad } from "./common";

const STATUS: Record<string, string> = {
  pending: "En attente",
  applied: "Appliquées",
  rejected: "Refusées",
  expired: "Expirées",
  failed: "Échouées",
};

/** Les corrections que le curateur propose aux skills : on lit le diff, puis on approuve ou on refuse (une proposition appliquée se restaure). */
export function ProposalsPanel({ onChanged }: { onChanged: () => void }) {
  const [status, setStatus] = useState("pending");
  const list = useLoad(() => skillProposals(status), [status]);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState("");
  const act = (p: SkillProposal, action: "approve" | "reject" | "restore") => {
    setBusy(p.id);
    skillProposalAction(p.id, action)
      .then(() => {
        setErr("");
        list.reload();
        onChanged();
      })
      .catch((e) => setErr(errorText(e)))
      .finally(() => setBusy(""));
  };
  return (
    <section className="panel form">
      <div className="card-title">{tr("Propositions du curateur")}</div>
      <div className="seg sm" role="group" aria-label={tr("Statut des propositions")}>
        {Object.entries(STATUS).map(([k, label]) => (
          <button key={k} type="button" aria-pressed={status === k} onClick={() => setStatus(k)}>
            {tr(label)}
          </button>
        ))}
      </div>
      <Err text={err || list.err} />
      <ul className="rows">
        {(list.data ?? []).map((p) => (
          <li key={p.id} className="top">
            <div className="row-main static">
              <span>
                <b>{p.title}</b> <span className="pill">{p.kind}</span> <span className="muted small">{p.skill}</span>
              </span>
              <span className="muted small">{p.rationale}</span>
              {p.note && <span className="muted small">{p.note}</span>}
              {p.diff && (
                <details>
                  <summary>{tr("Voir le diff")}</summary>
                  <DiffBlock text={p.diff} />
                </details>
              )}
            </div>
            <div className="row-ctl">
              {p.status === "pending" && (
                <>
                  <button type="button" className="btn primary" disabled={busy === p.id} onClick={() => act(p, "approve")}>
                    {tr("Approuver")}
                  </button>
                  <button type="button" className="btn" disabled={busy === p.id} onClick={() => act(p, "reject")}>
                    {tr("Refuser")}
                  </button>
                </>
              )}
              {p.restorable && (
                <button type="button" className="btn" disabled={busy === p.id} onClick={() => void askConfirm({ title: tr("Restaurer la version précédente de {0} ?", p.skill), ok: tr("Restaurer") }).then((ok) => void (ok && act(p, "restore")))}>
                  {tr("Restaurer")}
                </button>
              )}
            </div>
          </li>
        ))}
        {list.data?.length === 0 && <li className="muted pad">{tr("Aucune proposition dans cet état.")}</li>}
      </ul>
    </section>
  );
}

/** Mises à jour des skills du hub : la liste de ce qui a changé, puis « Tout mettre à jour » (une copie modifiée à la main n'est jamais écrasée). */
export function HubUpdates({ onDone }: { onDone: () => void }) {
  const [rows, setRows] = useState<Awaited<ReturnType<typeof hubUpdates>> | null>(null);
  const [log, setLog] = useState("");
  const [err, setErr] = useState("");
  const check = () => {
    setErr("");
    hubUpdates().then(setRows).catch((e) => setErr(errorText(e)));
  };
  const run = async () => {
    setLog(tr("Mise à jour…"));
    try {
      const { name } = await hubUpdate();
      for (let i = 0; i < 60; i++) {
        const s = await actionStatus(name);
        setLog(s.lines.slice(-6).join("\n") || "…");
        if (!s.running) {
          setLog((l) => `${l}\n${s.exit_code === 0 ? tr("Terminé.") : tr("Échec (code {0}).", s.exit_code)}`);
          break;
        }
        await new Promise((r) => setTimeout(r, 1000));
      }
      setRows(null);
      onDone();
    } catch (e) {
      setErr(errorText(e));
    }
  };
  return (
    <div className="stack-sm">
      <div className="card-actions">
        <button type="button" className="btn" onClick={check}>
          {tr("Chercher des mises à jour")}
        </button>
        {rows && rows.length > 0 && (
          <button type="button" className="btn primary" onClick={() => void run()}>
            {tr("Tout mettre à jour ({0})", rows.length)}
          </button>
        )}
      </div>
      <Err text={err} />
      {rows && rows.length === 0 && <div className="muted small" role="status">{tr("Tout est à jour.")}</div>}
      {rows && rows.length > 0 && (
        <ul className="rows">
          {rows.map((u) => (
            <li key={u.identifier}>
              <div className="row-main static">
                <b>{u.name}</b> <span className="muted small">{u.source}</span>
              </div>
            </li>
          ))}
        </ul>
      )}
      {log && <pre className="cmd">{log}</pre>}
    </div>
  );
}

const VERDICT: Record<string, string> = { safe: "Aucun risque détecté", caution: "À examiner", dangerous: "Dangereux" };

/** Le scan statique de ce qui serait installé : le verdict, la politique qui en découle, et chaque constat. */
export function ScanButton({ hit }: { hit: HubHit }) {
  const [scan, setScan] = useState<HubScan | null>(null);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  if (!hit.identifier) return null;
  return (
    <>
      <button
        type="button"
        className="btn ghost"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          setErr("");
          hubScan(hit.identifier!)
            .then(setScan)
            .catch((e) => setErr(errorText(e)))
            .finally(() => setBusy(false));
        }}
      >
        {busy ? tr("Analyse…") : tr("Analyser")}
      </button>
      {(scan || err) && (
        <div className="scan-result small" role="status">
          {err && <span className="error">{err}</span>}
          {scan && (
            <>
              <b className={scan.verdict === "safe" ? "" : "error"}>{tr(VERDICT[scan.verdict] ?? scan.verdict)}</b> <span className="muted">{scan.policy_reason}</span>
              {scan.summary && <div className="muted">{scan.summary}</div>}
              <ul>
                {scan.findings.map((f, i) => (
                  <li key={i}>
                    <span className="pill">{f.severity}</span> {f.description} <span className="muted">{f.file}{f.line ? `:${f.line}` : ""}</span>
                  </li>
                ))}
              </ul>
            </>
          )}
        </div>
      )}
    </>
  );
}

/** Les sources interrogées par le hub (les skills des sources de confiance en vedette). */
export function HubSources({ onInstall }: { onInstall: (id: string) => void }) {
  const src = useLoad(hubSources);
  if (!src.data || !src.data.index_available) return null;
  return (
    <div className="stack-sm">
      <div className="muted small">
        {tr("Sources :")} {src.data.sources.map((s) => s.label).join(", ")}
      </div>
      {src.data.featured.length > 0 && (
        <ul className="rows">
          {src.data.featured.map((h) => (
            <li className="hub-hit" key={h.identifier ?? h.name}>
              <div className="row-main static">
                <span>
                  <b>{h.name ?? h.identifier}</b> <span className="muted small">{h.source}</span>
                </span>
                <span className="muted small clamp">{h.description}</span>
              </div>
              <ScanButton hit={h} />
              <button type="button" className="btn" onClick={() => h.identifier && onInstall(h.identifier)}>
                {tr("Installer")}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
