"use client";

import { useCallback, useEffect, useState } from "react";
import { copyText } from "@/lib/clipboard";
import { tr } from "@/lib/i18n";
import { listInterviews, removeInterview, type Interview } from "@/lib/interviews";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";
import { day, linkOf, onlyHere } from "@/lib/shares";
import { askConfirm } from "./Dialogs";
import { Icon } from "./Icon";
import { Info } from "./Info";

const POLL_MS = 30_000;

/** Les questions que l'agent a préparées pour quelqu'un : le lien à lui envoyer, et où il en est. */
export function InterviewCard({ session, id, title, who }: { session: string; id: string; title: string; who: string }) {
  const [row, setRow] = useState<Interview | null | undefined>(undefined);
  const [copied, setCopied] = useState(false);
  const [err, setErr] = useState("");
  const load = useCallback(
    () => listInterviews(session).then((all) => setRow(all.find((i) => i.id === id) ?? null), (e) => setErr(errorText(e))),
    [session, id],
  );
  const waiting = row === undefined || !!row?.path;
  useEffect(() => {
    void load();
    if (!waiting) return;
    const t = setInterval(() => document.visibilityState === "visible" && void load(), POLL_MS);
    return () => clearInterval(t);
  }, [load, waiting]);

  const copy = async () => {
    const ok = !!row?.path && (await copyText(linkOf({ path: row.path })));
    setCopied(ok);
    if (!ok) setErr(tr("Le navigateur a refusé la copie."));
  };
  const remove = async () => {
    if (!(await askConfirm({ title: tr("Supprimer ce lien ?"), help: tr("La personne qui l'a reçu ne pourra plus répondre."), ok: tr("Supprimer"), danger: true }))) return;
    removeInterview(session, id).then(load, (e) => setErr(errorText(e)));
  };

  const state =
    row === undefined ? tr("Chargement…")
    : row === null ? tr("Lien supprimé")
    : row.answered_at ? tr("Réponse reçue {0}", ago(row.answered_at))
    : !row.path ? tr("Lien expiré, sans réponse")
    : row.opened_at ? tr("Ouvert {0}, pas encore de réponse", ago(row.opened_at))
    : tr("Pas encore ouvert · valable jusqu'au {0}", day(row.expires_at));
  return (
    <div className="card interview-card">
      <div className="card-title">
        <Icon name="help" size={16} /> {who ? tr("Questions pour {0}", who) : tr("Questions à envoyer")}
        <Info about={tr("Questions à envoyer")}>{tr("La personne qui ouvre ce lien voit le titre et les questions, rien d'autre de cette conversation. Elle répond une seule fois, sans compte ; sa réponse arrive ici et l'agent reprend.")}</Info>
      </div>
      <div className="interview-what"><strong>{title}</strong><span className="muted small" role="status">{state}</span></div>
      {row?.path && onlyHere(window.location.hostname) && <p className="share-who warn">{tr("Votre adresse actuelle ne s'ouvre que sur cet ordinateur.")}</p>}
      {err && <p className="error" role="alert">{err}</p>}
      {row?.path && (
        <div className="card-actions">
          <button type="button" className="btn primary" onClick={() => void copy()}><Icon name={copied ? "check" : "copy"} size={14} /> {copied ? tr("Lien copié") : tr("Copier le lien")}</button>
          <button type="button" className="btn" onClick={() => void remove()}>{tr("Supprimer le lien")}</button>
        </div>
      )}
    </div>
  );
}
