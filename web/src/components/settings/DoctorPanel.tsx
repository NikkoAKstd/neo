"use client";

import { doctorFixLabel, doctorText } from "@/lib/serverText";
import { tr } from "@/lib/i18n";
import { useState } from "react";
import { Err, useLoad } from "./common";
import { Icon } from "../Icon";
import { LiveTries } from "./LiveTries";
import { doctorChecks, doctorFix, modelChecks, networkChecks, type DoctorCheck } from "@/lib/settings";
import { errorText } from "@/lib/rpc";

const TAG: Record<string, string> = { ok: "ok", warn: "warn", fail: "bad" };
const MARK: Record<string, string> = { ok: "ok", warn: tr("à voir"), fail: tr("échec") };

/** Docteur : contrôles du serveur vivant, avec un correctif sûr d'un clic quand il existe. */
export function DoctorPanel() {
  const d = useLoad(doctorChecks);
  const [err, setErr] = useState("");
  const [msg, setMsg] = useState("");
  const [busy, setBusy] = useState(false);
  const [models, setModels] = useState<DoctorCheck[]>([]);

  const ask = async (what: () => Promise<{ checks: DoctorCheck[] }>) => {
    setBusy(true);
    setErr("");
    try {
      setModels((await what()).checks);
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const fix = async (id: string) => {
    setBusy(true);
    setErr("");
    setMsg("");
    try {
      const r = await doctorFix(id);
      setMsg(doctorText(r.detail));
      d.reload();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const checks = [...(d.data?.checks ?? []), ...models];
  const [failed, warned] = ["fail", "warn"].map((l) => checks.filter((c) => c.level === l).length) as [number, number];
  return (
    <section className="panel form">
      <div className="card-title">{tr("Docteur")}</div>
      <Err text={err || d.err} />
      {d.data && (
        <p className="muted small">
          {failed + warned === 0 ? tr("Tout est en ordre.") : tr("{0} échec(s), {1} point(s) à voir.", failed, warned)}
        </p>
      )}
      <ul className="folders checks">
        {checks.map((c, i) => (
          <li key={`${c.id}-${i}`} className="small">
            <span className={`state-ico ${TAG[c.level]}`}><Icon name={c.level === "ok" ? "check" : "alert"} size={14} /><span className="sr-only">{MARK[c.level]}</span></span>{" "}
            <span data-content>{doctorText(c.text)}</span>
            {c.fix && (
              <>
                {" "}
                <button type="button" className="btn" disabled={busy} onClick={() => void fix(c.fix![0])}>
                  {doctorFixLabel(c.fix[1])}
                </button>
              </>
            )}
          </li>
        ))}
      </ul>
      <div className="row-actions">
        <button type="button" className="btn" disabled={busy} onClick={() => d.reload()}>
          <Icon name="refresh" size={15} />{" "}{tr("Relancer le diagnostic")}
        </button>
        <button type="button" className="btn" disabled={busy} title={tr("Demande à chaque provider sa liste de modèles, sans en appeler un")} onClick={() => void ask(modelChecks)}>
          {busy ? tr("Vérification…") : tr("Vérifier les modèles")}
        </button>
        <button type="button" className="btn" disabled={busy} title={tr("Nom, connexion et certificat de chaque hôte nécessaire ; rien d'autre n'est envoyé")} onClick={() => void ask(networkChecks)}>
          {tr("Vérifier le réseau")}
        </button>
      </div>
      {msg && <div className="banner ok">{msg}</div>}
      <LiveTries />
    </section>
  );
}
