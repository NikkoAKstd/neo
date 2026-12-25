"use client";

import { tr } from "@/lib/i18n";
import { useState } from "react";
import { restartServer, waitForServer } from "@/lib/restart";
import { errorText } from "@/lib/rpc";
import { Icon } from "../Icon";

/**
 * « Redémarrer le serveur » : confirme, demande l'arrêt propre (les tours en cours sont interrompus, leurs réponses
 * partielles gardées), attend que le serveur revienne puis recharge la page. Il faut un superviseur qui relance le
 * serveur (l'unité systemd livrée le fait) ; sans lui, le serveur reste arrêté et la page le dit.
 */
export function RestartButton({ label = tr("Redémarrer le serveur") }: { label?: string }) {
  const [phase, setPhase] = useState<"idle" | "ask" | "wait">("idle");
  const [err, setErr] = useState("");

  const go = async () => {
    setErr("");
    setPhase("wait");
    try {
      await restartServer();
      const back = await waitForServer();
      if (back) window.location.reload();
      else {
        setErr(tr("Le serveur n'est pas revenu : il n'est probablement pas relancé par un superviseur (systemd). Relancez-le à la main."));
        setPhase("idle");
      }
    } catch (e) {
      setErr(errorText(e));
      setPhase("idle");
    }
  };

  return (
    <span className="restart-ctl">
      {phase === "idle" && (
        <button type="button" className="btn" onClick={() => setPhase("ask")}>
          <Icon name="refresh" size={14} /> {label}
        </button>
      )}
      {phase === "ask" && (
        <span className="tsum-confirm">
          {tr("Les tours en cours seront interrompus.")}
          <button type="button" className="btn danger" onClick={() => void go()}>
            {tr("Redémarrer")}
          </button>
          <button type="button" className="btn ghost" onClick={() => setPhase("idle")}>
            {tr("Annuler")}
          </button>
        </span>
      )}
      {phase === "wait" && (
        <span className="muted small" role="status">
          <span className="spinner" aria-hidden="true" />{" "}{tr("Redémarrage en cours…")}
        </span>
      )}
      {err && <span className="error small"> {err}</span>}
    </span>
  );
}
