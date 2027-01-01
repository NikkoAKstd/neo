"use client";

import { useState } from "react";
import { tr } from "@/lib/i18n";
import { announce, maintenance } from "@/lib/maintenance";
import { errorText } from "@/lib/rpc";
import { Err, useLoad } from "./common";

/** Le message de l'administrateur à tout le monde : un texte simple et une durée. */
export function AnnouncePanel() {
  const now = useLoad(maintenance);
  const [text, setText] = useState("");
  const [hours, setHours] = useState(24);
  const [err, setErr] = useState("");
  const send = async (t: string) => {
    setErr("");
    try {
      await announce(t, hours);
      setText("");
      now.reload();
    } catch (e) {
      setErr(errorText(e));
    }
  };
  return (
    <div className="form">
      <label className="field" htmlFor="announce"><span>{tr("Message à tout le monde")}</span></label>
      <Err text={err} />
      {now.data?.message && (
        <div className="muted small">
          {tr("Affiché :")}{" "}<span data-content>{now.data.message.text}</span>{" "}
          <button type="button" className="btn ghost" onClick={() => void send("")}>{tr("Retirer")}</button>
        </div>
      )}
      <div className="row-actions">
        <input id="announce" className="input" maxLength={500} value={text} style={{ flex: "1 1 260px" }} onChange={(e) => setText(e.target.value)} placeholder={tr("Panne du fournisseur, arrêt prévu…")} />
        <select className="input" aria-label={tr("Durée")} value={hours} onChange={(e) => setHours(Number(e.target.value))}>
          {[1, 4, 24, 72, 168].map((h) => (
            <option key={h} value={h}>{tr("{0} h", h)}</option>
          ))}
        </select>
        <button type="button" className="btn" disabled={!text.trim()} onClick={() => void send(text)}>{tr("Afficher")}</button>
      </div>
    </div>
  );
}
