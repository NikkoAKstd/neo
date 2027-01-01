"use client";

import { useCallback, useEffect, useState } from "react";
import { tr } from "@/lib/i18n";
import { continueShared, day, openShared, type Shared } from "@/lib/shares";
import { Transcript } from "./Transcript";

/** La page d'un lien partagé : la conversation, à lire. Aucun compte, aucune autre requête que celle du lien. */
export function SharedPage() {
  const [state, setState] = useState<Shared | "loading" | "gone" | "error">("loading");
  const load = useCallback(() => {
    setState("loading");
    openShared(window.location.hash).then((s) => setState(s ?? "gone"), () => setState("error"));
  }, []);
  const [copy, setCopy] = useState<"idle" | "busy" | "failed">("idle");
  const continueMine = (shared: Shared) => {
    setCopy("busy");
    continueShared(shared).then(
      (id) => window.location.assign(`/?id=${encodeURIComponent(id)}`),
      () => setCopy("failed"),
    );
  };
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
      <footer>
        <button type="button" className="btn" disabled={copy === "busy"} onClick={() => continueMine(state)}>{tr("Continuer dans ma conversation")}</button>
        <p className="muted small">{tr("Vous recevez votre propre copie des messages, sans les outils ni les fichiers. Il faut être connecté à ce neo.")}</p>
        {copy === "failed" && <p className="small" role="alert">{tr("La copie n'a pas pu être créée : connectez-vous à ce neo avec un compte qui peut écrire, puis rouvrez le lien.")}</p>}
      </footer>
    </main>
  );
}
