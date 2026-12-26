"use client";

import { colon, tr } from "@/lib/i18n";
import { useState } from "react";
import { Err, useLoad } from "./common";
import { Icon } from "../Icon";
import { getAutomations, putServerConfig, unsetServerConfig, type AutomationRule } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { Info } from "../Info";

const EMPTY: AutomationRule = { name: "", on: "", status: null, when: {}, run_job: "", cooldown_s: 60 };

/** Règles « quand tel événement arrive, lance telle tâche planifiée » : éditées ici, relues au redémarrage. */
export function AutomationsPanel() {
  const a = useLoad(getAutomations);
  const [draft, setDraft] = useState<AutomationRule>(EMPTY);
  const [delay, setDelay] = useState("60");
  const [err, setErr] = useState("");
  const [msg, setMsg] = useState("");
  const [busy, setBusy] = useState(false);
  const rules = a.data?.rules ?? [];
  const jobName = (id: string) => a.data?.jobs.find((j) => j.id === id)?.name ?? id;

  const save = async (next: AutomationRule[]) => {
    setBusy(true);
    setErr("");
    setMsg("");
    try {
      const r = next.length ? await putServerConfig("automations", next) : await unsetServerConfig("automations");
      setMsg(r.restart_required ? tr("Enregistré : redémarrez le serveur pour l'appliquer.") : tr("Enregistré."));
      setDraft(EMPTY);
      setDelay("60");
      a.reload();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const taken = rules.some((r) => r.name === draft.name.trim());
  const wait = Number(delay);
  const ok = draft.name.trim() && !taken && draft.on && draft.run_job && Number.isInteger(wait) && wait >= 10 && wait <= 86400;
  return (
    <section className="panel form">
      <div className="card-title">{tr("Automatisations")} <Info about={tr("Automatisations")}>{tr("Quand un événement arrive, lancer une tâche planifiée (avec un délai minimal entre deux déclenchements).")}</Info></div>
      <Err text={err || a.err} />
      <ul className="folders">
        {rules.map((r) => (
          <li key={r.name} className="small">
            <b>{r.name}</b>{colon()}{r.on}
            {r.status ? ` (${r.status})` : ""} → <b>{jobName(r.run_job)}</b>{tr(", au plus toutes les")}{" "}{r.cooldown_s} s{" "}
            <button type="button" className="btn" disabled={busy} onClick={() => void save(rules.filter((x) => x.name !== r.name))}>
              {tr("Retirer")}
            </button>
          </li>
        ))}
        {rules.length === 0 && <li className="muted small">{tr("Aucune règle.")}</li>}
      </ul>
      <div style={{ display: "grid", gap: 8, gridTemplateColumns: "repeat(auto-fit, minmax(160px, 1fr))" }}>
        <input className="input" placeholder={tr("nom (a-z, 0-9, -)")} value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} aria-label={tr("Nom de la règle")} />
        <select className="input" value={draft.on} onChange={(e) => setDraft({ ...draft, on: e.target.value })} aria-label={tr("Événement")}>
          <option value="">{tr("Événement…")}</option>
          {(a.data?.events ?? []).map((ev) => (
            <option key={ev} value={ev}>{ev}</option>
          ))}
        </select>
        <input className="input" placeholder={tr("statut (optionnel : failed…)")} value={draft.status ?? ""} onChange={(e) => setDraft({ ...draft, status: e.target.value || null })} aria-label={tr("Statut")} />
        <select className="input" value={draft.run_job} onChange={(e) => setDraft({ ...draft, run_job: e.target.value })} aria-label={tr("Tâche à lancer")}>
          <option value="">{tr("Tâche à lancer…")}</option>
          {(a.data?.jobs ?? []).map((j) => (
            <option key={j.id} value={j.id}>{j.name}</option>
          ))}
        </select>
        <input className="input" type="number" min={10} max={86400} value={delay} onChange={(e) => setDelay(e.target.value)} aria-label={tr("Délai minimal (s)")} />
      </div>
      {taken && <p className="error small" role="alert">{tr("Une règle porte déjà ce nom.")}</p>}
      <div className="row-actions">
        <button type="button" className="btn primary" disabled={busy || !ok} onClick={() => void save([...rules, { ...draft, name: draft.name.trim(), cooldown_s: wait }])}>
          <Icon name="plus" size={15} />{" "}{tr("Ajouter la règle")}
        </button>
      </div>
      {msg && <div className="banner ok">{msg}</div>}
    </section>
  );
}
