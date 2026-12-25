"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useState } from "react";
import { Icon } from "../Icon";
import { fetchPreview, savePreview } from "@/lib/studio";
import { DiagramRender } from "./DiagramRender";
import { errorText } from "@/lib/rpc";

/**
 * L'aperçu d'un diagramme : l'image que le Studio a exportée à son dernier enregistrement. Sans elle (un diagramme
 * que l'agent vient de créer, ou une version ancienne), il est dessiné ici, hors écran, et l'image de la version
 * courante est rangée pour la fois suivante.
 */
export function DiagramPreview({ id, kind, content, title, version, current, onOpenStudio }: { id: string; kind: "diagram" | "excalidraw"; content: string; title: string; version?: number; current: boolean; onOpenStudio?: () => void }) {
  const [url, setUrl] = useState<string | null | undefined>(undefined);
  const [draw, setDraw] = useState(false);
  const [err, setErr] = useState("");
  useEffect(() => {
    let live = true;
    let made = "";
    setUrl(undefined);
    setDraw(!current);
    if (current) {
      fetchPreview(id)
        .then((u) => {
          if (u) made = u;
          if (!live) return void (u && URL.revokeObjectURL(u));
          if (u) setUrl(u);
          else setDraw(true);
        })
        .catch((e) => live && setErr(errorText(e)));
    }
    return () => {
      live = false;
      if (made) URL.revokeObjectURL(made);
    };
  }, [id, current, version, content]);
  const drawn = (png: string | null) => {
    setDraw(false);
    setUrl(png ? `data:image/png;base64,${png}` : null);
    // Un lecteur sans droit d'écriture voit l'image ; elle n'est simplement pas rangée.
    if (png && current && version) void savePreview(id, version, png).catch(() => {});
  };
  if (err) {
    return (
      <div className="art-error" role="alert">
        <Icon name="alert" size={14} /> {err}
      </div>
    );
  }
  if (url === undefined) {
    return (
      <>
        <div className="art-skeleton" aria-busy="true" />
        {draw && <DiagramRender kind={kind} content={content} onPng={drawn} />}
      </>
    );
  }
  if (url === null) {
    return (
      <div className="studio-missing">
        <p>{tr("L'aperçu de ce diagramme n'a pas pu être dessiné : voyez l'onglet Code.")}</p>
        {current && onOpenStudio && (
          <button type="button" className="btn primary" onClick={onOpenStudio}>
            <Icon name="layers" size={14} /> {tr("Ouvrir dans le Studio")}
          </button>
        )}
      </div>
    );
  }
  return (
    <div className="art-media-wrap diagram-preview">
      {/* eslint-disable-next-line @next/next/no-img-element */}
      <img className="art-media" src={url} alt={title} />
    </div>
  );
}
