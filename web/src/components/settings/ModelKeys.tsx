"use client";

import { useState } from "react";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { modelKeys, removeModelKey, saveModelKey } from "@/lib/settings";
import { Err, useLoad } from "./common";

/** Mes clés de modèles : les fournisseurs où chacun met la sienne (#167). Rien quand il n'y en a aucun. */
export function ModelKeys() {
  const list = useLoad(modelKeys);
  const [err, setErr] = useState("");
  const [typed, setTyped] = useState<Record<string, string>>({});
  if (!list.data?.length) return null;
  const run = (work: Promise<unknown>, provider: string) => {
    setErr("");
    void work.then(() => (setTyped((t) => ({ ...t, [provider]: "" })), list.reload()), (e) => setErr(errorText(e)));
  };
  return (
    <section className="panel form">
      <div className="card-title">{tr("Mes clés de modèles")}</div>
      <p className="muted small">{tr("Vos demandes sont payées avec votre clé. Les titres et les résumés gardent la clé du serveur. Une clé enregistrée n'est plus jamais affichée.")}</p>
      <Err text={err} />
      <ul className="rows">
        {list.data.map((k) => (
          <li key={k.provider}>
            <div className="row-main static">
              <span>
                <code>{k.provider}</code> <span className={`pill ${k.set ? "scheduled" : "paused"}`}>{k.set ? tr("enregistrée") : k.required ? tr("requise") : tr("facultative")}</span>
              </span>
            </div>
            <span className="row-actions">
              <input type="password" autoComplete="off" aria-label={tr("Votre clé")} placeholder={tr("Votre clé")} value={typed[k.provider] ?? ""} onChange={(e) => setTyped((t) => ({ ...t, [k.provider]: e.target.value }))} />
              <button type="button" className="btn" disabled={!(typed[k.provider] ?? "").trim()} onClick={() => run(saveModelKey(k.provider, typed[k.provider] ?? ""), k.provider)}>
                {tr("Enregistrer")}
              </button>
              {k.set && (
                <button type="button" className="btn ghost" onClick={() => run(removeModelKey(k.provider), k.provider)}>
                  {tr("Retirer")}
                </button>
              )}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}
