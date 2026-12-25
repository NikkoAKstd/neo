"use client";

import { useEffect, useRef, useState } from "react";
import { httpOrigin } from "@/lib/api";
import { locale } from "@/lib/i18n";
import { DrawioBridge, ExcalidrawBridge, drawioUrl, editorState, hostUrl } from "@/lib/studio";

/** Au-delà, on renonce : l'éditeur ne répond pas. */
const GIVE_UP_MS = 30_000;

/**
 * Dessine un diagramme sans ouvrir le Studio : la même iframe isolée, hors écran, à qui l'on demande seulement son
 * image PNG. `onPng` reçoit `null` si l'éditeur n'est pas installé, ne répond pas ou rend une image trop grosse.
 */
export function DiagramRender({ kind, content, onPng }: { kind: "diagram" | "excalidraw"; content: string; onPng: (png: string | null) => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const [src, setSrc] = useState("");
  const done = useRef(onPng);
  done.current = onPng;
  useEffect(() => {
    let live = true;
    let over = false;
    const finish = (png: string | null) => {
      if (!live || over) return;
      over = true;
      done.current(png);
    };
    const post = (m: object) => ref.current?.contentWindow?.postMessage(JSON.stringify(m), "*");
    const bridge =
      kind === "diagram"
        ? new DrawioBridge(content, post, () => {}, () => void (bridge as DrawioBridge).exportPng(10_000).then(finish))
        : new ExcalidrawBridge(content, { dark: false, lang: locale() }, post, () => {}, () => void (bridge as ExcalidrawBridge).exportPng(10_000).then(finish));
    const on = (e: MessageEvent) => {
      if (e.source === ref.current?.contentWindow) bridge.receive(e.data);
    };
    window.addEventListener("message", on);
    const t = setTimeout(() => finish(null), GIVE_UP_MS);
    editorState(kind === "diagram" ? "drawio" : "excalidraw")
      .then((s) => {
        if (!live) return;
        if (!s.installed) return finish(null);
        setSrc(kind === "diagram" ? drawioUrl(httpOrigin(), { lang: locale(), dark: false, mobile: false }) : hostUrl(httpOrigin(), "excalidraw"));
      })
      .catch(() => finish(null));
    return () => {
      live = false;
      clearTimeout(t);
      window.removeEventListener("message", on);
    };
  }, [kind, content]);
  if (!src) return null;
  return <iframe ref={ref} className="studio-offscreen" src={src} sandbox="allow-scripts" referrerPolicy="no-referrer" tabIndex={-1} aria-hidden="true" title="" />;
}
