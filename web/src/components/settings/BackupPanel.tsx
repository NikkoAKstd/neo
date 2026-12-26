"use client";

import { colon, tr } from "@/lib/i18n";
import { useState } from "react";
import { Err, useLoad } from "./common";
import { Icon } from "../Icon";
import { backupInfo, backupRestore, backupRun } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";
import { Info } from "../Info";

/** Sauvegarde vers un dépôt Git privé : état, « Sauvegarder maintenant », « Restaurer » (avec confirmation). */
export function BackupPanel() {
  const info = useLoad(backupInfo);
  const [err, setErr] = useState("");
  const [msg, setMsg] = useState("");
  const [busy, setBusy] = useState(false);
  const [ask, setAsk] = useState(false);

  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setErr("");
    setMsg("");
    try {
      await f();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
      setAsk(false);
    }
  };
  const d = info.data;
  const last = d?.last;
  return (
    <section className="panel form">
      <div className="card-title">{tr("Sauvegarde")}</div>
      <Err text={err || info.err} />
      {d && !d.configured && (
        <p className="muted small">
          {tr("Pas de dépôt configuré.")}{" "}
          <Info about={tr("Sauvegarde")}>{tr("Déclarez")}{" "}<code>backup.repo</code>{" "}{tr("(dépôt Git")}{" "}<b>{tr("privé")}</b>{" "}{tr("en https) et")}{" "}<code>backup.token_env</code>{" "}{tr("dans")}{" "}<code>config.yaml</code>{tr(", puis")}{" "}<code>backup.enabled: true</code>{" "}{tr("pour une sauvegarde périodique.")}</Info>
        </p>
      )}
      {d?.configured && (
        <>
          <div className="muted small">
            {tr("Dépôt")}{" "}{d.host}{" "}{tr("· branche")}{" "}{d.branch} · {d.enabled ? tr("toutes les {0} h", d.interval_h) : tr("à la demande")}{" "}{tr("· contenu :")}{" "}{d.whitelist.join(", ")} <Info about={tr("Sauvegarde")}>{tr("Jamais les secrets ni les conversations.")}</Info>
          </div>
          {last?.at ? (
            <div className="small">
              {tr("Dernière sauvegarde")}{" "}{ago(last.at)}{colon()}<span className={last.outcome === "error" ? "error" : "t-ok"}>{last.outcome === "ok" ? tr("envoyée ({0} fichiers{1})", last.files, last.commit ? `, ${last.commit}` : "") : last.outcome === "unchanged" ? tr("rien de nouveau") : last.message}</span>
            </div>
          ) : (
            <div className="muted small">{tr("Aucune sauvegarde depuis le démarrage.")}</div>
          )}
          {!!last?.withheld?.length && <div className="banner">{tr("Retenus par le détecteur de secrets :")}{" "}{last.withheld.join(", ")}</div>}
          <div className="row-actions">
            <button type="button" className="btn primary" disabled={busy} onClick={() => run(async () => { const r = await backupRun(); info.reload(); if (r.last.outcome === "error") throw new Error(tr("Sauvegarde non faite : {0}", r.last.message)); setMsg(r.last.outcome === "unchanged" ? tr("Rien de nouveau à sauvegarder.") : tr("Sauvegarde terminée.")); })}>
              <Icon name="check" size={15} />{" "}{tr("Sauvegarder maintenant")}
            </button>
            {!ask ? (
              <button type="button" className="btn" disabled={busy} onClick={() => setAsk(true)}>
                {tr("Restaurer")}
              </button>
            ) : (
              <>
                <span className="small">{tr("Remplacer la config, les agents et les skills ? L'actuel est gardé à part.")}</span>
                <button type="button" className="btn primary" disabled={busy} onClick={() => run(async () => { const r = await backupRestore(); setMsg(tr("{0} fichiers restaurés (ancienne version : {1}). Redémarrez le serveur pour les appliquer.", r.files, r.previous_kept_in)); })}>
                  {tr("Oui, restaurer")}
                </button>
                <button type="button" className="btn" onClick={() => setAsk(false)}>
                  {tr("Annuler")}
                </button>
              </>
            )}
          </div>
        </>
      )}
      {msg && <div className="banner ok">{msg}</div>}
    </section>
  );
}
