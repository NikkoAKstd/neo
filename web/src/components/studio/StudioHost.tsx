"use client";

import { type Artifact } from "@/lib/artifacts";
import { DrawioEditor } from "./DrawioEditor";
import { ImageEditor } from "./ImageEditor";
import { VideoEditor } from "./VideoEditor";
import { ExcalidrawEditor } from "./ExcalidrawEditor";
import { MermaidEditor } from "./MermaidEditor";
import { TextEditor } from "./TextEditor";

/** L'éditeur du Studio qui convient au type de l'artefact. `key` force un éditeur neuf quand le contenu change. */
export function StudioHost({ art, content, onSaved, onReload }: { art: Artifact; content: string; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  switch (art.kind) {
    case "diagram":
      return <DrawioEditor art={art} xml={content} onSaved={onSaved} onReload={onReload} />;
    case "mermaid":
      return <MermaidEditor art={art} content={content} onSaved={onSaved} onReload={onReload} />;
    case "excalidraw":
      return <ExcalidrawEditor art={art} scene={content} onSaved={onSaved} onReload={onReload} />;
    case "image":
      return <ImageEditor art={art} path={content} onSaved={onSaved} onReload={onReload} />;
    case "video":
      return <VideoEditor art={art} path={content} onSaved={onSaved} onReload={onReload} />;
    case "markdown":
    case "text":
    case "code":
      return <TextEditor art={art} content={content} onSaved={onSaved} onReload={onReload} />;
    default:
      return null;
  }
}
