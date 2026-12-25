"use client";

import { useCallback, useEffect, useState } from "react";
import { copyText } from "@/lib/clipboard";
import { tr, trn } from "@/lib/i18n";
import { createShare, day, durations, linkOf, listShares, onlyHere, removeShare, shareError, type Share, type Shares } from "@/lib/shares";
import { CodeDialog } from "./CodeDialogs";
import { Icon } from "./Icon";

/** « Partager un lien » : choisir une durée, copier ; dessous, les liens qui marchent encore. */
export function ShareDialog({ session, onClose }: { session: string; onClose: () => void }) {
  const [data, setData] = useState<Shares | null>(null);
  const [days, setDays] = useState(7);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  const [copied, setCopied] = useState("");
  const load = useCallback(() => listShares(session).then(setData, (e) => setErr(shareError(e))), [session]);
  useEffect(() => void load(), [load]);

  const choices = durations(data?.max_days ?? 0);
  const chosen = choices.includes(days) ? days : (choices[choices.length - 1] ?? 0);

  const copy = async (s: Share) => {
    const ok = await copyText(linkOf(s));
    setCopied(ok ? s.id : "");
    if (!ok) setErr(tr("Le navigateur a refusé la copie."));
    return ok;
  };
  const make = async () => {
    setBusy(true);
    setErr("");
    try {
      const s = await createShare(session, chosen);
      const masked = s.masked > 0 ? trn(s.masked, "{0} secret masqué", "{0} secrets masqués") : "";
      setNote([(await copy(s)) ? tr("Lien copié") : tr("Lien créé"), masked].filter(Boolean).join(" · "));
      await load();
    } catch (e) {
      setErr(shareError(e));
    } finally {
      setBusy(false);
    }
  };
  const remove = (s: Share) => {
    setNote("");
    removeShare(session, s.id).then(load, (e) => setErr(shareError(e)));
  };

  return (
    <CodeDialog
      title={tr("Partager un lien")}
      about={tr("Le lien montre une copie de la conversation, faite maintenant : vos messages et les réponses. Les secrets reconnus y sont masqués ; les outils, le raisonnement et les fichiers n'y sont pas. La suite de la conversation n'y apparaît pas.")}
      onClose={onClose}
    >
      {data?.max_days === 0 ? (
        <p>{tr("Le partage est désactivé sur ce serveur.")}</p>
      ) : (
        <>
          <p className="share-who">{tr("Qui a ce lien et accès à ce serveur peut lire, sans compte.")}</p>
          {onlyHere(window.location.hostname) && <p className="share-who warn">{tr("Votre adresse actuelle ne s'ouvre que sur cet ordinateur.")}</p>}
          <div className="share-new">
            <div className="seg" role="radiogroup" aria-label={tr("Durée du lien")}>
              {choices.map((d) => (
                <button key={d} type="button" role="radio" aria-checked={d === chosen} onClick={() => setDays(d)}>{trn(d, "{0} jour", "{0} jours")}</button>
              ))}
            </div>
            <button type="button" className="btn primary" data-first disabled={busy || !data} onClick={() => void make()}>{tr("Créer le lien")}</button>
          </div>
        </>
      )}
      <p className="share-note" role="status">{note}</p>
      {err && <p className="error" role="alert">{err}</p>}
      {!!data?.shares.length && (
        <ul className="share-list" aria-label={tr("Liens actifs")}>
          {data.shares.map((s) => (
            <li key={s.id}>
              <span className="share-what">
                {tr("Jusqu'au {0}", day(s.expires_at))}
                <small>{s.views > 0 ? trn(s.views, "ouvert {0} fois", "ouvert {0} fois") : tr("jamais ouvert")}</small>
              </span>
              <button type="button" className="btn small" onClick={() => void copy(s)}><Icon name={copied === s.id ? "check" : "copy"} size={14} /> {copied === s.id ? tr("Copié") : tr("Copier")}</button>
              <button type="button" className="icon-btn" aria-label={tr("Supprimer ce lien")} title={tr("Supprimer ce lien")} onClick={() => remove(s)}><Icon name="trash" size={16} /></button>
            </li>
          ))}
        </ul>
      )}
      <div className="card-actions">
        <button type="button" className="btn" onClick={onClose}>{tr("Fermer")}</button>
      </div>
    </CodeDialog>
  );
}
