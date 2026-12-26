"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { tr, trn } from "@/lib/i18n";
import { sandboxDoc } from "@/lib/artifacts";
import { getLive, liveError, liveMessage, nextLook, stopLive, type Live } from "@/lib/artifactLive";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";
import { askConfirm } from "./Dialogs";
import { Icon } from "./Icon";
import { Info } from "./Info";

/** Une page HTML dans son cadre isolé et, si elle a des sources, ses chiffres tenus à jour tant qu'on la regarde. */
export function LiveFrame({ id, title, content }: { id?: string; title: string; content: string }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const last = useRef<Live | null>(null);
  const [live, setLive] = useState<Live | null>(null);
  const [mine, setMine] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");

  const send = useCallback(() => {
    if (last.current) frame.current?.contentWindow?.postMessage(liveMessage(last.current), "*");
  }, []);
  const look = useCallback(
    async (fresh = false) => {
      if (!id) return;
      if (fresh) setBusy(true);
      try {
        const r = await getLive(id, fresh);
        last.current = r.live;
        setLive(r.live);
        setMine(!!r.can_edit);
        setErr("");
        send();
      } catch (e) {
        // La page reste lisible avec ses derniers chiffres ; seul un geste de la personne montre l'erreur.
        if (fresh) setErr(errorText(e));
      } finally {
        if (fresh) setBusy(false);
      }
    },
    [id, send],
  );
  // `content` : une nouvelle version de la page arrive souvent avec ses sources.
  useEffect(() => void look(), [look, content]);
  useEffect(() => {
    if (!live) return;
    const t = setTimeout(() => document.visibilityState === "visible" && void look(), nextLook(live, Date.now() / 1000));
    const back = () => document.visibilityState === "visible" && Date.now() / 1000 - live.tried_at > live.every_s && void look();
    document.addEventListener("visibilitychange", back);
    return () => {
      clearTimeout(t);
      document.removeEventListener("visibilitychange", back);
    };
  }, [live, look]);

  const stop = async () => {
    if (!id || !(await askConfirm({ title: tr("Arrêter la mise à jour ?"), help: tr("La page garde les chiffres qu'elle affiche d'elle-même. Pour reprendre, demandez-le à l'agent."), ok: tr("Arrêter") }))) return;
    stopLive(id).then(() => {
      last.current = null;
      setLive(null);
    }, (e) => setErr(errorText(e)));
  };

  const failing = live ? Object.entries(live.errors) : [];
  return (
    <>
      {live && (
        <div className="art-live" role="status">
          <Icon name={failing.length ? "alert" : "refresh"} size={14} />
          <span>{live.fresh_at ? tr("Chiffres mis à jour {0}", ago(live.fresh_at)) : tr("Pas encore de chiffres")}</span>
          {failing.length > 0 && <span className="art-live-bad">{trn(failing.length, "{0} source ne répond pas", "{0} sources ne répondent pas")}</span>}
          <Info about={tr("D'où viennent ces chiffres")}>
            {live.sources.map((s) => (
              <span key={s.name} className="art-live-source">
                <code>{s.line}</code>
                {live.errors[s.name] && <span>{liveError(live.errors[s.name]!)}</span>}
              </span>
            ))}
            <span>{tr("Mis à jour quand la page est ouverte, toutes les {0} min au plus, sans appeler de modèle.", Math.round(live.every_s / 60))}</span>
          </Info>
          <span className="art-live-acts">
            <button type="button" className="btn small" disabled={busy} onClick={() => void look(true)}>{tr("Actualiser")}</button>
            {mine && <button type="button" className="icon-btn" aria-label={tr("Arrêter la mise à jour")} title={tr("Arrêter la mise à jour")} onClick={() => void stop()}><Icon name="close" size={14} /></button>}
          </span>
        </div>
      )}
      {err && <p className="error art-live-err" role="alert">{err}</p>}
      <iframe
        ref={frame}
        className="art-frame html"
        title={tr("Aperçu : {0}", title)}
        // Pas de allow-same-origin : la page n'atteint ni l'application ni son jeton ; la politique du document
        // (sandboxDoc) lui coupe en plus tout accès réseau. Ses chiffres lui sont donnés par message.
        sandbox="allow-scripts allow-modals allow-popups-to-escape-sandbox"
        referrerPolicy="no-referrer"
        srcDoc={sandboxDoc(content, "html")}
        onLoad={send}
      />
    </>
  );
}
