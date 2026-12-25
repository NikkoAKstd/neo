"use client";

import { useEffect, useRef, useState } from "react";
import { tr } from "@/lib/i18n";
import { inTurn, livePlan, liveTry, trySummary, type LiveItem, type LiveResult } from "@/lib/liveTries";
import { doctorText } from "@/lib/serverText";
import { errorText } from "@/lib/rpc";
import { Icon } from "../Icon";
import { Info } from "../Info";
import { Err } from "./common";

const TAG: Record<string, string> = { ok: "ok", warn: "warn", fail: "bad" };
const SAID: Record<string, string> = { ok: tr("marche"), warn: tr("à voir"), fail: tr("échec") };
const NOT_TRIED: Record<string, string> = {
  image: tr("coûterait une image"),
  video: tr("coûterait une vidéo"),
  engine: tr("programme externe"),
};

/** L'essai réel des comptes : chaque accès sert une fois, les lignes se remplissent à mesure. */
export function LiveTries() {
  const [items, setItems] = useState<LiveItem[]>([]);
  const [skipped, setSkipped] = useState<LiveItem[]>([]);
  const [results, setResults] = useState<Record<string, LiveResult>>({});
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const gone = useRef(false);
  useEffect(() => {
    gone.current = false;
    return () => {
      gone.current = true;
    };
  }, []);

  const start = async () => {
    setBusy(true);
    setErr("");
    setResults({});
    try {
      const plan = await livePlan();
      setItems(plan.items);
      setSkipped(plan.skipped);
      await inTurn(plan.items, 3, async (it) => {
        // La page est fermée : ce qui n'est pas parti ne part pas.
        if (gone.current) return;
        const r = await liveTry(it.id).catch((e): LiveResult => ({ id: it.id, kind: it.kind, level: "fail", text: `${it.name}: ${errorText(e)}`, usd: null }));
        setResults((all) => ({ ...all, [it.id]: r }));
      });
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const done = Object.values(results);
  return (
    <div className="live-tries" data-tour="live-tries">
      <div className="row-actions">
        <button type="button" className="btn" disabled={busy} onClick={() => void start()}>
          {busy ? <span className="spinner" aria-hidden="true" /> : <Icon name="play" size={15} />}{" "}
          {busy ? tr("Essai en cours…") : tr("Essayer mes comptes")}
        </button>
        <span className="muted small">
          {tr("Coûte quelques centimes au plus.")}{" "}
          <Info about={tr("Essayer mes comptes")}>
            {tr("Chaque modèle reçoit une question d'une ligne. GitHub, GitLab, les agendas et la boîte mail sont lus, la voix dit une phrase et se réécoute. Rien n'est écrit nulle part. Au terminal :")} <code>neo doctor --live</code>
          </Info>
        </span>
      </div>
      <Err text={err} />
      {items.length > 0 && (
        <>
          <ul className="folders checks" aria-busy={busy}>
            {items.map((it) => {
              const r = results[it.id];
              return (
                <li key={it.id} className="small">
                  {r ? (
                    <span className={`state-ico ${TAG[r.level]}`}><Icon name={r.level === "ok" ? "check" : "alert"} size={14} /><span className="sr-only">{SAID[r.level]}</span></span>
                  ) : (
                    <span className="spinner" aria-hidden="true" />
                  )}{" "}
                  <span data-content>{r ? doctorText(r.text) : it.kind === "voice" ? tr("voix") : it.name}</span>
                </li>
              );
            })}
            {skipped.map((it) => (
              <li key={it.id} className="small muted">
                <span className="state-ico off"><Icon name="minus" size={14} /></span> <span data-content>{tr("{0} : pas essayé ({1})", it.name, NOT_TRIED[it.kind] ?? it.kind)}</span>
              </li>
            ))}
          </ul>
          <p className="muted small" role="status">{busy ? tr("{0} sur {1}", done.length, items.length) : trySummary(items.length, done)}</p>
        </>
      )}
    </div>
  );
}
