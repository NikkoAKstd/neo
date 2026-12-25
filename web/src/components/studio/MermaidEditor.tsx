"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useRef, useState } from "react";
import { Icon } from "../Icon";
import { type Artifact } from "@/lib/artifacts";
import { SaveBar } from "./SaveBar";
import { useStudioSave } from "./useStudioSave";
import { EditorMissing, useEditorState } from "./EditorMissing";
import { MermaidFrame } from "./MermaidFrame";

/** Délai avant de redessiner après une frappe. */
const RENDER_DELAY_MS = 400;

/**
 * L'éditeur Mermaid : le source dans un champ de texte natif (le meilleur choix au toucher) et le diagramme
 * redessiné en direct à côté (au-dessus sur mobile). Une erreur de syntaxe s'affiche sous le champ sans effacer
 * le dernier dessin valide. Enregistrement automatique.
 */
export function MermaidEditor({ art, content, onSaved, onReload }: { art: Artifact; content: string; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  const { state, err } = useEditorState("mermaid");
  if (err) return <div className="art-error" role="alert"><Icon name="alert" size={14} /> {err}</div>;
  if (!state) return <div className="art-skeleton" aria-busy="true" />;
  if (!state.installed) return <EditorMissing editor="mermaid" state={state} />;
  return <Editor art={art} content={content} onSaved={onSaved} onReload={onReload} />;
}

function Editor({ art, content, onSaved, onReload }: { art: Artifact; content: string; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  const [value, setValue] = useState(content);
  const [shown, setShown] = useState(content);
  const [error, setError] = useState("");
  const save = useStudioSave(art, onSaved);
  const { queue } = save;
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const change = useCallback(
    (text: string) => {
      setValue(text);
      if (timer.current) clearTimeout(timer.current);
      timer.current = setTimeout(() => setShown(text), RENDER_DELAY_MS);
      // Un source vide n'est pas un diagramme : on ne l'enregistre pas (le serveur le refuserait).
      if (text.trim()) queue(text);
    },
    [queue],
  );
  useEffect(() => () => void (timer.current && clearTimeout(timer.current)), []);
  return (
    <div className="studio-editor">
      <SaveBar save={save} what={tr("diagramme")} onReload={onReload} />
      <div className="studio-pane mode-split mermaid-pane">
        <div className="mermaid-source">
          <textarea
            className="input editor studio-text"
            aria-label={tr("Source Mermaid")}
            spellCheck={false}
            autoCapitalize="off"
            autoCorrect="off"
            value={value}
            onChange={(e) => change(e.target.value)}
          />
          {!value.trim() && <div className="banner mermaid-error" role="status">{tr("Un diagramme vide ne s'enregistre pas : la dernière version reste en place.")}</div>}
          {error && value.trim() && (
            <div className="banner error mermaid-error" role="alert">
              <Icon name="alert" size={14} /> <pre>{error}</pre>
            </div>
          )}
        </div>
        <MermaidFrame code={shown} title={tr("Rendu Mermaid : {0}", art.title)} onError={setError} />
      </div>
    </div>
  );
}
