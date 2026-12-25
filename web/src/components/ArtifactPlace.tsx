"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { createFolder, listFolders, type ArtifactFolder, type Placement } from "@/lib/artifacts";
import { projectTree } from "@/lib/projects";
import { errorText } from "@/lib/rpc";

export type ProjectOption = { id: string; name: string };

/** Les dossiers d'artefacts et les projets proposés pour ranger. `reload` relit les dossiers (après création, renommage…). */
export function usePlaceOptions(enabled = true): { folders: ArtifactFolder[]; projects: ProjectOption[]; reload: () => void } {
  const [folders, setFolders] = useState<ArtifactFolder[]>([]);
  const [projects, setProjects] = useState<ProjectOption[]>([]);
  const reload = useCallback(() => {
    listFolders().then(setFolders).catch(() => setFolders([]));
  }, []);
  useEffect(() => {
    if (!enabled) return;
    reload();
    projectTree()
      .then((r) => setProjects(r.filter((p) => !p.isNoProject).map((p) => ({ id: p.id, name: p.label || p.name }))))
      .catch(() => setProjects([]));
  }, [enabled, reload]);
  return { folders, projects, reload };
}

const KEEP = "__keep";
const NONE = "__none";
const NEW = "__new";

/**
 * « Déplacer… » : le dossier et le projet d'un ou plusieurs artefacts. Chaque liste commence par « ne pas changer »
 * (utile pour plusieurs artefacts) ; « Nouveau dossier… » en crée un au passage.
 */
export function MoveDialog({
  count,
  current,
  folders,
  projects,
  onClose,
  onApply,
  onFoldersChanged,
}: {
  count: number;
  /** Le rangement actuel quand un seul artefact est déplacé : présélectionné. */
  current?: { folder_id: string | null; project_id: string | null };
  folders: ArtifactFolder[];
  projects: ProjectOption[];
  onClose: () => void;
  onApply: (place: Placement) => Promise<void>;
  onFoldersChanged: () => void;
}) {
  const single = current !== undefined;
  const [folder, setFolder] = useState(single ? (current.folder_id ?? NONE) : KEEP);
  const [project, setProject] = useState(single ? (current.project_id ?? NONE) : KEEP);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    box.current?.querySelector("select")?.focus();
  }, []);

  const apply = async () => {
    setBusy(true);
    setErr("");
    try {
      const place: Placement = {};
      if (folder === NEW) {
        const f = await createFolder(name);
        onFoldersChanged();
        place.folder_id = f.id;
      } else if (folder !== KEEP) place.folder_id = folder === NONE ? null : folder;
      if (project !== KEEP) place.project_id = project === NONE ? null : project;
      if (place.folder_id === undefined && place.project_id === undefined) return onClose();
      await onApply(place);
      onClose();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return createPortal(
    <div className="pal-back" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div
        ref={box}
        className="dlg"
        role="dialog"
        aria-modal="true"
        aria-label={tr("Déplacer")}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            onClose();
          }
        }}
      >
        <h2>{count > 1 ? tr("Déplacer {0} artefacts", count) : tr("Déplacer l'artefact")}</h2>
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            e.stopPropagation();
            void apply();
          }}
        >
          <label className="field">
            {tr("Dossier")}
            <select className="input" value={folder} onChange={(e) => setFolder(e.target.value)}>
              {!single && <option value={KEEP}>{tr("— ne pas changer —")}</option>}
              <option value={NONE}>{tr("Aucun dossier (racine)")}</option>
              {folders.map((f) => (
                <option key={f.id} value={f.id}>{f.name}</option>
              ))}
              <option value={NEW}>{tr("Nouveau dossier…")}</option>
            </select>
          </label>
          {folder === NEW && (
            <label className="field">
              {tr("Nom du dossier")}
              <input className="input" value={name} maxLength={60} autoFocus onChange={(e) => setName(e.target.value)} />
            </label>
          )}
          <label className="field">
            {tr("Projet")}
            <select className="input" value={project} onChange={(e) => setProject(e.target.value)}>
              {!single && <option value={KEEP}>{tr("— ne pas changer —")}</option>}
              <option value={NONE}>{tr("Aucun projet")}</option>
              {projects.map((p) => (
                <option key={p.id} value={p.id}>{p.name}</option>
              ))}
            </select>
          </label>
          {err && <p className="error small" role="alert">{err}</p>}
          <div className="card-actions">
            <button type="submit" className="btn primary" disabled={busy || (folder === NEW && !name.trim())}>{tr("Déplacer")}</button>
            <button type="button" className="btn" onClick={onClose}>{tr("Annuler")}</button>
          </div>
        </form>
      </div>
    </div>,
    document.body,
  );
}

/**
 * Appui long (≈ 0,45 s, sans bouger) : appelle `onLongPress`. Le clic qui suit le relâchement est avalé (`wasLong`),
 * et le menu contextuel du navigateur est retenu pour un doigt (il s'ouvrirait en même temps).
 */
export function useLongPress(onLongPress: (id: string) => void, ms = 450) {
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const start = useRef<{ x: number; y: number } | null>(null);
  const fired = useRef(false);
  const touch = useRef(false);
  const cancel = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
  };
  useEffect(() => cancel, []);
  return {
    /** À étaler sur l'élément : `{...press.bind(id)}`. */
    bind: (id: string) => ({
      onPointerDown: (e: React.PointerEvent) => {
        if (e.pointerType === "mouse" && e.button !== 0) return;
        touch.current = e.pointerType !== "mouse";
        fired.current = false;
        start.current = { x: e.clientX, y: e.clientY };
        cancel();
        timer.current = setTimeout(() => {
          fired.current = true;
          navigator.vibrate?.(15);
          onLongPress(id);
        }, ms);
      },
      onPointerMove: (e: React.PointerEvent) => {
        const s = start.current;
        if (s && Math.hypot(e.clientX - s.x, e.clientY - s.y) > 10) cancel();
      },
      onPointerUp: cancel,
      onPointerCancel: cancel,
      onPointerLeave: cancel,
      onContextMenu: (e: React.MouseEvent) => {
        if (touch.current) e.preventDefault();
      },
    }),
    /** Vrai (une seule fois) si le clic qui arrive est la fin d'un appui long. */
    wasLong: () => {
      const v = fired.current;
      fired.current = false;
      return v;
    },
  };
}
