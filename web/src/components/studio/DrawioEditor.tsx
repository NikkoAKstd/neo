"use client";

import { tr } from "@/lib/i18n";
import { locale } from "@/lib/i18n";
import { useEffect, useMemo, useRef } from "react";
import { Icon } from "../Icon";
import { httpOrigin } from "@/lib/api";
import { type Artifact } from "@/lib/artifacts";
import { DrawioBridge, drawioUrl } from "@/lib/studio";
import { useStudioSave } from "./useStudioSave";
import { SaveBar } from "./SaveBar";
import { EditorMissing, useEditorState } from "./EditorMissing";

/** Le thème de l'application, résolu (« auto » suit le système). */
function isDark(): boolean {
  const t = document.documentElement.dataset.theme;
  return t === "dark" || (t !== "light" && window.matchMedia("(prefers-color-scheme: dark)").matches);
}

/**
 * draw.io dans la page : une iframe isolée (`sandbox="allow-scripts"` seul, donc origine opaque : ni jeton, ni
 * stockage, ni page parente), servie par ce serveur sous `/studio/drawio/`. Chaque modification est enregistrée
 * (voir `useStudioSave`) avec un aperçu PNG.
 */
export function DrawioEditor({ art, xml, onSaved, onReload }: { art: Artifact; xml: string; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  const { state, err } = useEditorState("drawio");
  if (err) return <div className="art-error" role="alert"><Icon name="alert" size={14} /> {err}</div>;
  if (!state) return <div className="art-skeleton" aria-busy="true" />;
  if (!state.installed) return <EditorMissing editor="drawio" state={state} />;
  return <Frame art={art} xml={xml} onSaved={onSaved} onReload={onReload} />;
}

function Frame({ art, xml, onSaved, onReload }: { art: Artifact; xml: string; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const save = useStudioSave(art, onSaved);
  const { queue } = save;
  // L'adresse est figée à l'ouverture : changer de thème ne doit pas recharger l'éditeur en plein travail.
  const src = useMemo(
    () => drawioUrl(httpOrigin(), { lang: locale(), dark: isDark(), mobile: window.matchMedia("(max-width: 700px)").matches }),
    [],
  );
  const bridge = useRef<DrawioBridge | null>(null);
  if (!bridge.current) {
    bridge.current = new DrawioBridge(
      xml,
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
      <SaveBar save={save} what={tr("diagramme")} onReload={onReload} />
      <iframe
        ref={ref}
        className="studio-frame"
        title={tr("Éditeur de diagrammes : {0}", art.title)}
        src={src}
        sandbox="allow-scripts"
        referrerPolicy="no-referrer"
      />
    </div>
  );
}
