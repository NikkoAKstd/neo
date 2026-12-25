"use client";

import { tr } from "@/lib/i18n";
import { Icon } from "../Icon";
import { CodeBlock } from "../Markdown";
import { useEditorState } from "./EditorMissing";
import { MermaidFrame } from "./MermaidFrame";

/** Un diagramme Mermaid en lecture : rendu par l'éditeur du serveur ; sans lui, le source. */
export function MermaidView({ code, title }: { code: string; title: string }) {
  const { state, err } = useEditorState("mermaid");
  if (err) return <div className="art-error" role="alert"><Icon name="alert" size={14} /> {err}</div>;
  if (!state) return <div className="art-skeleton" aria-busy="true" />;
  if (!state.installed) {
    return (
      <div className="art-code">
        <p className="muted small">{tr("Mermaid n'est pas installé sur ce serveur : voici le source.")}</p>
        <CodeBlock code={code} lang={null} />
      </div>
    );
  }
  return (
    <div className="mermaid-view">
      <MermaidFrame code={code} title={title} />
    </div>
  );
}
