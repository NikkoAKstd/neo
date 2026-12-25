"use client";

import { tr } from "@/lib/i18n";
import { locale } from "@/lib/i18n";
import { useEffect, useRef } from "react";
import { Icon } from "../Icon";
import { httpOrigin } from "@/lib/api";
import { type Artifact } from "@/lib/artifacts";
import { ExcalidrawBridge, hostUrl } from "@/lib/studio";
import { useStudioSave } from "./useStudioSave";
import { SaveBar } from "./SaveBar";
import { EditorMissing, useEditorState } from "./EditorMissing";

function isDark(): boolean {
  const t = document.documentElement.dataset.theme;
  return t === "dark" || (t !== "light" && window.matchMedia("(prefers-color-scheme: dark)").matches);
}

/**
 * Excalidraw dans la page : une iframe isolée (`sandbox="allow-scripts"`, origine opaque) servie par ce serveur
 * sous `/studio/excalidraw/`. Chaque modification est enregistrée avec un aperçu PNG.
 */
export function ExcalidrawEditor({ art, scene, onSaved, onReload }: { art: Artifact; scene: string; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  const { state, err } = useEditorState("excalidraw");
  if (err) return <div className="art-error" role="alert"><Icon name="alert" size={14} /> {err}</div>;
  if (!state) return <div className="art-skeleton" aria-busy="true" />;
  if (!state.installed) return <EditorMissing editor="excalidraw" state={state} />;
  return <Frame art={art} scene={scene} onSaved={onSaved} onReload={onReload} />;
}

function Frame({ art, scene, onSaved, onReload }: { art: Artifact; scene: string; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const save = useStudioSave(art, onSaved);
  const { queue } = save;
  const bridge = useRef<ExcalidrawBridge | null>(null);
  if (!bridge.current) {
    bridge.current = new ExcalidrawBridge(
      scene,
      { dark: isDark(), lang: locale() },
      // L'origine de l'iframe est opaque (« null ») : seul `*` peut la désigner ; la source est vérifiée à la réception.
      (m) => ref.current?.contentWindow?.postMessage(JSON.stringify(m), "*"),
      (x) => queue(x, () => bridge.current!.exportPng()),
    );
  }
  useEffect(() => {
    const on = (e: MessageEvent) => {
      if (e.source !== ref.current?.contentWindow) return;
      bridge.current?.receive(e.data);
    };
    window.addEventListener("message", on);
    return () => window.removeEventListener("message", on);
  }, []);
  return (
    <div className="studio-editor">
      <SaveBar save={save} what={tr("dessin")} onReload={onReload} />
      <iframe
        ref={ref}
        className="studio-frame"
        title={tr("Éditeur de dessins : {0}", art.title)}
        src={hostUrl(httpOrigin(), "excalidraw")}
        sandbox="allow-scripts"
        referrerPolicy="no-referrer"
      />
    </div>
  );
}
