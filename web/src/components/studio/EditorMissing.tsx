"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useState } from "react";
import Link from "next/link";
import { editorState, type EditorId, type EditorState } from "@/lib/studio";
import { errorText } from "@/lib/rpc";

export const EDITOR_NAME: Record<EditorId, string> = { drawio: "draw.io", mermaid: "Mermaid", excalidraw: "Excalidraw", ffmpeg: "ffmpeg" };
const SIZE: Record<EditorId, string> = { drawio: "50", mermaid: "5", excalidraw: "12", ffmpeg: "21" };

/** L'état d'un éditeur du serveur (installé ou non), lu une fois. */
export function useEditorState(id: EditorId): { state: EditorState | null; err: string } {
  const [state, setState] = useState<EditorState | null>(null);
  const [err, setErr] = useState("");
  useEffect(() => {
    editorState(id).then(setState).catch((e) => setErr(errorText(e)));
  }, [id]);
  return { state, err };
}

/** Ce qu'on montre quand l'éditeur n'est pas installé sur ce serveur. */
export function EditorMissing({ editor, state }: { editor: EditorId; state: EditorState }) {
  return (
    <div className="studio-missing">
      <p>
        <b>{tr("{0} n'est pas installé sur ce serveur.", EDITOR_NAME[editor])}</b>
      </p>
      <p className="muted small">
        {state.state === "installing"
          ? tr("Installation en cours…")
          : tr("Un administrateur peut l'installer dans Réglages › Système › Studio (téléchargement unique, environ {0} Mo).", SIZE[editor])}
      </p>
      <Link className="btn" href="/settings/?tab=system">
        {tr("Ouvrir les réglages")}
      </Link>
    </div>
  );
}
