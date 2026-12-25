"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { THEME_EVENT } from "@/lib/theme";
import { modPanelPage } from "@/lib/settings";
import { useMods } from "@/lib/useMods";
import { useConvState } from "@/lib/useConversation";
import { PANEL_SANDBOX, answer, buildSrcdoc, parseMessage, readThemeTokens, sourceData, type PanelContext } from "@/lib/panels";

type Tab = { mod: string; id: string; title: string; data: string[] };

/** État du navigateur que les sources `session` et `theme` exposent, en lecture seule. */
function useContext(): PanelContext {
  const st = useConvState();
  const [themeTick, setThemeTick] = useState(0);
  useEffect(() => {
    const on = () => setThemeTick((t) => t + 1);
    window.addEventListener(THEME_EVENT, on);
    return () => window.removeEventListener(THEME_EVENT, on);
  }, []);
  return useMemo(() => {
    void themeTick;
    const ssr = typeof document === "undefined";
    return {
      session: {
        model: st.model,
        profile: st.profile ?? "",
        project: st.project?.name ?? "",
        state: st.status,
        running: st.running,
        context_pct: st.usage.contextPercent ?? null,
        tokens_in: st.usage.inputTokens ?? 0,
        tokens_out: st.usage.outputTokens ?? 0,
        calls: st.usage.calls ?? 0,
      },
      theme: ssr ? { variant: "dark", tokens: {} } : { variant: document.documentElement.dataset.theme === "light" ? "light" : "dark", tokens: readThemeTokens(getComputedStyle(document.documentElement)) },
    };
  }, [st.model, st.profile, st.project, st.status, st.running, st.usage, themeTick]);
}

/** Un panneau : sa page dans un iframe sans allow-same-origin, relié au shell par postMessage seulement. */
function Panel({ tab, ctx }: { tab: Tab; ctx: PanelContext }) {
  const [html, setHtml] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const frame = useRef<HTMLIFrameElement>(null);
  const subs = useRef(new Set<string>());
  const ctxRef = useRef(ctx);
  ctxRef.current = ctx;

  useEffect(() => {
    let live = true;
    setHtml(null);
    setErr("");
    modPanelPage(tab.mod, tab.id)
      .then((r) => live && setHtml(r.html))
      .catch((e: unknown) => live && setErr(e instanceof Error ? e.message : tr("panneau indisponible")));
    return () => {
      live = false;
    };
  }, [tab.mod, tab.id]);

  const post = useCallback((msg: unknown) => frame.current?.contentWindow?.postMessage(msg, "*"), []);

  useEffect(() => {
    const on = (e: MessageEvent) => {
      // Seul CE panneau parle ; le reste (autre fenêtre, extension) est ignoré.
      if (!frame.current || e.source !== frame.current.contentWindow) return;
      const m = parseMessage(e.data);
      if (!m) return;
      if (m.type === "neo:request") post(answer(m, tab.data, ctxRef.current));
      else if (m.type === "neo:subscribe") {
        if (sourceData(m.source, tab.data, ctxRef.current) === undefined) return;
        subs.current.add(m.source);
        post({ type: "neo:update", source: m.source, data: sourceData(m.source, tab.data, ctxRef.current) });
      } else subs.current.delete(m.source);
    };
    window.addEventListener("message", on);
    return () => window.removeEventListener("message", on);
  }, [tab.data, post]);

  useEffect(() => {
    for (const s of subs.current) {
      const data = sourceData(s, tab.data, ctx);
      if (data !== undefined) post({ type: "neo:update", source: s, data });
    }
  }, [ctx, tab.data, post]);

  if (err) return <p className="mod-dock-note">{err}</p>;
  if (html === null) return <p className="mod-dock-note">{tr("Chargement…")}</p>;
  return <iframe ref={frame} className="mod-dock-frame" title={tab.title} sandbox={PANEL_SANDBOX} referrerPolicy="no-referrer" srcDoc={buildSrcdoc(html, ctx.theme.variant)} />;
}

/** Dock à droite : un onglet par panneau consenti d'un mod actif. Absent sans panneau (et en mode sûr). */
export function ModDock() {
  const mods = useMods();
  const ctx = useContext();
  const tabs: Tab[] = useMemo(() => mods.filter((m) => m.panels_consented).flatMap((m) => (m.panels ?? []).map((p) => ({ mod: m.name, id: p.id, title: p.title, data: p.data }))), [mods]);
  const [open, setOpen] = useState(false);
  const [cur, setCur] = useState(0);
  const tab = tabs[Math.min(cur, tabs.length - 1)];
  if (!tab) return null;
  return (
    <>
      <button type="button" className="mod-dock-toggle" aria-expanded={open} aria-controls="mod-dock" onClick={() => setOpen((o) => !o)} title={open ? tr("Fermer le panneau") : tr("Ouvrir le panneau")}>
        {open ? "›" : "‹"}
      </button>
      {open && (
        <aside id="mod-dock" className="mod-dock" aria-label={tr("Panneau de mod")}>
          <div className="mod-dock-tabs" role="tablist">
            {tabs.map((t, i) => (
              <button key={`${t.mod}/${t.id}`} type="button" role="tab" aria-selected={tab === t} className={tab === t ? "on" : ""} onClick={() => setCur(i)} title={tr("{0} (mod {1})", t.title, t.mod)}>
                {t.title}
              </button>
            ))}
          </div>
          <Panel key={`${tab.mod}/${tab.id}`} tab={tab} ctx={ctx} />
        </aside>
      )}
    </>
  );
}
