"use client";

import { colon, tr } from "@/lib/i18n";
import { useState } from "react";
import { Err, useLoad } from "./common";
import { Icon } from "../Icon";
import { backupInfo, backupRestore, backupRun, fullBackupRun, type FullBackup } from "@/lib/settings";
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
      {d && <Full full={d.full} busy={busy} send={() => run(async () => { try { await fullBackupRun(); setMsg(tr("Copie complète envoyée.")); } finally { info.reload(); } })} />}
      {d && !d.configured && (
        <p className="muted small">
          {tr("Configuration vers Git : pas de dépôt configuré.")}{" "}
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

function size(bytes: number) {
  return bytes < 1 << 20 ? tr("{0} Kio", Math.ceil(bytes / 1024)) : tr("{0} Mio", Math.floor(bytes / (1 << 20)));
}

/** La copie complète envoyée hors du serveur : la dernière bonne, son âge, sa taille et ce qu'elle ne contient pas. */
function Full({ full, busy, send }: { full: FullBackup; busy: boolean; send: () => void }) {
  if (!full.storage)
    return (
      <p className="muted small">
        {tr("Aucune copie complète hors du serveur.")}{" "}
        <Info about={tr("Copie complète")}>{tr("Déclarez")}{" "}<code>backup.full</code>{" "}{tr("dans")}{" "}<code>config.yaml</code>{tr(" : un stockage S3, Azure, Google Cloud ou un dossier monté.")}</Info>
      </p>
    );
  const good = full.last_good;
  return (
    <>
      <div className="muted small">
        {tr("Copie complète")}{" · "}{full.storage === "folder" ? tr("dossier monté") : full.storage.toUpperCase()}{" · "}{full.enabled ? tr("toutes les {0} h", full.interval_h) : tr("à la demande")}
      </div>
      {good ? (
        <div className="small">
          {tr("Dernière copie bonne")}{" "}{ago(good.at_ms / 1000)}{colon()}<span data-content>{good.name}</span>{" · "}{size(good.size)}
        </div>
      ) : (
        <div className="muted small">{tr("Aucune copie réussie pour l'instant.")}</div>
      )}
      {good && (!good.with_secrets || good.postgres || good.skipped.length > 0) && (
        <div className="muted small">
          {tr("Elle ne contient pas :")}{" "}
          {[!good.with_secrets && tr("les secrets (aucune clé de chiffrement)"), good.postgres && tr("les conversations, dans PostgreSQL"), ...good.skipped].filter(Boolean).join(", ")}
        </div>
      )}
      {full.error && <div className="banner">{tr("La dernière tentative a échoué : {0}", full.error)}</div>}
      {full.too_old && <div className="banner">{tr("La dernière bonne copie est trop ancienne.")}</div>}
      <div className="row-actions">
        <button type="button" className="btn" disabled={busy} onClick={send}>
          <Icon name="check" size={15} />{" "}{tr("Envoyer une copie maintenant")}
        </button>
      </div>
    </>
  );
}
