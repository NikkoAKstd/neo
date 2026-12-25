"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useRef, useState } from "react";
import { httpOrigin } from "@/lib/api";
import { hostUrl, parseHostMessage } from "@/lib/studio";

function isDark(): boolean {
  const t = document.documentElement.dataset.theme;
  return t === "dark" || (t !== "light" && window.matchMedia("(prefers-color-scheme: dark)").matches);
}

/**
 * Le rendu d'un source Mermaid, dans une iframe isolée (`sandbox="allow-scripts"`) : le SVG ne quitte jamais le
 * cadre. Chaque nouveau `code` est rendu (le plus récent gagne) ; `onError` reçoit le message de Mermaid, ou `""`
 * quand le rendu réussit.
 */
export function MermaidFrame({ code, title, onError }: { code: string; title: string; onError?: (message: string) => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const [ready, setReady] = useState(false);
  const seq = useRef(0);
  const last = useRef(0);
  const report = useRef(onError);
  report.current = onError;
  useEffect(() => {
    const on = (e: MessageEvent) => {
      if (e.source !== ref.current?.contentWindow) return;
      const ev = parseHostMessage(e.data);
      if (!ev) return;
      if (ev.event === "ready") setReady(true);
      // Une réponse à un ancien rendu est ignorée.
      else if (ev.event === "rendered" && ev.id === last.current) report.current?.("");
      else if (ev.event === "error" && ev.id === last.current) report.current?.(ev.message || tr("Diagramme invalide"));
    };
    window.addEventListener("message", on);
    return () => window.removeEventListener("message", on);
  }, []);
  useEffect(() => {
    if (!ready) return;
    const id = ++seq.current;
    last.current = id;
    ref.current?.contentWindow?.postMessage(JSON.stringify({ action: "render", id, code, dark: isDark() }), "*");
  }, [ready, code]);
  return <iframe ref={ref} className="studio-frame mermaid-frame" title={title} src={hostUrl(httpOrigin(), "mermaid")} sandbox="allow-scripts" referrerPolicy="no-referrer" />;
}
