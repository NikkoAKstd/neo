"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useRef, useState } from "react";
import { errorText } from "@/lib/rpc";
import { Icon } from "../Icon";
import { useConvState } from "@/lib/useConversation";

/** Charge une donnée quand le socket est ouvert (le jeton se prend à ce moment) ; `reload` la relit. */
export function useLoad<T>(fn: () => Promise<T>, deps: unknown[] = []) {
  const st = useConvState();
  const [data, setData] = useState<T | null>(null);
  const [err, setErr] = useState("");
  // Changer vite de période ou de filtre lance plusieurs lectures : une réponse en retard n'écrase pas la dernière demandée.
  const seq = useRef(0);
  const reload = useCallback(() => {
    const mine = ++seq.current;
    fn()
      .then((d) => {
        if (mine !== seq.current) return;
        setData(d);
        setErr("");
      })
      .catch((e) => mine === seq.current && setErr(errorText(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
  useEffect(() => {
    if (st.conn === "open") reload();
  }, [st.conn, reload]);
  return { data, err, reload, setErr };
}

/**
 * Réf de rappel : à l'apparition d'un formulaire (ajout d'un modèle, d'une tâche…), la page défile jusqu'à lui.
 * Sur téléphone, il s'ouvre sinon sous le bouton, hors de l'écran, et l'on croit que rien ne s'est passé.
 */
export function reveal(el: HTMLElement | null) {
  if (!el || typeof el.scrollIntoView !== "function") return;
  el.style.scrollMarginTop = "12px";
  const calm = typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  // Après la mise en page : le formulaire vient d'être inséré.
  requestAnimationFrame(() => el.scrollIntoView({ behavior: calm ? "auto" : "smooth", block: "start" }));
}

/** Une erreur d'action. Elle reste collée en haut de l'écran : le bouton cliqué est souvent bien plus bas dans la page. */
export function Err({ text }: { text: string }) {
  const [seen, setSeen] = useState("");
  useEffect(() => {
    if (!text) setSeen("");
  }, [text]);
  if (!text || text === seen) return null;
  return (
    <div className="banner error stuck" role="alert">
      <span className="grow">{text}</span>
      <button type="button" className="icon-btn" aria-label={tr("Masquer l'erreur")} title={tr("Masquer l'erreur")} onClick={() => setSeen(text)}>
        <Icon name="close" size={14} />
      </button>
    </div>
  );
}

/** Le résultat d'une action, collé en haut lui aussi : on le lit d'où que l'on ait cliqué. */
export function Note({ text }: { text: string }) {
  const [seen, setSeen] = useState("");
  if (!text || text === seen) return null;
  return (
    <div className="banner ok stuck" role="status">
      <span className="grow">{text}</span>
      <button type="button" className="icon-btn" aria-label={tr("Masquer")} title={tr("Masquer")} onClick={() => setSeen(text)}>
        <Icon name="close" size={14} />
      </button>
    </div>
  );
}

/** Interrupteur accessible. */
export function Switch({ on, label, onChange, disabled }: { on: boolean; label: string; onChange: (v: boolean) => void; disabled?: boolean }) {
  return (
    <button type="button" role="switch" aria-checked={on} aria-label={label} disabled={disabled} className={`switch${on ? " on" : ""}`} onClick={() => onChange(!on)}>
      <span />
    </button>
  );
}

export function Stat({ label, value, hint }: { label: string; value: string; hint?: string }) {
  return (
    <div className="stat" title={hint}>
      <div className="stat-v">{value}</div>
      <div className="muted small">{label}</div>
    </div>
  );
}
