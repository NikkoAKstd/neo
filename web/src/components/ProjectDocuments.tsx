"use client";

import { useCallback, useEffect, useState } from "react";
import { HttpError } from "@/lib/api";
import { DOCUMENTS_DIR, isPdf, isSearchable, openPdf } from "@/lib/documents";
import { joinPath, listDir, makeDir, type Entry } from "@/lib/files";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { projectSemantic, type SemanticFolder } from "@/lib/settings";
import { Icon } from "./Icon";
import { useFileOps } from "./useFileOps";
import { Info } from "./Info";

/** Les documents déposés dans un projet (son sous-dossier `documents`), que ses conversations cherchent et citent. */
export function ProjectDocuments({ project, files, readOnly }: { project: string; files: string; readOnly: boolean }) {
  const dir = joinPath(files, DOCUMENTS_DIR);
  const [entries, setEntries] = useState<Entry[] | null>(null);
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  const [over, setOver] = useState(false);
  // Outils éteints ou démon arrêté : ni liste ni dépôt possibles, la fiche du projet se passe de cette zone.
  const [off, setOff] = useState(false);

  const load = useCallback(() => {
    listDir(dir)
      .then((r) => {
        setEntries(r.entries.filter((e) => !e.isDirectory));
        setOff(false);
        setErr(r.error && r.error !== "ENOENT" ? tr("Dossier illisible ({0}).", r.error) : "");
      })
      .catch((e) => (setEntries([]), e instanceof HttpError && e.status === 503 ? setOff(true) : setErr(errorText(e))));
  }, [dir]);
  useEffect(() => {
    setEntries(null);
    setNote("");
    load();
  }, [load]);

  // Où part le texte de ces documents, et ce qui en est indexé : la personne qui les dépose doit pouvoir le savoir.
  const [sense, setSense] = useState<SemanticFolder | null>(null);
  useEffect(() => {
    let mine = true;
    projectSemantic(project).then((s) => mine && setSense(s), () => mine && setSense(null));
    return () => void (mine = false);
  }, [project, entries]);

  const ops = useFileOps({
    dir,
    entries: entries ?? [],
    reload: load,
    say: (text, level) => (level === "error" ? (setNote(""), setErr(text)) : (setErr(""), setNote(text))),
    // Le premier dépôt crée le dossier ; s'il existe déjà, l'envoi suit.
    prepare: () => makeDir(dir).catch(() => undefined),
  });

  if (off) return null;
  return (
    <section
      className={`project-docs${over ? " over" : ""}`}
      aria-label={tr("Documents")}
      onDragOver={(e) => {
        if (readOnly || !e.dataTransfer.types.includes("Files")) return;
        e.preventDefault();
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        setOver(false);
        if (readOnly || e.dataTransfer.files.length === 0) return;
        e.preventDefault();
        void ops.upload(Array.from(e.dataTransfer.files));
      }}
    >
      <div className="project-docs-head">
        <div>
          <h2 className="section-title">{tr("Documents")} <Info about={tr("Documents")}>{tr("Déposez ici des PDF, des documents Office ou des notes : les conversations du projet y cherchent la réponse et citent la page.")}</Info></h2>
        </div>
        {!readOnly && (
          <button type="button" className="btn" onClick={ops.pickUpload}>
            <Icon name="upload" size={14} /> {tr("Ajouter des documents")}
          </button>
        )}
      </div>
      {err && <div className="error small">{err}</div>}
      {note && !err && <div className="muted small" role="status">{note}</div>}
      {!!entries?.length && (
        <ul className="rows">
          {entries.map((e) => (
            <li key={e.path}>
              <button
                type="button"
                className="row-main"
                title={isPdf(e.path) ? tr("Ouvrir dans un nouvel onglet") : tr("Télécharger")}
                onClick={() => (isPdf(e.path) ? void openPdf(e.path).catch((x) => setErr(errorText(x))) : ops.download(e))}
              >
                <span>
                  <Icon name="file" size={15} /> {e.name}
                </span>
                {!isSearchable(e.name) && <span className="muted small">{tr("format non cherché")}</span>}
              </button>
              {!readOnly && (
                <button type="button" className="btn ghost" aria-label={tr("Supprimer {0}", e.name)} title={tr("Supprimer")} onClick={() => void ops.remove(e)}>
                  <Icon name="trash" size={14} />
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {sense?.enabled && (
        <p className="muted small">
          {[
            sense.host
              ? sense.local
                ? tr("Recherche par le sens : le texte reste sur la machine de neo")
                : tr("Recherche par le sens : le texte est envoyé à {0}", sense.host)
              : tr("Recherche par le sens : arrêtée, rien n'est envoyé"),
            sense.documents !== undefined && tr("{0} indexés sur {1}", sense.indexed ?? 0, sense.documents),
            !!sense.left_out && tr("{0} exclus", sense.left_out),
          ].filter(Boolean).join(" · ")}
        </p>
      )}
      {ops.hidden}
    </section>
  );
}
