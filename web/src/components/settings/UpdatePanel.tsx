"use client";

import { tr } from "@/lib/i18n";
import { useState } from "react";
import { Err, useLoad } from "./common";
import { Icon } from "../Icon";
import { updateCheck, updateInfo, updateInstall } from "@/lib/settings";
import { waitForServer } from "@/lib/restart";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";

/** Mises à jour : version courante, dernière release connue, vérifier maintenant, installer (redémarre le serveur). */
export function UpdatePanel() {
  const info = useLoad(updateInfo);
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
  const s = info.data?.status;
  const manual = info.data?.manual;
  return (
    <section className="panel form">
      <div className="card-title">{tr("Mises à jour")}</div>
      <Err text={err || info.err} />
      {s && (
        <div className="small">
          {tr("Version")}{" "}{s.current}
          {s.latest ? tr(" · dernière release {0}", s.latest) : ""}
          {s.checked_at ? tr(" (vérifiée {0})", ago(s.checked_at)) : ""}
          {s.available && <span className="badge">{" "}{tr("nouvelle version")}</span>}
        </div>
      )}
      {s?.error && <div className="muted small">{s.error}</div>}
      <p className="muted small">
        {info.data?.check ? tr("Vérification toutes les {0} h", info.data.interval_h) : tr("Vérification périodique éteinte (update.check)")}
        {info.data?.auto_install ? tr(", installation automatique quand le serveur est inactif.") : "."}
      </p>
      <div className="row-actions">
        <button type="button" className="btn" disabled={busy} onClick={() => run(async () => { await updateCheck(); info.reload(); })}>
          <Icon name="refresh" size={15} />{" "}{tr("Vérifier maintenant")}
        </button>
        {s?.available && !manual &&
          (!ask ? (
            <button type="button" className="btn primary" disabled={busy} onClick={() => setAsk(true)}>
              {tr("Installer")}{" "}{s.latest}
            </button>
          ) : (
            <>
              <span className="small">{tr("Installer et redémarrer ? Les tours en cours sont interrompus.")}</span>
              <button type="button" className="btn primary" disabled={busy} onClick={() => run(async () => { await updateInstall(); setMsg(tr("Installé : le serveur redémarre, la page se rechargera.")); if (await waitForServer()) window.location.reload(); else throw new Error(tr("Le serveur n'est pas revenu : il n'est probablement pas relancé par un superviseur (systemd). Relancez-le à la main.")); })}>
                {tr("Oui, installer")}
              </button>
              <button type="button" className="btn" onClick={() => setAsk(false)}>
                {tr("Annuler")}
              </button>
            </>
          ))}
      </div>
      {s?.available && manual && (
        <div className="muted small">
          {manual === "docker"
            ? tr("Ce serveur tourne depuis une image Docker : mettez l'image à jour et recréez le conteneur.")
            : manual === "docker-sandbox"
              ? tr("Ce serveur tourne dans un sandbox Docker : reconstruisez le kit sur votre poste et recréez le sandbox.")
              : manual === "homebrew"
                ? tr("neo a été installé avec Homebrew : lancez `brew upgrade neo`.")
                : tr("Le serveur n'a pas les droits root : lancez `neo update` dans un terminal sur sa machine.")}
        </div>
      )}
      {msg && <div className="banner ok">{msg}</div>}
    </section>
  );
}
