"use client";

import { useCallback, useEffect, useState } from "react";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { offlineSupported, readCopies, type Copy } from "@/lib/offline";
import { useOfflineSince } from "@/lib/useOffline";
import { ago } from "@/lib/sessions";
import { Icon } from "./Icon";
import { Transcript } from "./Transcript";

/** Le serveur répond-il ? Sans compte ni cache, et sans attendre un réseau qui ne vient pas. */
const reachable = () => fetch("/api/status", { cache: "no-store", signal: AbortSignal.timeout(5000) }).then((r) => r.status < 500, () => false);

/** Où aller une fois le réseau revenu : la page que l'on ouvrait, si elle est bien d'ici. */
const wanted = () => {
  const from = new URLSearchParams(window.location.search).get("from") ?? "";
  return /^\/(?![/\\])/.test(from) ? from : "/";
};

/** Les dernières conversations, lues sur cet appareil : aucune requête, sauf pour savoir si le serveur est revenu. */
export function OfflinePage() {
  const since = useOfflineSince();
  const [copies, setCopies] = useState<Copy[] | null>(null);
  const [err, setErr] = useState("");
  const [open, setOpen] = useState("");
  const [up, setUp] = useState<boolean | null>(null);
  const look = useCallback(() => {
    setUp(null);
    void reachable().then(setUp);
  }, []);

  useEffect(() => {
    if (offlineSupported()) readCopies().then(setCopies, (e) => setErr(errorText(e)));
    else setCopies([]);
    // La conversation ouverte est dans l'adresse : le geste « retour » du téléphone revient à la liste.
    const hash = () => {
      setOpen(decodeURIComponent(window.location.hash.slice(1)));
      window.scrollTo(0, 0);
    };
    hash();
    look();
    const t = setInterval(() => !document.hidden && void reachable().then(setUp), 20_000);
    window.addEventListener("hashchange", hash);
    window.addEventListener("online", look);
    return () => {
      clearInterval(t);
      window.removeEventListener("hashchange", hash);
      window.removeEventListener("online", look);
    };
  }, [look]);

  const one = copies?.find((c) => c.id === open);
  return (
    <main className="shared offline" key={one?.id ?? ""}>
      <div className={`offline-bar${up ? " up" : ""}`} role="status">
        {one && <a className="icon-btn" href="#" aria-label={tr("Retour à la liste")}><Icon name="chevronLeft" /></a>}
        <span className="offline-state">{up ? tr("Le serveur répond") : up === null ? tr("Recherche du serveur…") : tr("Hors connexion")}</span>
        {up ? (
          <button type="button" className="btn primary" onClick={() => window.location.assign(wanted())}>{tr("Revenir à Neo")}</button>
        ) : (
          <button type="button" className="btn" disabled={up === null} onClick={look}>{tr("Réessayer")}</button>
        )}
      </div>
      {err && <p className="error" role="alert">{err}</p>}
      {one ? (
        <>
          <header>
            <h1>{one.title}</h1>
            <p>{ago(one.at / 1000)}{one.cut && ` · ${tr("seule la fin est gardée")}`}</p>
          </header>
          <Transcript messages={one.messages} />
        </>
      ) : (
        copies && (
          <>
            <header>
              <h1>{tr("Vos dernières conversations")}</h1>
              {since ? <p>{tr("Copiées {0}", ago(since / 1000))}</p> : null}
            </header>
            {copies.length === 0 ? (
              <p className="muted">{since === null ? tr("Cet appareil ne garde aucune conversation.") : tr("Aucune conversation à lire pour l'instant.")}</p>
            ) : (
              <ul className="offline-list">
                {copies.map((c) => (
                  <li key={c.id}>
                    <a href={`#${encodeURIComponent(c.id)}`}>
                      <span className="offline-title">{c.title}</span>
                      <span className="muted small">{ago(c.at / 1000)}</span>
                    </a>
                  </li>
                ))}
              </ul>
            )}
          </>
        )
      )}
    </main>
  );
}
