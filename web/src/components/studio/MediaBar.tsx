"use client";

import type { ReactNode } from "react";
import { tr } from "@/lib/i18n";
import { Icon } from "../Icon";
import type { MediaStatus } from "./useMediaSave";

/** La ligne d'état d'un éditeur de média : enregistré / en cours / erreur, et le conflit (version écrite ailleurs). À droite, les actions de l'éditeur. */
export function MediaBar({ status, error, dirty, onReload, onKeep, children }: { status: MediaStatus; error: string; dirty: boolean; onReload: () => void; onKeep: () => void; children?: ReactNode }) {
  if (status === "conflict") {
    return (
      <div className="studio-bar conflict" role="alert">
        <Icon name="alert" size={14} />
        <span>{tr("Cet artefact a été modifié ailleurs entre-temps.")}</span>
        <button type="button" className="btn" onClick={onKeep}>
          {tr("Garder ma version")}
        </button>
        <button type="button" className="btn" onClick={onReload}>
          {tr("Recharger la leur")}
        </button>
      </div>
    );
  }
  const label = status === "saving" ? tr("Enregistrement…") : status === "error" ? tr("Échec de l'enregistrement") : dirty ? tr("Modifications non enregistrées") : status === "saved" ? tr("Enregistré (nouvelle version)") : tr("Aucune modification");
  return (
    <div className={`studio-bar media-bar ${status === "error" ? "error" : status === "saved" && !dirty ? "saved" : ""}`}>
      <div className="media-state" role="status" aria-live="polite">
        <Icon name={status === "saved" && !dirty ? "check" : status === "error" ? "alert" : "refresh"} size={14} />
        <span>{label}</span>
        {status === "error" && <span className="muted small">{error}</span>}
      </div>
      {children && <div className="media-actions">{children}</div>}
    </div>
  );
}
