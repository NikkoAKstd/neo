"use client";

import { tr } from "@/lib/i18n";
import { Markdown, CodeBlock } from "./Markdown";
import { Icon } from "./Icon";
import { splitFrontmatter, viewKind } from "@/lib/highlight";
import { useEffect, useRef, useState } from "react";

/** Au-delà, on n'applique pas la coloration (coût) : le fichier reste lisible en texte brut. */
const HIGHLIGHT_MAX = 200_000;

/** Une zone qui défile se parcourt aussi au clavier : elle prend le focus, seulement quand son contenu dépasse. */
function Scrollable({ className, children }: { className: string; children: React.ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [scrolls, setScrolls] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const check = () => setScrolls(el.scrollHeight > el.clientHeight + 1 && getComputedStyle(el).overflowY !== "visible");
    const ro = new ResizeObserver(check);
    ro.observe(el);
    check();
    return () => ro.disconnect();
  }, [children]);
  return (
    <div ref={ref} className={className} {...(scrolls ? { tabIndex: 0, role: "region", "aria-label": tr("Contenu du document") } : {})}>
      {children}
    </div>
  );
}

/** Contenu en lecture : Markdown rendu (en-tête YAML à part), ou code coloré d'après le nom du fichier. */
export function DocView({ value: raw, path, markdown, empty, source }: { value: string; path?: string; markdown?: boolean; empty?: string; source?: boolean }) {
  // Jamais d'exception au rendu : une valeur absente s'affiche comme un document vide.
  const value = typeof raw === "string" ? raw : "";
  if (!value.trim()) return <div className="doc-empty">{empty ?? tr("Vide.")}</div>;
  const kind = markdown ? { kind: "markdown" as const } : path ? viewKind(path) : { kind: "markdown" as const };
  // « Source » : un Markdown s'affiche en code, tel qu'il est écrit.
  if (source && kind.kind === "markdown") {
    return (
      <Scrollable className="doc-view code">
        <CodeBlock code={value} lang="markdown" />
      </Scrollable>
    );
  }
  if (kind.kind === "markdown") {
    const { front, body } = splitFrontmatter(value);
    return (
      <Scrollable className="doc-view">
        {front !== null && <CodeBlock code={front} lang="yaml" />}
        <Markdown text={body} />
      </Scrollable>
    );
  }
  return (
    <Scrollable className="doc-view code">
      <CodeBlock code={value} lang={value.length > HIGHLIGHT_MAX ? null : kind.lang} />
    </Scrollable>
  );
}

/**
 * Document éditable : aperçu par défaut, bouton « Modifier » pour passer en mode code (zone de texte) et
 * « Aperçu » pour revenir. Les boutons d'enregistrement restent à l'appelant : le texte modifié est
 * conservé en passant d'un mode à l'autre.
 */
export function DocPanel({
  title,
  value,
  viewValue,
  onChange,
  path,
  markdown,
  readOnly,
  empty,
  label,
  rows = 16,
  dirty,
  startEditing,
  actions,
}: {
  title?: string;
  value: string;
  /** Texte rendu à la place de `value` en mode aperçu (ex. entrées de mémoire séparées par des filets). */
  viewValue?: string;
  onChange?: (v: string) => void;
  path?: string;
  markdown?: boolean;
  readOnly?: boolean;
  empty?: string;
  label: string;
  rows?: number;
  dirty?: boolean;
  /** S'ouvre en modification (un document à écrire). */
  startEditing?: boolean;
  /** Boutons ajoutés à droite de l'en-tête (ex. Fermer). */
  actions?: React.ReactNode;
}) {
  const [editing, setEditing] = useState(!!startEditing);
  const canEdit = !readOnly && !!onChange;
  return (
    <section className="doc" aria-label={label}>
      <header className="doc-head">
        <div className="doc-title">
          {title && <span>{title}</span>}
          {dirty && <span className="badge warn">{tr("Modifié")}</span>}
          {readOnly && <span className="badge">{tr("Lecture seule")}</span>}
        </div>
        <div className="doc-actions">
        {actions}
        {canEdit && (
          <button type="button" className="btn ghost" aria-pressed={editing} onClick={() => setEditing((e) => !e)}>
            <Icon name={editing ? "search" : "pencil"} size={15} />
            {editing ? tr("Aperçu") : tr("Modifier")}
          </button>
        )}
        </div>
      </header>
      {editing && canEdit ? (
        <textarea
          className="input editor doc-editor"
          aria-label={`${label} (code)`}
          rows={rows}
          spellCheck={false}
          autoFocus
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
      ) : (
        <DocView value={viewValue ?? value} path={path} markdown={markdown} empty={empty} />
      )}
    </section>
  );
}
