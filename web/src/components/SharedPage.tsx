"use client";

import { useCallback, useEffect, useState } from "react";
import { tr } from "@/lib/i18n";
import { day, openShared, type Shared } from "@/lib/shares";
import { Transcript } from "./Transcript";

/** La page d'un lien partagé : la conversation, à lire. Aucun compte, aucune autre requête que celle du lien. */
export function SharedPage() {
  const [state, setState] = useState<Shared | "loading" | "gone" | "error">("loading");
  const load = useCallback(() => {
    setState("loading");
    openShared(window.location.hash).then((s) => setState(s ?? "gone"), () => setState("error"));
  }, []);
  useEffect(() => {
    load();
    window.addEventListener("hashchange", load);
    return () => window.removeEventListener("hashchange", load);
  }, [load]);

  if (typeof state === "string")
    return (
      <main className="shared shared-empty">
        {state === "loading" && <p role="status"><span className="spinner" aria-hidden="true" /> {tr("Chargement…")}</p>}
        {state === "gone" && <><h1>{tr("Ce lien n'est plus valable")}</h1><p>{tr("Il a expiré, ou il a été supprimé. Demandez-en un autre.")}</p></>}
        {state === "error" && <><h1>{tr("Le serveur ne répond pas")}</h1><button type="button" className="btn" onClick={load}>{tr("Réessayer")}</button></>}
      </main>
    );
  return (
    <main className="shared">
      <header>
        <h1>{state.title || tr("Conversation partagée")}</h1>
        <p>{tr("Copie du {0} · lien valable jusqu'au {1}", day(state.created_at), day(state.expires_at))}</p>
      </header>
      <Transcript messages={state.messages} />
    </main>
  );
}
