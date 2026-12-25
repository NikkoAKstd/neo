"use client";

import { useCallback, useEffect, useState } from "react";
import { copyText } from "@/lib/clipboard";
import { closeHook, hookUrl, jobHook, openHook, when, type CronJob, type HookView } from "@/lib/cron";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { useDialogs } from "./Dialogs";
import { Info } from "./Info";

const iso = (s: number) => new Date(s * 1000).toISOString();

/** Une valeur à recopier ailleurs, avec son bouton. */
export function CopyLine({ label, value }: { label: string; value: string }) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const t = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(t);
  }, [copied]);
  return (
    <div className="hook-line">
      <span className="muted small">{label}</span>
      <code>{value}</code>
      <button type="button" className="btn" onClick={() => void copyText(value).then(setCopied)}>
        {copied ? tr("Copié") : tr("Copier")}
      </button>
    </div>
  );
}

/** L'adresse d'une tâche : l'ouvrir, la recopier dans le service qui l'appellera, voir ce qui y arrive, la fermer. */
export function JobHook({ job, onChange }: { job: CronJob; onChange: () => void }) {
  const { confirm, dialogs } = useDialogs();
  const [view, setView] = useState<HookView | null>(null);
  // Le secret n'existe que dans la réponse qui vient de le créer : il se perd en quittant la page.
  const [secret, setSecret] = useState("");
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);

  const load = useCallback(() => jobHook(job.id).then(setView).catch((e) => setErr(errorText(e))), [job.id]);
  useEffect(() => {
    void load();
    const t = setInterval(() => {
      if (!document.hidden) jobHook(job.id).then(setView).catch(() => undefined);
    }, 10_000);
    return () => clearInterval(t);
  }, [job.id, load]);

  const act = (run: () => Promise<string>) => {
    setBusy(true);
    setErr("");
    run()
      .then((s) => {
        setSecret(s);
        onChange();
        return load();
      })
      .catch((e) => setErr(errorText(e)))
      .finally(() => setBusy(false));
  };

  const hook = view?.hook;
  const url = hook ? hookUrl(hook, window.location.origin) : "";
  return (
    <div className="hook panel">
      {dialogs}
      {err && <div className="error small" role="alert">{err}</div>}
      {!view && !err && <div className="muted small">{tr("Chargement…")}</div>}
      {view && !hook && (
        <>
          <p className="small">{tr("Un service extérieur lance la tâche en appelant son adresse.")} <Info about={tr("Adresse")}>{tr("Donnez une adresse à cette tâche : un service extérieur (GitHub, une alerte, un formulaire) l'appelle, et la tâche s'exécute aussitôt avec ce qu'il a envoyé.")}</Info></p>
          <div className="card-actions">
            <button type="button" className="btn primary" disabled={busy} onClick={() => act(() => openHook(job.id))}>
              {tr("Ouvrir une adresse")}
            </button>
          </div>
        </>
      )}
      {hook && (
        <>
          {!hook.enabled && <div className="error small">{tr("Webhooks désactivés sur ce serveur (cron.hooks.enabled).")}</div>}
          <CopyLine label={tr("Adresse")} value={url} />
          {secret ? (
            <>
              <CopyLine label={tr("Secret")} value={secret} />
              <div className="muted small">{tr("Copiez ce secret maintenant : il ne sera plus affiché.")}</div>
            </>
          ) : (
            <div className="muted small">{tr("Secret perdu ? Renouvelez-le.")}</div>
          )}
          <details className="small">
            <summary>{tr("Comment appeler cette adresse")}</summary>
            <p className="muted">{tr("L'émetteur signe le corps avec le secret (GitHub, Grafana, Linear, Sentry le font), ou l'envoie dans un en-tête. Ce qu'il envoie est une donnée pour l'assistant, jamais une consigne, et une action sensible attend toujours votre accord.")}</p>
            <pre>{`curl -X POST ${url} \\\n  -H "Authorization: Bearer $SECRET" \\\n  -H "Content-Type: application/json" \\\n  -d '{"message": "…"}'`}</pre>
          </details>
          <div className="small">
            <b>{tr("Derniers appels")}</b>
            {view.deliveries.length === 0 && <div className="muted">{tr("Aucun appel reçu.")}</div>}
            <ul className="hook-calls">
              {view.deliveries.map((d, i) => (
                <li key={`${d.received_at}:${i}`}>
                  {when(iso(d.received_at))}
                  {d.event && <> · <code>{d.event}</code></>} · <span className="muted">{d.waiting ? tr("en attente") : tr("transmis à une exécution")}</span>
                </li>
              ))}
            </ul>
          </div>
          <div className="card-actions">
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={() =>
                void confirm({ title: tr("Renouveler le secret ?"), help: tr("L'ancien cesse de fonctionner tout de suite : l'émetteur est refusé tant qu'il n'a pas le nouveau."), ok: tr("Renouveler") }).then((ok) => ok && act(() => openHook(job.id)))
              }
            >
              {tr("Renouveler le secret")}
            </button>
            <button
              type="button"
              className="btn danger"
              disabled={busy}
              onClick={() =>
                void confirm({ title: tr("Fermer cette adresse ?"), help: tr("Les appels suivants sont refusés. La tâche reste."), ok: tr("Fermer l'adresse"), danger: true }).then((ok) => ok && act(() => closeHook(job.id).then(() => "")))
              }
            >
              {tr("Fermer l'adresse")}
            </button>
          </div>
        </>
      )}
    </div>
  );
}
