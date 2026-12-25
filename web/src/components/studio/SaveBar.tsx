"use client";

import { tr } from "@/lib/i18n";
import { Icon } from "../Icon";
import type { SaveStatus } from "./useStudioSave";

type Save = { status: SaveStatus; error: string; flush: () => Promise<void>; keepMine: () => Promise<void> };

/** La ligne d'état d'un éditeur : enregistré / en cours / erreur, et le choix à faire en cas de conflit. */
export function SaveBar({ save, what, onReload }: { save: Save; what: string; onReload: () => void }) {
  if (save.status === "conflict") {
    return (
      <div className="studio-bar conflict" role="alert">
        <Icon name="alert" size={14} />
        <span>{tr("Ce {0} a été modifié ailleurs entre-temps.", what)}</span>
        <button type="button" className="btn" onClick={() => void save.keepMine()}>
          {tr("Garder ma version")}
        </button>
        <button type="button" className="btn" onClick={onReload}>
          {tr("Recharger la leur")}
        </button>
      </div>
    );
  }
  const label =
    save.status === "saved" ? tr("Enregistré") : save.status === "saving" ? tr("Enregistrement…") : save.status === "dirty" ? tr("Modifications en attente") : tr("Échec de l'enregistrement");
  return (
    <div className={`studio-bar ${save.status}`} role="status" aria-live="polite">
      <Icon name={save.status === "saved" ? "check" : save.status === "error" ? "alert" : "refresh"} size={14} />
      <span>{label}</span>
      {save.status === "error" && (
        <>
          <span className="muted small">{save.error}</span>
          <button type="button" className="btn" onClick={() => void save.flush()}>
            {tr("Réessayer")}
          </button>
        </>
      )}
    </div>
  );
}
