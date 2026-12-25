"use client";

import { tr } from "@/lib/i18n";
import { Icon } from "../Icon";
import { useCallback, useEffect, useRef, useState } from "react";
import { type Artifact } from "@/lib/artifacts";
import { codeBlock, heading, link, numberLines, prefixLines, wrap, type Edit } from "@/lib/mdEdit";
import { Markdown } from "../Markdown";
import { SaveBar } from "./SaveBar";
import { useStudioSave } from "./useStudioSave";

type Mode = "edit" | "preview" | "split";

/**
 * L'éditeur de texte du Studio : un champ de texte natif (le meilleur choix au toucher : sélection, correcteur,
 * dictée), avec pour le Markdown une barre de mise en forme et un aperçu en direct. Enregistrement automatique.
 */
export function TextEditor({ art, content, onSaved, onReload }: { art: Artifact; content: string; onSaved: (a: Artifact, content: string) => void; onReload: () => void }) {
  const markdown = art.kind === "markdown";
  const [value, setValue] = useState(content);
  const [mode, setMode] = useState<Mode>("edit");
  const area = useRef<HTMLTextAreaElement>(null);
  const save = useStudioSave(art, onSaved);
  const { queue } = save;

  const change = useCallback(
    (text: string) => {
      setValue(text);
      queue(text);
    },
    [queue],
  );
  // Applique un geste de mise en forme à la sélection puis la rétablit (après le rendu du nouveau texte).
  const apply = (f: (text: string, s: number, e: number) => Edit) => {
    const el = area.current;
    if (!el) return;
    const r = f(value, el.selectionStart, el.selectionEnd);
    change(r.text);
    requestAnimationFrame(() => {
      el.focus();
      el.setSelectionRange(r.start, r.end);
    });
  };
  useEffect(() => {
    if (mode === "preview") return;
    area.current?.focus({ preventScroll: true });
  }, [mode]);

  const tools: Array<[string, React.ReactNode, () => void]> = markdown
    ? [
        [tr("Gras"), "B", () => apply((t, s, e) => wrap(t, s, e, "**", "**", tr("texte")))],
        [tr("Italique"), "I", () => apply((t, s, e) => wrap(t, s, e, "*", "*", tr("texte")))],
        [tr("Titre 1"), "H1", () => apply((t, s) => heading(t, s, 1))],
        [tr("Titre 2"), "H2", () => apply((t, s) => heading(t, s, 2))],
        [tr("Liste à puces"), "•", () => apply((t, s, e) => prefixLines(t, s, e, "- "))],
        [tr("Liste numérotée"), "1.", () => apply((t, s, e) => numberLines(t, s, e))],
        [tr("Citation"), <Icon key="i" name="quote" size={15} />, () => apply((t, s, e) => prefixLines(t, s, e, "> "))],
        [tr("Code en ligne"), "</>", () => apply((t, s, e) => wrap(t, s, e, "`", "`", "code"))],
        [tr("Bloc de code"), "{ }", () => apply((t, s, e) => codeBlock(t, s, e))],
        [tr("Lien"), <Icon key="i" name="link" size={15} />, () => apply((t, s, e) => link(t, s, e))],
      ]
    : [];
  const field = (
    <textarea
      ref={area}
      className="input editor studio-text"
      aria-label={tr("Contenu de l'artefact")}
      spellCheck={markdown || art.kind === "text"}
      autoCapitalize="off"
      value={value}
      onChange={(e) => change(e.target.value)}
    />
  );
  return (
    <div className="studio-editor">
      <SaveBar save={save} what={tr("document")} onReload={onReload} />
      {markdown && (
        <div className="studio-tools">
          <div className="seg" role="tablist" aria-label={tr("Affichage de l'éditeur")}>
            <button type="button" role="tab" aria-selected={mode === "edit"} onClick={() => setMode("edit")}>
              {tr("Écrire")}
            </button>
            <button type="button" role="tab" aria-selected={mode === "preview"} onClick={() => setMode("preview")}>
              {tr("Aperçu")}
            </button>
            <button type="button" role="tab" aria-selected={mode === "split"} className="wide-only" onClick={() => setMode("split")}>
              {tr("Les deux")}
            </button>
          </div>
          {mode !== "preview" && (
            <div className="studio-fmt" role="toolbar" aria-label={tr("Mise en forme")}>
              {tools.map(([label, glyph, run]) => (
                <button key={label} type="button" className="icon-btn txt" title={label} aria-label={label} onMouseDown={(e) => e.preventDefault()} onClick={run}>
                  {glyph}
                </button>
              ))}
            </div>
          )}
        </div>
      )}
      <div className={`studio-pane mode-${markdown ? mode : "edit"}`}>
        {(!markdown || mode !== "preview") && field}
        {markdown && mode !== "edit" && (
          <div className="studio-md art-doc" aria-label={tr("Aperçu")}>
            <Markdown text={value} />
          </div>
        )}
      </div>
    </div>
  );
}
