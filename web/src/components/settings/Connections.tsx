"use client";

import { useEffect, useState } from "react";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { connectAccount, connections, disconnectAccount, saveToken } from "@/lib/settings";
import { Err, useLoad } from "./common";

/** Mes connexions : les serveurs MCP où chacun se connecte avec son propre compte. Rien quand il n'y en a aucun. */
export function Connections() {
  const list = useLoad(connections);
  const [err, setErr] = useState("");
  const [typed, setTyped] = useState<Record<string, string>>({});
  const reload = list.reload;
  // La connexion se fait dans un autre onglet : on relit au retour.
  useEffect(() => {
    window.addEventListener("focus", reload);
    return () => window.removeEventListener("focus", reload);
  }, [reload]);
  if (!list.data?.length) return null;
  const connect = async (name: string) => {
    setErr("");
    // Ouvert dans le geste même, sinon le navigateur bloque la fenêtre.
    const page = window.open("", "_blank");
    try {
      const { url } = await connectAccount(name);
      if (url && page) page.location.href = url;
      else page?.close();
    } catch (e) {
      page?.close();
      setErr(errorText(e));
    }
  };
  const save = async (name: string) => {
    setErr("");
    try {
      const { problem } = await saveToken(name, typed[name] ?? "");
      setTyped((t) => ({ ...t, [name]: "" }));
      if (problem) setErr(tr("Jeton enregistré, mais le connecteur ne l'a pas accepté : {0}", problem));
      reload();
    } catch (e) {
      setErr(errorText(e));
    }
  };
  return (
    <section className="panel form">
      <div className="card-title">{tr("Mes connexions")}</div>
      <p className="muted small">{tr("Les agents agissent sur ces services avec votre compte, et seulement dans vos propres conversations.")}</p>
      <Err text={err} />
      <ul className="rows">
        {list.data.map((c) => (
          <li key={c.name}>
            <div className="row-main static">
              <span>
                <code>{c.name}</code> <span className={`pill ${c.connected ? "scheduled" : "paused"}`}>{c.connected ? tr("connecté") : tr("non connecté")}</span>
              </span>
            </div>
            {c.connected ? (
              <button type="button" className="btn ghost" onClick={() => void disconnectAccount(c.name).then(reload).catch((e) => setErr(errorText(e)))}>
                {tr("Déconnecter")}
              </button>
            ) : c.token ? (
              <span className="row-actions">
                <input type="password" autoComplete="off" aria-label={tr("Votre jeton")} placeholder={tr("Votre jeton")} value={typed[c.name] ?? ""} onChange={(e) => setTyped((t) => ({ ...t, [c.name]: e.target.value }))} />
                <button type="button" className="btn" disabled={!(typed[c.name] ?? "").trim()} onClick={() => void save(c.name)}>
                  {tr("Enregistrer")}
                </button>
              </span>
            ) : (
              <button type="button" className="btn" onClick={() => void connect(c.name)}>
                {tr("Connecter")}
              </button>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}
