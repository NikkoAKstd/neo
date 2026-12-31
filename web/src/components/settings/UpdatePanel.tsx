"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useState } from "react";
import { Err, useLoad } from "./common";
import { Icon } from "../Icon";
import { updateCheck, updateInfo, updateInstall } from "@/lib/settings";
import { followUpdate, waitForServer } from "@/lib/restart";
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
      setMsg("");
      setErr(errorText(e));
    } finally {
      setBusy(false);
      setAsk(false);
    }
  };
  const s = info.data?.status;
  const manual = info.data?.manual;
  const current = s?.current;
  // Le service root installe et redémarre le serveur : on suit, aussi quand la page est ouverte en cours de route.
  const follow = async (from: string) => {
    setMsg(tr("Installation en cours : le serveur va redémarrer, la page se rechargera."));
    const end = await followUpdate(from, async () => {
      const i = await updateInfo();
      return { version: i.status.current, running: !!i.running, failed: i.failed };
    });
    if (end === "updated") window.location.reload();
    else if (end === null) throw new Error(tr("La mise à jour n'aboutit pas : voir `journalctl -u 'neo-update@*'` sur la machine."));
    else {
      setMsg("");
      info.reload();
    }
  };
  const install = async () => {
    const r = await updateInstall();
    if (!r.restarting) return follow(current ?? "");
    setMsg(tr("Installé : le serveur redémarre, la page se rechargera."));
    if (await waitForServer()) window.location.reload();
    else throw new Error(tr("Le serveur n'est pas revenu : il n'est probablement pas relancé par un superviseur (systemd). Relancez-le à la main."));
  };
  const running = !!info.data?.running;
  useEffect(() => {
    if (running && !busy && current) void run(() => follow(current));
    // Une fois par mise à jour trouvée en cours.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [running, current]);
  return (
    <section className="panel form">
      <div className="card-title">{tr("Mises à jour")}</div>
      <Err text={err || info.err || (s?.available && !busy && info.data?.failed ? tr("Dernière mise à jour en échec : {0}", info.data.failed) : "")} />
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
              <button type="button" className="btn primary" disabled={busy} onClick={() => run(install)}>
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
            : manual === "docker-compose"
              ? tr("neo a été installé avec docker compose : dans son dossier, lancez `docker compose pull && docker compose up -d`.")
            : manual === "docker-sandbox"
              ? tr("Ce serveur tourne dans un sandbox Docker : sur votre poste, supprimez-le et relancez-le depuis le dernier kit publié.")
              : manual === "homebrew"
                ? tr("neo a été installé avec Homebrew : lancez `brew upgrade neo`.")
                : tr("Le serveur n'a pas les droits root : lancez `neo update` dans un terminal sur sa machine (`neo update -- --ui-update` pour installer les suivantes d'ici).")}
        </div>
      )}
      {msg && <div className="banner ok">{msg}</div>}
    </section>
  );
}
