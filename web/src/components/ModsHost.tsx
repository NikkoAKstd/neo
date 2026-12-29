"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useRef, useState } from "react";
import { THEME_EVENT, currentTheme } from "@/lib/theme";
import { resolveVariant, statusText, themeVars, toastEvents, toastMessages, type ConvSlice, type StatusFields } from "@/lib/mods";
import { MODS_EVENT, stopPreview, useMods, usePreview } from "@/lib/useMods";
import { pluginEnable } from "@/lib/settings";
import { useConvState } from "@/lib/useConversation";

/** Applique les thèmes des mods actifs (variables CSS sur `:root`) et affiche leurs toasts. Ne rend aucun contenu de mod. */
export function ModsHost() {
  const mods = useMods();
  const st = useConvState();
  const [toasts, setToasts] = useState<Array<{ id: number; text: string }>>([]);
  const prev = useRef<ConvSlice | null>(null);
  const since = useRef<number | null>(null);
  const next = useRef(1);

  useEffect(() => {
    const root = document.documentElement;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    let applied: string[] = [];
    const apply = () => {
      for (const k of applied) root.style.removeProperty(k);
      const vars = themeVars(mods, resolveVariant(currentTheme(), mq.matches));
      applied = Object.keys(vars);
      for (const [k, v] of Object.entries(vars)) root.style.setProperty(k, v);
    };
    apply();
    window.addEventListener(THEME_EVENT, apply);
    mq.addEventListener("change", apply);
    return () => {
      window.removeEventListener(THEME_EVENT, apply);
      mq.removeEventListener("change", apply);
      for (const k of applied) root.style.removeProperty(k);
    };
  }, [mods]);

  useEffect(() => {
    const now = Date.now();
    const cur: ConvSlice = { conn: st.conn, running: st.running };
    if (cur.running && !prev.current?.running) since.current = now;
    const msgs = toastMessages(mods, toastEvents(prev.current, cur, since.current, now));
    prev.current = cur;
    if (!msgs.length) return;
    const fresh = msgs.map((text) => ({ id: next.current++, text }));
    setToasts((t) => [...t, ...fresh].slice(-4));
    const ids = new Set(fresh.map((f) => f.id));
    setTimeout(() => setToasts((t) => t.filter((x) => !ids.has(x.id))), 6000);
  }, [st.conn, st.running, mods]);

  const pv = usePreview();
  return (
    <>
      {pv && (
        <div className="mod-preview" role="status">
          <span>
            {tr("Aperçu de « {0} » : {1} s", pv.name, pv.left)}
          </span>
          <button
            type="button"
            className="btn"
            onClick={() =>
              void pluginEnable(pv.name, true)
                .then(() => (stopPreview(), window.dispatchEvent(new Event(MODS_EVENT))))
                .catch(() => stopPreview())
            }
          >
            {tr("Garder (activer)")}
          </button>
          <button type="button" className="btn ghost" onClick={stopPreview}>
            {tr("Annuler")}
          </button>
        </div>
      )}
      {toasts.length > 0 && (
        <div className="mod-toasts" role="status" aria-live="polite">
          {toasts.map((t) => (
            <div key={t.id} className="mod-toast">
              {t.text}
            </div>
          ))}
        </div>
      )}
    </>
  );
}

/** La ligne d'état d'un mod : un texte brut, composé d'après le gabarit. */
export function ModStatusLine() {
  const mods = useMods();
  const st = useConvState();
  const template = mods.find((m) => m.status)?.status?.template;
  if (!template) return null;
  const f: StatusFields = {
    model: st.model,
    profile: st.profile ?? "",
    project: st.project?.name ?? "",
    context_pct: st.usage.contextPercent ?? null,
    tokens_in: st.usage.inputTokens ?? 0,
    tokens_out: st.usage.outputTokens ?? 0,
    calls: st.usage.calls ?? 0,
    state: st.status,
  };
  const text = statusText(template, f);
  return text ? (
    <div className="mod-status" title={text}>
      {text}
    </div>
  ) : null;
}
